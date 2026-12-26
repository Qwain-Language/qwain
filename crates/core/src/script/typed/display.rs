//! Compact, human-readable dump for local inspection, not a serialization format.
use super::{Action, Instruction, Node, Recovery, Type, TypedExpr, TypedFunction, Value};
use std::fmt::{self, Display, Formatter};

impl Display for Type {
    fn fmt(&self, out: &mut Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::Unit => "Unit",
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
            Field(base, index) => write!(out, "{base}.#{index}"),
            Each(name, values) => write!(out, "each {name} in {values}"),
            TryEach(name, source) => write!(out, "try each {name} in {source}"),
            Wrap(ok, value) => write!(out, "{}({value})", if *ok { "Ok" } else { "Err" }),
            Split(raw, sep) => write!(out, "split({raw}, {sep})"),
            ParseInt(raw) => write!(out, "{raw} -> int"),
            Get(xs, key) => write!(out, "{xs}.get({key})"),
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
            Call(name, args) | Record(name, args) | Variant(name, args) | Method(_, name, args) => {
                match &self.kind {
                    Method(i, ..) => write!(out, "call %{i}.{name}(")?,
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
            Count(xs) => write!(out, "count({xs})"),
            Sort(xs) => write!(out, "sort({xs})"),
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
    for (i, id) in ids.iter().enumerate() {
        if i != 0 {
            out.write_str(", ")?;
        }
        write!(out, "%{id}")?;
    }
    Ok(())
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
                for (i, id) in ids.iter().enumerate() {
                    if i > 0 {
                        out.write_str(", ")?;
                    }
                    if *rest == Some(i) {
                        out.write_str("..")?;
                    }
                    write!(out, "%{id}")?;
                }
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
            Action::Unpack(ids, value) => {
                slots(ids, out)?;
                writeln!(out, " = unpack {value}")?;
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
    fn describe(&self, plan: &TypedFunction<'_>) -> Result<String, fmt::Error> {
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
        let kind = if self.script.functions[&self.name].aggregate {
            "agg"
        } else {
            "fn"
        };
        writeln!(out, "{:>4}  {kind} {}", self.line, self.name)?;
        for callee in self.callees() {
            write!(out, "      calls ")?;
            if self.module_name() != callee.module_name() {
                write!(out, "{}.", callee.module_name())?;
            }
            writeln!(out, "{} (line {})", callee.name, callee.line)?;
        }
        for (i, slot) in self.slots.iter().enumerate() {
            let role = if i < self.result_slot {
                "arg"
            } else if i == self.result_slot {
                "out"
            } else if self.receiver.is_some_and(|r| r.before == i || r.after == i) {
                "obj"
            } else if slot.mutable {
                "var"
            } else {
                "let"
            };
            let ty = slot.ty.describe(self)?;
            write!(out, "      %{i}  {role} {}: {ty}", slot.name)?;
            if let Some(name) = &slot.declared {
                if name != &ty {
                    write!(out, " as {name}")?;
                }
            }
            if let Some(Some(value)) = self.defaults.get(i) {
                write!(out, " = {value}")?;
            }
            writeln!(out)?;
        }
        for test in &self.contracts {
            writeln!(out, "      where {test}")?;
        }
        block(&self.body, out, 0)
    }
}
