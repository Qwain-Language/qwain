//! A second concrete input for the same edit, with one controlled change.
//! Candidate generation is separate from the shared two-version replay.
use super::*;

impl Seeds {
    pub(super) fn neighbors(
        &self,
        script: &Script,
        f: &Function,
        first: &MutationWitness,
        limit: usize,
    ) -> Vec<Vec<Value>> {
        let args = &first.inputs;
        let mut out = vec![];
        if limit == 0 {
            return out;
        }
        let mut offer = |slot: gaps::Slot, value: &Value| {
            if slot.get(args) == value {
                return false;
            }
            let mut next = args.clone();
            slot.set(&mut next, value);
            if script
                .ensure(&f.params[slot.index].ty, &next[slot.index])
                .is_ok()
                && !self.rows.contains(&next)
                && !out.contains(&next)
            {
                out.push(next);
            }
            out.len() == limit
        };
        // For a state transition, preserve relationships between fields by
        // carrying the whole returned record into the next call.
        if let Some(record) = returned_record(first) {
            for (index, arg) in args.iter().enumerate() {
                if matches!(arg, Value::Record(..))
                    && offer(gaps::Slot { index, field: None }, record)
                {
                    return out;
                }
            }
        }
        // One small step at a time. Never combine a change here with a
        // repair of another input, even if the new call fails.
        for slot in scalar_slots(args) {
            match slot.get(args) {
                Value::Int(n) => {
                    // Independent increments of unrestricted record counters can
                    // invent impossible states. Prefer observed values below.
                    if let (Some(i), Value::Record(name, _)) = (slot.field, &args[slot.index]) {
                        let Some(field) = script.records.get(name).and_then(|fields| fields.get(i))
                        else {
                            continue;
                        };
                        if script.resolve_alias(&field.ty) == "int" {
                            continue;
                        }
                    }
                    for v in [n.checked_add(1), n.checked_sub(1)].into_iter().flatten() {
                        if offer(slot, &Value::Int(v)) {
                            return out;
                        }
                    }
                }
                Value::Bool(v) if offer(slot, &Value::Bool(!v)) => return out,
                Value::Str(s) => {
                    if let Some(t) = swap_endings(s) {
                        if offer(slot, &Value::Str(t)) {
                            return out;
                        }
                    }
                }
                _ => {}
            }
        }
        for row in &self.rows {
            for slot in scalar_slots(args) {
                if slot.index < row.len() && offer(slot, slot.get(row)) {
                    return out;
                }
            }
        }
        out
    }
}

fn returned_record(first: &MutationWitness) -> Option<&Value> {
    match first.original_result.as_ref() {
        record @ Value::Record(..) => Some(record),
        Value::Variant(tag, fields) if matches!(tag.as_str(), "Ok" | "Some") => {
            match fields.as_slice() {
                [record @ Value::Record(..)] => Some(record),
                _ => None,
            }
        }
        _ => None,
    }
}

// Verify the relationship on actual inputs, independently of the generator.
pub(super) fn variation(
    f: &Function,
    first: &MutationWitness,
    args: &[Value],
) -> Result<(String, bool)> {
    let bad = "mutations.invalid_contrast";
    let mut changed = args
        .iter()
        .zip(&first.inputs)
        .enumerate()
        .filter(|(_, (a, b))| a != b);
    let (index, (next, _)) = changed.next().ok_or(bad)?;
    if args.len() != first.inputs.len() || changed.next().is_some() {
        return Err(bad.into());
    }
    let label = f.params[index].name.clone();
    if returned_record(first) == Some(next) {
        return Ok((label, true));
    }
    if let Value::Record(_, fields) = next {
        let mut changed = (0..fields.len())
            .map(|field| gaps::Slot {
                index,
                field: Some(field),
            })
            .filter(|s| s.get(args) != s.get(&first.inputs));
        let slot = changed.next().ok_or(bad)?;
        if changed.next().is_some() {
            return Err(bad.into());
        }
        return Ok((slot.label(f, args), false));
    }
    Ok((label, false))
}

fn scalar_slots(args: &[Value]) -> impl Iterator<Item = gaps::Slot> + '_ {
    callers::coordinates(args).into_iter().filter(|slot| {
        matches!(
            slot.get(args),
            Value::Bool(_) | Value::Int(_) | Value::Str(_)
        )
    })
}

// In two lines of labelled data, exchange the last words while preserving
// labels, punctuation, byte widths and line endings.
fn swap_endings(text: &str) -> Option<String> {
    fn last(line: &str) -> Option<(usize, &str)> {
        let body = line.trim_end_matches(|c: char| !c.is_alphanumeric());
        let word = body.rsplit(|c: char| !c.is_alphanumeric()).next()?;
        (!word.is_empty()).then_some((body.len() - word.len(), word))
    }
    let (a, rest) = text.split_once('\n')?;
    let (i, x) = last(a)?;
    let (j, y) = last(rest.split('\n').next()?)?;
    if x == y || x.len() != y.len() {
        return None;
    }
    let j = a.len() + 1 + j;
    let mut out = text.to_owned();
    out.replace_range(i..i + x.len(), y);
    out.replace_range(j..j + y.len(), x);
    Some(out)
}

#[test]
fn swapped_words_keep_the_original_unicode_and_line_endings() {
    assert_eq!(
        swap_endings("x: Юля!\r\ny: Лия.\nend").unwrap(),
        "x: Лия!\r\ny: Юля.\nend"
    );
    for s in ["a\nbcd", "a\na", "\nx", "no second line", "a\n..."] {
        assert!(swap_endings(s).is_none());
    }
}
