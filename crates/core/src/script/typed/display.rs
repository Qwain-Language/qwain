//! Compact, human-readable dump for local inspection, not a serialization format.
use super::{Action, Instruction, Node, Recovery, Type, TypedExpr, TypedFunction, Value};
use std::fmt::{self, Display, Formatter};

impl Display for Type {
    fn fmt(&self, out: &mut Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::Unit => "Unit",
            Self::EmptyDict => "{}",
            Self::EmptyList => "[]",
            Self::Never => "Never",
            Self::Parameter => "T",
            Self::Tuple(ts) => {
                return write!(
                    out,
                    "({})",
                    ts.iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
            Self::Bool => "bool",
            Self::Int => "int",
            Self::Str => "str",
            Self::Bytes => "Bytes",
            Self::IntList => "List[int]",
            Self::IntMatrix => "List[List[int]]",
            Self::Record(id) => return write!(out, "record#{id}"),
            Self::RecordList(id) => return write!(out, "List[record#{id}]"),
            Self::List(t) => return write!(out, "List[{t}]"),
            Self::Dict(t) => return write!(out, "Dict[str, {t}]"),
            Self::Option(t) => return write!(out, "Option[{t}]"),
            Self::Result(ok, err) => return write!(out, "Result[{ok}, {err}]"),
            Self::Enum(name) => name,
            Self::BuiltinError(name) => return write!(out, "error({name})"),
            Self::Range => "Range[int]",
        })
    }
}

fn literal(value: &Value, out: &mut Formatter<'_>) -> fmt::Result {
    match value {
        Value::Unit => out.write_str("()"),
        Value::Dict(items) if items.is_empty() => out.write_str("{}"),
        Value::Int(n) => write!(out, "{n}"),
        Value::Str(s) => write!(out, "{s:?}"),
        Value::Bool(v) => write!(out, "{v}"),
        other => write!(out, "{other:?}"),
    }
}

impl Display for TypedExpr {
    fn fmt(&self, out: &mut Formatter<'_>) -> fmt::Result {
        use Node::*;
        match &self.kind {
            Constant(v) => literal(v, out),
            StrSum(terms) | IntSum(terms) => {
                out.write_str(if matches!(self.kind, StrSum(_)) {
                    "text("
                } else {
                    "int_sum("
                })?;
                for (i, term) in terms.iter().enumerate() {
                    if i > 0 {
                        out.write_str(", ")?;
                    }
                    for _ in &term.subtract {
                        out.write_str("(")?;
                    }
                    write!(out, "{}", term.head)?;
                    for right in &term.subtract {
                        write!(out, " - {right})")?;
                    }
                }
                out.write_str(")")
            }
            FoldBytes(path, seed, step) => {
                write!(out, "runtime.files.fold_bytes({path}, {seed}, {step})")
            }
            FoldLines(path, seed, step) => {
                write!(out, "runtime.files.fold_lines({path}, {seed}, {step})")
            }
            Push(slot, arg) => write!(out, "%{slot}.push!({arg})"),
            Tuple(xs) | Text(xs) | Runtime(_, xs) | ListMethod(_, _, xs) => {
                match &self.kind {
                    Text(_) => out.write_str("text(")?,
                    Runtime(name, _) => write!(out, "{name}(")?,
                    ListMethod(i, name, _) => write!(out, "%{i}.{name}(")?,
                    _ => out.write_str("(")?,
                }
                for (i, x) in xs.iter().enumerate() {
                    if i > 0 {
                        out.write_str(", ")?;
                    }
                    write!(out, "{x}")?;
                }
                out.write_str(")")
            }
            Sequence(code, last) => {
                writeln!(out, "{{")?;
                block(code, out, 4)?;
                write!(out, "          {last} }}")
            }
            Statements(code) => {
                writeln!(out, "{{")?;
                block(code, out, 4)?;
                out.write_str("          }")
            }
            While(spec) => {
                loop_body(spec, out, 4)?;
                write!(out, "        else {}", spec.otherwise)
            }
            Collect(ids, sources, body) => {
                out.write_str("collect ")?;
                slots(ids, out)?;
                out.write_str(" in ")?;
                for (i, s) in sources.iter().enumerate() {
                    if i > 0 {
                        out.write_str(", ")?;
                    }
                    write!(out, "{s}")?;
                }
                write!(out, " => {body}")
            }
            Spread(name, base, args) => {
                write!(out, "record {name}(..{base}")?;
                let marker = if self.ty == base.ty { "" } else { "+" };
                for (i, v) in args {
                    write!(out, ", {marker}#{i}: {v}")?;
                }
                out.write_str(")")
            }
            Load(i) => write!(out, "%{i}"),
            ContractField(base, name) => write!(out, "{base}.{name}"),
            Absent => out.write_str("None"),
            Present(value) => write!(out, "Some({value})"),
            Field(base, index) => write!(out, "{base}.#{index}"),
            Each(name, values) => write!(out, "each {name} in {values}"),
            TryEach(name, source) => write!(out, "try each {name} in {source}"),
            Wrap(ok, value) => write!(out, "{}({value})", if *ok { "Ok" } else { "Err" }),
            Split(raw, sep) => write!(out, "split({raw}, {sep})"),
            Bytes(op, input) => match op {
                crate::script::ByteOp::FromHex | crate::script::ByteOp::FromList => {
                    write!(out, "Bytes.{}({input})", op.name())
                }
                _ => write!(out, "{input}.{}()", op.name()),
            },
            FromJson(name, raw) => write!(out, "{name}.from_json({raw})"),
            ToJson(value) => write!(out, "{value}.to_json()"),
            ParseInt(raw) => write!(out, "{raw} -> int"),
            Get(xs, key) => write!(out, "{xs}.get({key})"),
            LocalGet(slot, key) => write!(out, "%{slot}.get({key})"),
            Contains(a, b, negate) => {
                write!(out, "({a} {}in {b})", if *negate { "not " } else { "" })
            }
            DictFor(ids, sources, key, value) => {
                out.write_str("{for ")?;
                slots(ids, out)?;
                out.write_str(" in ")?;
                for (i, s) in sources.iter().enumerate() {
                    if i > 0 {
                        out.write_str(", ")?;
                    }
                    write!(out, "{s}")?;
                }
                write!(out, ": last {key} => {value}}}")
            }
            Range(start, end, inclusive) => {
                write!(out, "{start}..")?;
                if *inclusive {
                    out.write_str("=")?;
                }
                if let Some(end) = end {
                    write!(out, "{end}")?;
                }
                Ok(())
            }
            Call(name, args)
            | Record(name, args)
            | Variant(name, args)
            | Method(_, name, args)
            | ValueMethod(_, name, args) => {
                match &self.kind {
                    Method(i, ..) => write!(out, "call %{i}.{name}(")?,
                    ValueMethod(base, ..) => write!(out, "call ({base}).{name}(")?,
                    Record(..) => write!(out, "record {name}(")?,
                    Variant(..) => write!(out, "variant {name}(")?,
                    _ => write!(out, "call {name}(")?,
                }
                for (i, (index, arg)) in args.iter().enumerate() {
                    if i != 0 {
                        out.write_str(", ")?;
                    }
                    write!(out, "#{index}: {arg}")?;
                }
                out.write_str(")")
            }
            List(items) => {
                out.write_str("[")?;
                for (i, item) in items.iter().enumerate() {
                    if i != 0 {
                        out.write_str(", ")?;
                    }
                    write!(out, "{item}")?;
                }
                out.write_str("]")
            }
            Sort(xs) => write!(out, "sort({xs})"),
            LocalIndex(slot, i) => write!(out, "%{slot}[{i}]"),
            Index(xs, i) => write!(out, "{xs}[{i}]"),
            Negate(x) => write!(out, "(-{x})"),
            Not(x) => write!(out, "(not {x})"),
            Add(a, b) => write!(out, "({a} + {b})"),
            Subtract(a, b) => write!(out, "({a} - {b})"),
            Multiply(a, b) => write!(out, "({a} * {b})"),
            Divide(a, b) => write!(out, "({a} // {b})"),
            Remainder(a, b) => write!(out, "({a} % {b})"),
            Logic(op, a, b) => write!(out, "({a} {} {b})", op.spelling()),
            Compare(a, tail) => {
                write!(out, "({a}")?;
                for (op, b) in tail {
                    write!(out, " {} {b}", op.spelling())?;
                }
                out.write_str(")")
            }
            If(test, yes, no) => write!(out, "(if {test} then {yes} else {no})"),
            Select(subject, arms) => {
                write!(out, "match {subject} {{ ")?;
                for arm in arms {
                    pattern(arm, out)?;
                    write!(out, " => {}, ", arm.body)?;
                }
                out.write_str("}")
            }
            Match(input, arms, fallback) => {
                write!(out, "match {input} {{ ")?;
                for (pattern, value) in arms {
                    literal(pattern, out)?;
                    write!(out, " => {value}, ")?;
                }
                write!(out, "else => {fallback} }}")
            }
        }
    }
}

fn pattern<T>(arm: &super::Arm<T>, out: &mut Formatter<'_>) -> fmt::Result {
    fn print_test(test: &super::Test, out: &mut Formatter<'_>) -> fmt::Result {
        match test {
            super::Test::Any => out.write_str("_"),
            super::Test::Bind(i) => write!(out, "%{i}"),
            super::Test::Variant(tag, parts) => {
                out.write_str(tag)?;
                if !parts.is_empty() {
                    out.write_str("(")?;
                    for (i, p) in parts.iter().enumerate() {
                        if i > 0 {
                            out.write_str(", ")?;
                        }
                        print_test(p, out)?;
                    }
                    out.write_str(")")?;
                }
                Ok(())
            }
        }
    }
    print_test(&arm.pattern, out)?;
    if let Some(g) = &arm.guard {
        write!(out, " if {g}")?;
    }
    Ok(())
}

fn slots(ids: &[usize], out: &mut Formatter<'_>) -> fmt::Result {
    pattern_slots(ids, None, out)
}

fn pattern_slots(ids: &[usize], rest: Option<usize>, out: &mut Formatter<'_>) -> fmt::Result {
    for (i, id) in ids.iter().enumerate() {
        if i != 0 {
            out.write_str(", ")?;
        }
        if rest == Some(i) {
            out.write_str("..")?;
        }
        write!(out, "%{id}")?;
    }
    Ok(())
}

fn loop_body<T>(spec: &super::Loop<T>, out: &mut Formatter<'_>, depth: usize) -> fmt::Result {
    out.write_str("while ")?;
    if let Some(pat) = &spec.pattern {
        write!(out, "{pat:?} = ")?;
    }
    write!(out, "{}", spec.test)?;
    if let Some(limit) = &spec.limit {
        write!(out, " limit {limit}")?;
    }
    writeln!(out)?;
    block(&spec.body, out, depth)
}

fn block(body: &[Instruction], out: &mut Formatter<'_>, depth: usize) -> fmt::Result {
    for step in body {
        write!(out, "{:>4}  {:depth$}", step.line, "")?;
        match &step.kind {
            Action::Switch(subject, arms) => {
                writeln!(out, "match {subject}")?;
                for arm in arms {
                    write!(out, "        {:depth$}", "")?;
                    pattern(arm, out)?;
                    writeln!(out)?;
                    block(&arm.body, out, depth + 4)?;
                }
            }
            Action::Store(slot, value) => writeln!(out, "%{slot} = {value}")?,
            Action::Write(i, k, v) => writeln!(out, "%{i}[{k}] = {v}")?,
            Action::WriteField(i, field, v) => writeln!(out, "%{i}.{field} = {v}")?,
            Action::WriteCell(i, y, x, v) => writeln!(out, "%{i}[{y}][{x}] = {v}")?,
            Action::Eval(e) => writeln!(out, "{e}")?,
            Action::Edit(i, key, local, yes, no) => {
                writeln!(out, "edit %{i}[{key}] as %{local}")?;
                block(yes, out, depth + 2)?;
                if !no.is_empty() {
                    writeln!(out, "      {:depth$}else", "")?;
                    block(no, out, depth + 2)?;
                }
            }
            Action::Guard(ids, rest, v, recovery) => {
                pattern_slots(ids, *rest, out)?;
                write!(out, " = {v} else ")?;
                match recovery {
                    Recovery::Return(v) => writeln!(out, "return {v}")?,
                    Recovery::Value(v) => writeln!(out, "{v}")?,
                    Recovery::Propagate => writeln!(out, "return")?,
                }
            }
            Action::Update(v, fields) => {
                writeln!(out, "return {v}")?;
                for (name, value) in fields {
                    writeln!(out, "        {:depth$}{name}: {value}", "")?;
                }
            }
            Action::Unpack(ids, rest, value) => {
                pattern_slots(ids, *rest, out)?;
                writeln!(out, " = unpack {value}")?;
            }
            Action::Break(Some(value)) => writeln!(out, "break {value}")?,
            Action::Break(None) => writeln!(out, "break")?,
            Action::Continue => writeln!(out, "continue")?,
            Action::While(spec) => {
                loop_body(spec, out, depth + 2)?;
                if !spec.otherwise.is_empty() {
                    writeln!(out, "      {:depth$}else", "")?;
                    block(&spec.otherwise, out, depth + 2)?;
                }
            }
            Action::Each(input, item, body) => {
                writeln!(out, "each %{item} in %{input}")?;
                block(body, out, depth + 2)?;
            }
            Action::For(ids, sources, body) => {
                out.write_str("for ")?;
                slots(ids, out)?;
                out.write_str(" in ")?;
                for (i, source) in sources.iter().enumerate() {
                    if i != 0 {
                        out.write_str(", ")?;
                    }
                    write!(out, "{source}")?;
                }
                writeln!(out)?;
                block(body, out, depth + 2)?;
            }
            Action::Return(value) => writeln!(out, "return {value}")?,
            Action::If(test, yes, no) => {
                writeln!(out, "if {test}")?;
                block(yes, out, depth + 2)?;
                if !no.is_empty() {
                    writeln!(out, "      {:depth$}else", "")?;
                    block(no, out, depth + 2)?;
                }
            }
        }
    }
    Ok(())
}

impl Type {
    fn describe(&self, plan: &super::Plan<'_>) -> Result<String, fmt::Error> {
        Ok(match self {
            Self::Record(id) => plan
                .script
                .records
                .keys()
                .nth(*id)
                .ok_or(fmt::Error)?
                .clone(),
            Self::RecordList(id) => format!("List[{}]", Self::Record(*id).describe(plan)?),
            Self::List(t) => format!("List[{}]", t.describe(plan)?),
            Self::Dict(t) => format!("Dict[str, {}]", t.describe(plan)?),
            Self::Option(t) => format!("Option[{}]", t.describe(plan)?),
            Self::Result(ok, err) => {
                format!("Result[{}, {}]", ok.describe(plan)?, err.describe(plan)?)
            }
            _ => self.to_string(),
        })
    }
}

impl Display for TypedFunction<'_> {
    fn fmt(&self, out: &mut Formatter<'_>) -> fmt::Result {
        let plan = self.plan();
        let kind = if plan.script.functions[plan.name].aggregate {
            "agg"
        } else {
            "fn"
        };
        writeln!(out, "{:>4}  {kind} {}", plan.line, plan.name)?;
        for callee in self.callees() {
            write!(out, "      calls ")?;
            if self.module_name() != callee.module_name() {
                write!(out, "{}.", callee.module_name())?;
            }
            writeln!(out, "{} (line {})", callee.name(), callee.plan().line)?;
        }
        for (i, slot) in plan.slots.iter().enumerate() {
            let role = if i < plan.result_slot {
                "arg"
            } else if i == plan.result_slot {
                "out"
            } else if plan.receiver.is_some_and(|r| r.before == i || r.after == i) {
                "obj"
            } else if slot.mutable {
                "var"
            } else {
                "let"
            };
            let ty = slot.ty.describe(plan)?;
            write!(out, "      %{i}  {role} {}: {ty}", slot.name)?;
            if let Some(name) = &slot.declared {
                if name != &ty {
                    write!(out, " as {name}")?;
                }
            }
            if let Some(Some(value)) = plan.defaults.get(i) {
                write!(out, " = {value}")?;
            }
            writeln!(out)?;
        }
        for test in &plan.contracts {
            writeln!(out, "      where {test}")?;
        }
        for (name, defaults) in &plan.constructors {
            writeln!(out, "      defaults {name} {{")?;
            for (i, slot) in defaults.slots.iter().enumerate() {
                write!(
                    out,
                    "        %{i}  {}: {}",
                    slot.name,
                    slot.ty.describe(plan)?
                )?;
                if let Some(value) = defaults.values.get(&i) {
                    write!(out, " = {value}")?;
                }
                writeln!(out)?;
            }
            writeln!(out, "      }}")?;
        }
        block(&plan.body, out, 0)
    }
}
