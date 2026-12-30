//! Two requirements on one mutation. Keep the order and the actual inputs
//! private to the snapshot. No result is disclosed by the prompt itself.
use super::*;
use crate::script::{RepairMode, RepairProposal, MAX_REPAIRS};

pub struct MutationPair<'a> {
    base: &'a Snapshot,
    changed: Snapshot,
    prompt: PairPrompt,
    edit: [String; 2],
    shared_call: Option<String>,
    observations: [MutationWitness; 2],
    examples: usize,
}

#[derive(Debug)]
pub struct PairPrompt {
    pub index: usize,
    pub pairs: usize,
    pub path: String,
    pub function: String,
    pub inputs: [String; 2],
    pub varied: String,
    pub kind: &'static str,
    pub edit_path: String,
    pub edit_function: String,
    pub offset: usize,
}

#[derive(Debug)]
pub struct MutationDecision {
    pub examples: [String; 2],
    pub lines: [usize; 2],
    pub original: [String; 2],
    pub changed: [String; 2],
    pub original_pass: [bool; 2],
    pub changed_pass: [bool; 2],
    pub total: usize,
    /// Separate evidence. Row matches alone cannot override a failed contract.
    pub contracts: Option<audit::SharedAudit>,
    /// Both calls reached the same direct witness, possibly among other calls.
    pub shared_call: Option<String>,
    /// The original code at the observation site plus both requirements.
    pub requirements: String,
    /// Only a surviving mutation needs a second file when it edits another module.
    pub candidate: Option<String>,
    /// An independent preview. A passing repair never changes the verdict.
    pub repair: Result<Option<PairRepair>>,
}

impl MutationDecision {
    pub fn verdict(&self) -> &'static str {
        if self.original_pass == [true; 2]
            && self.contracts.as_ref().is_none_or(|c| c.left.is_none())
        {
            "original"
        } else if self.changed_pass == [true; 2]
            && self.contracts.as_ref().is_none_or(|c| c.right.is_none())
        {
            "changed"
        } else {
            "neither"
        }
    }
}

#[derive(Debug)]
pub struct PairRepair {
    pub line: usize,
    pub target: String,
    pub original: String,
    pub replacement: String,
    pub source: String,
}

impl Snapshot {
    /// One-based among complete pairs in audit order. A caller and its
    /// helper never create two votes on the same mutation.
    pub fn mutation_pair(&self, function: Option<&str>, index: usize) -> Result<MutationPair<'_>> {
        if !(1..=MAX_MUTATIONS).contains(&index) {
            return Err("mutations.pair_index".into());
        }
        with_stack(|| {
            let report = audit(self, function)?;
            let mut selected = None;
            let mut pairs = 0;
            for mut edit in report.changes {
                let contrast = match edit.callers.last() {
                    Some(c) => c.contrast.as_ref(),
                    None => edit.contrast.as_ref(),
                };
                if !matches!(contrast, Some(MutationOutcome::Uncovered { .. })) {
                    continue;
                }
                pairs += 1;
                if pairs != index {
                    continue;
                }
                let changed = callers::revised(self, &edit)?;
                let direct = match &edit.outcome {
                    MutationOutcome::Uncovered { witness, .. } if !edit.callers.is_empty() => {
                        let args =
                            probes::arguments(&witness.inputs).ok_or("mutations.invalid_pair")?;
                        Some(if witness.inputs.len() == 1 {
                            format!("{}({args})", edit.function)
                        } else {
                            format!("{}{args}", edit.function)
                        })
                    }
                    _ => None,
                };
                let (path, name, first, second) = match edit.callers.pop() {
                    Some(c) => (c.caller.path, c.caller.function, c.outcome, c.contrast),
                    None => (
                        edit.path.clone(),
                        edit.function.clone(),
                        edit.outcome,
                        edit.contrast,
                    ),
                };
                let (
                    MutationOutcome::Uncovered { witness: a, .. },
                    Some(MutationOutcome::Uncovered { witness: b, .. }),
                ) = (first, second)
                else {
                    return Err("mutations.invalid_pair".into());
                };
                if path.starts_with("vendor/") || edit.path.starts_with("vendor/") {
                    return Err("mutations.pinned_module".into());
                }
                let input = |w: &MutationWitness| {
                    probes::arguments(&w.inputs).ok_or("mutations.invalid_pair")
                };
                let kind = match a.original_result.as_ref() {
                    Value::Int(_) => "int",
                    Value::Bool(_) => "bool",
                    Value::Str(_) => "str",
                    _ => "choice",
                };
                let prompt = PairPrompt {
                    index,
                    pairs,
                    path,
                    function: name,
                    inputs: [input(&a)?, input(&b)?],
                    varied: b.varied.clone().ok_or("mutations.invalid_pair")?,
                    kind,
                    edit_path: edit.path,
                    edit_function: edit.function,
                    offset: edit.offset,
                };
                selected = Some(MutationPair {
                    base: self,
                    changed,
                    prompt,
                    edit: [edit.before, edit.after],
                    shared_call: direct
                        .filter(|_| a.same_input == Some(true) && b.same_input == Some(true)),
                    observations: [a, b],
                    examples: report.examples,
                });
            }
            let mut pair = selected.ok_or(if pairs == 0 {
                "mutations.no_pair"
            } else {
                "mutations.pair_index"
            })?;
            pair.prompt.pairs = pairs;
            Ok(pair)
        })
    }
}

impl MutationPair<'_> {
    pub fn prompt(&self) -> &PairPrompt {
        &self.prompt
    }

    /// Bind an answer to the hidden edit and both observed pairs of values.
    /// Include these strings in the revision digest, never in the blind prompt.
    pub fn revision_material(&self) -> [&str; 6] {
        let [a, b] = &self.observations;
        [
            &self.edit[0],
            &self.edit[1],
            &a.example,
            &a.changed_result,
            &b.example,
            &b.changed_result,
        ]
    }

    fn original(&self, i: usize) -> Result<String> {
        probes::literal(&self.observations[i].original_result)
            .ok_or_else(|| "mutations.invalid_pair".into())
    }

    /// Scalars are data. For structured results, reuse only a literal
    /// rendered by the interpreter, never an expression from the terminal.
    fn expected(&self, i: usize, text: &str) -> Result<String> {
        if text.len() > 2048 || text.chars().any(|c| c.is_control() && c != '\t') {
            return Err("mutations.pair_answer".into());
        }
        let value = match self.prompt.kind {
            "int" if !text.starts_with('+') => {
                Value::Int(text.parse().map_err(|_| "mutations.expected_int")?)
            }
            "bool" => Value::Bool(text.parse().map_err(|_| "mutations.expected_bool")?),
            "str" => Value::Str(text.into()),
            "choice" => match text {
                "original" => return self.original(i),
                "changed" => return Ok(self.observations[i].changed_result.clone()),
                _ => return Err("mutations.expected_choice".into()),
            },
            _ => return Err("mutations.pair_answer".into()),
        };
        let script = self.base.file(&self.prompt.path)?;
        script.ensure(
            &script.local_function(&self.prompt.function)?.result,
            &value,
        )?;
        probes::literal(&value).ok_or_else(|| "mutations.pair_answer".into())
    }

    pub fn answer(&self, answers: [&str; 2]) -> Result<MutationDecision> {
        with_stack(|| {
            let q = &self.prompt;
            let expected = [self.expected(0, answers[0])?, self.expected(1, answers[1])?];
            let examples = std::array::from_fn(|i| format!("{} => {}", q.inputs[i], expected[i]));
            let (left, lines, original_pass) =
                self.verify(self.base, &examples, &expected, false)?;
            let (right, _, changed_pass) =
                self.verify(&self.changed, &examples, &expected, true)?;
            if (0..2).any(|i| original_pass[i] && changed_pass[i]) {
                return Err("mutations.invalid_pair".into());
            }
            let requirements = left.file(&q.path)?.source().to_owned();
            let contracts = (!left
                .file(&q.path)?
                .local_function(&q.function)?
                .contracts
                .is_empty())
            .then(|| audit::shared::compare(left.file(&q.path)?, right.file(&q.path)?, &q.function))
            .transpose()?;
            let mut decision = MutationDecision {
                examples,
                lines,
                original_pass,
                changed_pass,
                requirements,
                contracts,
                candidate: None,
                repair: Ok(None),
                total: self.examples + 2,
                shared_call: self.shared_call.clone(),
                original: [self.original(0)?, self.original(1)?],
                changed: self
                    .observations
                    .each_ref()
                    .map(|w| w.changed_result.clone()),
            };
            match decision.verdict() {
                "original" => decision.candidate = Some(decision.requirements.clone()),
                "changed" => {
                    decision.candidate = Some(right.file(&q.edit_path)?.source().to_owned())
                }
                _ if original_pass != [true; 2] && changed_pass != [true; 2] => {
                    let failure = if original_pass[0] { lines[1] } else { lines[0] };
                    decision.repair = self.third(&left, failure, decision.contracts.as_ref());
                }
                _ => {} // A contract veto has no failing example to trace.
            }
            Ok(decision)
        })
    }

    fn verify(
        &self,
        side: &Snapshot,
        examples: &[String; 2],
        expected: &[String; 2],
        changed: bool,
    ) -> Result<(Snapshot, [usize; 2], [bool; 2])> {
        let q = &self.prompt;
        let old = self
            .base
            .file(&q.path)?
            .local_function(&q.function)?
            .examples
            .len();
        let data = side
            .file(&q.path)?
            .insert_example(&q.function, &examples.join("\n"))?;
        let next = side.with_source(&q.path, &data)?;
        let cases = &next.file(&q.path)?.local_function(&q.function)?.examples;
        let invalid = "question.survivors_changed";
        if cases.len() != old + 2 {
            return Err(invalid.into());
        }
        let lines = [cases[old].line, cases[old + 1].line];
        let mut passed = [false; 2];
        let mut found = [false; 2];
        let mut count = 0;
        for (path, script) in next.files() {
            let original = self.base.file(path)?;
            for f in script.local_functions().filter(|f| !f.examples.is_empty()) {
                let plan = script.example_plan(&f.name)?;
                let prior = original.local_function(&f.name)?;
                let selected = path == q.path && f.name == q.function;
                if f.examples.len() != prior.examples.len() + if selected { 2 } else { 0 } {
                    return Err(invalid.into());
                }
                for (n, case) in f.examples.iter().enumerate() {
                    let row = script.check_case(f, case, Some(&plan), false)?.0;
                    count += 1;
                    if selected && n >= old {
                        let i = n - old;
                        let w = &self.observations[i];
                        let same = if changed {
                            probes::literal(&row.actual).as_ref() == Some(&w.changed_result)
                        } else {
                            row.actual == *w.original_result
                        };
                        if !same
                            || row.inputs != w.inputs
                            || probes::literal(&row.expected).as_ref() != Some(&expected[i])
                        {
                            return Err(invalid.into());
                        }
                        found[i] = true;
                        passed[i] = row.passed();
                    } else {
                        // Compare by example ordinal. Inserting a pair can shift
                        // later functions down, even in the same source file.
                        let prior_case = &prior.examples[n];
                        let mut vm = Vm::new(original, &[], None);
                        vm.line = prior_case.line;
                        if !row.passed()
                            || !vm.expectation(prior_case)?.matches(&row)
                            || (selected
                                && self.observations.iter().any(|w| row.inputs == w.inputs))
                        {
                            return Err(invalid.into());
                        }
                    }
                }
            }
        }
        if count != self.examples + 2 || found != [true; 2] {
            return Err(invalid.into());
        }
        Ok((next, lines, passed))
    }

    // The varied field may be missing from an intermediate quantity. Only
    // propose it at integer sites in the failing call's actual dependency
    // slice, and never manufacture a branch matching just these two inputs.
    fn third(
        &self,
        requirements: &Snapshot,
        line: usize,
        contracts: Option<&audit::SharedAudit>,
    ) -> Result<Option<PairRepair>> {
        let q = &self.prompt;
        let name = q.varied.split('.').next().ok_or("mutations.invalid_pair")?;
        let f = requirements.file(&q.path)?.local_function(&q.function)?;
        let Some(index) = f.params.iter().position(|p| p.name == name) else {
            return Ok(None);
        };
        let varied_int = match self.observations[0].inputs.get(index) {
            Some(Value::Int(_)) => name == q.varied,
            Some(Value::Record(_, fields)) => fields
                .iter()
                .any(|(key, v)| format!("{name}.{key}") == q.varied && matches!(v, Value::Int(_))),
            _ => false,
        };
        if !varied_int {
            return Ok(None);
        }
        let report = requirements.repair(&q.path, line, RepairMode::Inspect)?;
        let mut edits = vec![];
        for site in &report.sites {
            if site.path != q.path
                || site.function != q.function
                || site.parent.is_some()
                || site.expected != "int"
            {
                continue;
            }
            let tokens = expr::lex(&site.original, site.line)?;
            let parts = q.varied.split('.').collect::<Vec<_>>();
            let present = match parts.as_slice() {
                [param] => tokens.contains(param),
                [param, field] => tokens.windows(3).any(|s| s == [*param, ".", *field]),
                _ => true,
            };
            if present {
                continue;
            }
            for op in ["+", "-"] {
                edits.push((site, format!("({}) {op} {}", site.original, q.varied)));
            }
            if edits.len() >= MAX_REPAIRS {
                break;
            }
        }
        if edits.is_empty() {
            return Ok(None);
        }
        let proposals = edits
            .iter()
            .map(|(site, replacement)| RepairProposal {
                path: &q.path,
                target: &site.target,
                replacement,
            })
            .collect::<Vec<_>>();
        let trials = requirements.repair(&q.path, line, RepairMode::Explain(&proposals))?;
        for ((site, replacement), trial) in edits.into_iter().zip(trials.trials) {
            if trial.outcome.is_ok_and(|impact| impact.verified()) {
                let fixed = requirements.replace_expression(&q.path, &site.target, &replacement)?;
                if let Some(prior) = contracts {
                    if !audit::shared::accepts_repair(fixed.file(&q.path)?, &q.function, prior)? {
                        continue;
                    }
                }
                return Ok(Some(PairRepair {
                    line: site.line,
                    target: site.target.clone(),
                    original: site.original.clone(),
                    replacement,
                    source: fixed.file(&q.path)?.source().to_owned(),
                }));
            }
        }
        Ok(None)
    }
}
