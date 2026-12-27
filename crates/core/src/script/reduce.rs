//! Straight-line integer reductions. Both executors evaluate loop sources
//! and validate the zip first. No speculative state escapes on failure.
use super::{Charge, Items, Value, Vm};

impl Vm<'_> {
    // At this point the aggregate has checked its input, bound first and
    // entered each. A single n = n + 1 ignores the element. Charge one
    // iteration, assignment, addition, read and literal per item. The
    // literal and sum produce values, only the accumulator is read.
    pub(super) fn count_each(
        &mut self,
        line: usize,
        initial: &mut Value,
        declared: Option<&str>,
        count: usize,
    ) -> Option<()> {
        let Value::Int(n) = initial else { return None };
        if self.trace.is_some()
            || self.eval_depth >= 127
            || !matches!(declared, None | Some("int"))
            || count == 0
            || count > self.steps / 5
            || count > self.bytes_left / (3 * size_of::<Value>())
        {
            return None;
        }
        // Adding one is monotone. If the last sum fits, all of them fit.
        // Otherwise replay the loop normally, up to the exact failing read,
        // overflow, range check or step. Nothing has been debited yet.
        *n = n.checked_add(i64::try_from(count).ok()?)?;
        self.line = line;
        self.steps -= 5 * count;
        let bytes = count * size_of::<Value>();
        self.debit(bytes, Charge::Read, count);
        self.debit(2 * bytes, Charge::Value, 2 * count);
        Some(())
    }
}

pub(super) enum Sum<'a> {
    Items,
    Indexed(&'a Value),
    Product,
}

fn integer(value: &Value) -> Option<i64> {
    match value {
        Value::Int(n) => Some(*n),
        _ => None,
    }
}

fn indexed(row: &Items, index: &Value) -> Option<i64> {
    integer(row.get(usize::try_from(integer(index)?).ok()?)?)
}

impl Sum<'_> {
    // The following costs are per row, after zip_rows. The assignment,
    // addition and accumulator load take three steps. A local index also
    // steps its base, but only the key and result incur read charges.
    pub(super) fn run(
        self,
        vm: &mut Vm<'_>,
        line: usize,
        initial: &Value,
        declared: Option<&str>,
        inputs: &[Value],
        count: usize,
    ) -> Option<Value> {
        // Narrow types need validation after *each* assignment. Why needs
        // all the intermediate bindings and assignment events.
        if count == 0
            || vm.trace.is_some()
            || vm.eval_depth >= 126
            || !matches!(declared, None | Some("int"))
        {
            return None;
        }
        let mut total = integer(initial)?;
        let (steps, reads, values) = match self {
            Self::Items => (4, 2, 1),
            Self::Indexed(_) => (6, 3, 1),
            Self::Product => (6, 3, 2),
        };
        // count is bounded by zip_rows (65,536). On a tight budget, let
        // the interpreter locate the first unpaid operation in source order.
        let bytes = count * size_of::<Value>();
        if vm.steps < count * steps || vm.bytes_left < bytes * (reads + values) {
            return None;
        }
        match (self, inputs) {
            (Self::Items, [Value::List(xs)]) => {
                for x in xs.iter() {
                    total = total.checked_add(integer(x)?)?;
                }
            }
            (Self::Items, [Value::Range(start, _, _)]) => {
                for i in 0..count {
                    total = total.checked_add(start.checked_add(i as i64)?)?;
                }
            }
            (Self::Indexed(Value::List(row)), [Value::List(indices)]) => {
                for index in indices.iter() {
                    total = total.checked_add(indexed(row, index)?)?;
                }
            }
            (Self::Product, [Value::List(xs), Value::List(ys)]) => {
                for (x, y) in xs.iter().zip(ys.iter()) {
                    let product = integer(x)?.checked_mul(integer(y)?)?;
                    total = total.checked_add(product)?;
                }
            }
            _ => return None,
        }
        vm.line = line;
        vm.steps -= count * steps;
        vm.debit(bytes * reads, Charge::Read, count * reads);
        vm.debit(bytes * values, Charge::Value, count * values);
        Some(Value::Int(total))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script::Script;

    #[test]
    fn counting_only_commits_a_complete_checked_increment() {
        let script = Script::parse("fn f() -> int:\n    return 0").unwrap();
        let size = size_of::<Value>();
        for (steps, bytes, seed) in [
            (9, 6 * size, 1),
            (10, 6 * size - 1, 1),
            (10, 6 * size, i64::MAX - 1),
        ] {
            let mut vm = Vm::new(&script, &[], None);
            vm.steps = steps;
            vm.bytes_left = bytes;
            let mut n = Value::Int(seed);
            assert_eq!(vm.count_each(3, &mut n, None, 2), None);
            assert_eq!(
                (vm.steps, vm.bytes_left, vm.line, n),
                (steps, bytes, 1, Value::Int(seed))
            );
        }
        let mut vm = Vm::new(&script, &[], None);
        vm.steps = 10;
        vm.bytes_left = 6 * size;
        let mut n = Value::Int(-1);
        assert_eq!(vm.count_each(3, &mut n, Some("int"), 2), Some(()));
        assert_eq!(
            (vm.steps, vm.bytes_left, vm.line, n),
            (0, 0, 3, Value::Int(1))
        );
    }

    #[test]
    fn speculative_failure_leaves_the_original_budget_and_location_intact() {
        let script = Script::parse("fn f() -> int:\n    return 0").unwrap();
        let row = Value::List(vec![Value::Int(1), Value::Int(2)].into());
        let inputs = [Value::List(vec![Value::Int(1), Value::Int(0)].into())];
        let size = size_of::<Value>();
        let mut vm = Vm::new(&script, &[], None);
        for (steps, bytes, depth, seed) in [
            (11, 8 * size, 0, 0),
            (12, 8 * size - 1, 0, 0),
            (12, 8 * size, 126, 0),
            (12, 8 * size, 0, i64::MAX - 2),
        ] {
            vm.steps = steps;
            vm.bytes_left = bytes;
            vm.eval_depth = depth;
            let result = Sum::Indexed(&row).run(&mut vm, 9, &Value::Int(seed), None, &inputs, 2);
            assert_eq!(result, None);
            assert_eq!((vm.steps, vm.bytes_left, vm.line), (steps, bytes, 1));
            assert!(vm.memory_failure.is_none());
        }
        let pair = [row.clone(), row];
        vm.steps = 12;
        vm.bytes_left = 8 * size;
        vm.eval_depth = 0;
        let result = Sum::Product.run(&mut vm, 9, &Value::Int(0), None, &pair, 2);
        assert_eq!(result, None); // The dot product needs two additional charges.
        vm.bytes_left = 10 * size;
        let result = Sum::Product.run(&mut vm, 9, &Value::Int(0), None, &pair, 2);
        assert_eq!(result, Some(Value::Int(5)));
        assert_eq!((vm.steps, vm.bytes_left, vm.line), (0, 0, 9));
    }
}
