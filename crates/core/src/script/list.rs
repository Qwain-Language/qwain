//! List snapshots share pages. A point update detaches at most one page
//! and the table of page references, even when the caller still owns a row.
use super::{Charge, Result, Value, Vm};
use std::ops::Range;
use std::sync::Arc;

const PAGE: usize = 64;
type Page = Arc<Vec<Value>>;

pub(super) fn bounds(
    len: usize,
    from: i64,
    to: Option<i64>,
    inclusive: bool,
) -> Option<Range<usize>> {
    let start = usize::try_from(from).ok()?;
    let end = match to {
        None => len,
        Some(n) => usize::try_from(n)
            .ok()?
            .checked_add(usize::from(inclusive))?,
    };
    (start <= len && end <= len).then_some(start..end.max(start))
}

/// A Qwain list. Clones share their storage until a write. Construct one
/// from a vector, an array or an iterator of [Value]s.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Items {
    pages: Arc<Vec<Page>>,
    len: usize,
    ints: usize,
    rows: usize,
    // Sum of immediate list lengths, including rows that temporarily
    // contain non-integers. A cell update never changes a row's length.
    cells: u64,
}

impl std::fmt::Debug for Items {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl Items {
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn get(&self, i: usize) -> Option<&Value> {
        self.pages.get(i / PAGE)?.get(i % PAGE)
    }
    pub fn first(&self) -> Option<&Value> {
        self.get(0)
    }
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &Value> {
        self.into_iter()
    }
    pub(super) fn integers(&self) -> bool {
        self.ints == self.len
    }
    pub(super) fn matrix(&self) -> bool {
        self.rows == self.len
    }
    fn record_argument_bytes(&self) -> Option<usize> {
        use super::eval::{MAX_ITEMS, MAX_TEXT};
        if self.len > MAX_ITEMS || !matches!(self.first(), Some(Value::Record(..))) {
            return None;
        }
        let mut bytes = size_of::<Value>();
        for row in self {
            let Value::Record(name, fields) = row else {
                return None;
            };
            if name.len() > MAX_TEXT || fields.len() > MAX_ITEMS {
                return None;
            }
            bytes = bytes.checked_add(size_of::<&Value>() + name.len())?;
            for (key, field) in fields {
                if key.len() > MAX_TEXT || !matches!(field, Value::Int(_) | Value::Bool(_)) {
                    return None;
                }
                bytes = bytes.checked_add(size_of::<&Value>() + key.len())?;
            }
        }
        Some(bytes)
    }

    fn row(value: &Value) -> bool {
        matches!(value, Value::List(items) if items.integers())
    }
    fn width(value: &Value) -> u64 {
        match value {
            Value::List(row) => row.len().min(super::eval::MAX_ITEMS + 1) as u64,
            _ => 0,
        }
    }

    // A total within the collection limit proves that every row fits,
    // including lists constructed by a host. Larger matrices use the
    // ordinary walk so it can still flag an oversized individual row.
    pub(super) fn matrix_entries(&self) -> Option<usize> {
        (self.matrix() && self.cells <= super::eval::MAX_ITEMS as u64)
            .then(|| self.len + self.cells as usize)
    }

    pub(super) fn push(&mut self, value: Value) {
        self.ints += usize::from(matches!(value, Value::Int(_)));
        self.rows += usize::from(Self::row(&value));
        self.cells += Self::width(&value);
        let pages = Arc::make_mut(&mut self.pages);
        if self.len.is_multiple_of(PAGE) {
            pages.push(Arc::new(Vec::new()));
        }
        Arc::make_mut(pages.last_mut().unwrap()).push(value);
        self.len += 1;
    }
    // Callers check all bounds, types and budget charges before making a
    // page mutable, including when a write crosses multiple pages.
    fn slot(&mut self, i: usize) -> &mut Value {
        let pages = Arc::make_mut(&mut self.pages);
        &mut Arc::make_mut(&mut pages[i / PAGE])[i % PAGE]
    }

    fn replace(&mut self, i: usize, value: Value) {
        let old = &self[i];
        let old_int = matches!(old, Value::Int(_));
        let old_row = Self::row(old);
        let old_width = Self::width(old);
        self.cells = self.cells - old_width + Self::width(&value);
        self.ints = self.ints - usize::from(old_int) + usize::from(matches!(value, Value::Int(_)));
        self.rows = self.rows - usize::from(old_row) + usize::from(Self::row(&value));
        *self.slot(i) = value;
    }

    fn replace_cell(&mut self, y: usize, x: usize, value: Value) {
        let Value::List(row) = self.slot(y) else {
            unreachable!("validated matrix row")
        };
        let was_numeric = row.integers();
        row.replace(x, value);
        let numeric = row.integers();
        self.rows = self.rows - usize::from(was_numeric) + usize::from(numeric);
    }

    pub(super) fn slice_range(
        &self,
        from: i64,
        to: Option<i64>,
        inclusive: bool,
    ) -> Option<Range<usize>> {
        bounds(self.len, from, to, inclusive)
    }

    // A shared page table can contain pages whose own refcount is still one.
    // Copying a parent page also creates a second reference to its rows.
    fn detach_cost(&self, range: Range<usize>, parent_shared: bool) -> usize {
        if range.is_empty() {
            return 0;
        }
        let shared = parent_shared || Arc::strong_count(&self.pages) > 1;
        let table = if shared {
            size_of_val(self.pages.as_slice())
        } else {
            0
        };
        // An append at a page boundary only needs a new page.
        let end = range.end.div_ceil(PAGE).min(self.pages.len());
        table
            + self.pages[range.start / PAGE..end]
                .iter()
                .filter(|page| shared || Arc::strong_count(page) > 1)
                .map(|page| size_of_val(page.as_slice()))
                .sum::<usize>()
    }
}

impl From<Vec<Value>> for Items {
    fn from(values: Vec<Value>) -> Self {
        if !values.is_empty() && values.len() <= PAGE {
            return Self {
                len: values.len(),
                ints: values.iter().filter(|v| matches!(v, Value::Int(_))).count(),
                rows: values.iter().filter(|v| Self::row(v)).count(),
                cells: values.iter().map(Self::width).sum(),
                pages: Arc::new(vec![Arc::new(values)]),
            };
        }
        values.into_iter().collect()
    }
}
impl<const N: usize> From<[Value; N]> for Items {
    fn from(values: [Value; N]) -> Self {
        values.into_iter().collect()
    }
}
impl std::ops::Index<usize> for Items {
    type Output = Value;
    fn index(&self, i: usize) -> &Value {
        self.get(i).expect("list index")
    }
}

impl FromIterator<Value> for Items {
    fn from_iter<I: IntoIterator<Item = Value>>(values: I) -> Self {
        let mut values = values.into_iter().fuse();
        let mut pages = Vec::new();
        let (mut len, mut ints, mut rows, mut cells) = (0, 0, 0, 0);
        while let Some(first) = values.next() {
            let mut page = Vec::with_capacity(1 + values.size_hint().0.min(PAGE - 1));
            for value in std::iter::once(first).chain(values.by_ref().take(PAGE - 1)) {
                ints += usize::from(matches!(value, Value::Int(_)));
                rows += usize::from(Self::row(&value));
                cells += Self::width(&value);
                page.push(value);
            }
            len += page.len();
            pages.push(Arc::new(page));
        }
        Self {
            pages: Arc::new(pages),
            len,
            ints,
            rows,
            cells,
        }
    }
}

impl<'a> IntoIterator for &'a Items {
    type Item = &'a Value;
    type IntoIter = std::iter::FlatMap<
        std::slice::Iter<'a, Page>,
        std::slice::Iter<'a, Value>,
        fn(&'a Page) -> std::slice::Iter<'a, Value>,
    >;

    fn into_iter(self) -> Self::IntoIter {
        self.pages.iter().flat_map(|page| page.iter())
    }
}

impl From<Items> for Vec<Value> {
    fn from(mut items: Items) -> Self {
        if items.pages.len() == 1 {
            return Arc::unwrap_or_clone(Arc::make_mut(&mut items.pages).pop().unwrap());
        }
        let mut out = Vec::with_capacity(items.len());
        out.extend(items);
        out
    }
}

impl IntoIterator for Items {
    type Item = Value;
    type IntoIter =
        std::iter::FlatMap<std::vec::IntoIter<Page>, Vec<Value>, fn(Page) -> Vec<Value>>;
    fn into_iter(self) -> Self::IntoIter {
        Arc::unwrap_or_clone(self.pages)
            .into_iter()
            .flat_map(Arc::unwrap_or_clone)
    }
}

impl Vm<'_> {
    /// Validate before touching the binding. Holding an extra snapshot of the
    /// destination here would force a page copy on every subsequent write.
    pub(super) fn write_item(
        &mut self,
        target: &mut Value,
        key: Value,
        value: Value,
        declared: Option<&str>,
    ) -> Result<()> {
        self.charge_read(target)?;
        let Value::List(items) = &*target else {
            return Err("type.assignment".into());
        };
        match key {
            Value::Int(i) => {
                let i = usize::try_from(i).map_err(|_| "bounds.index")?;
                let old = items.get(i).ok_or("bounds.index")?;
                if let Some(ty) = declared {
                    self.program.ensure_list_element(ty, &value, 1)?;
                }
                self.charge_replacement(old, &value)?;
                let cost = self.detach_cost(target, i..i + 1, false)?;
                self.detach(cost)?;
                let Value::List(items) = target else {
                    unreachable!()
                };
                items.replace(i, value);
            }
            Value::Range(from, to, inclusive) => {
                let Value::List(replacement) = &value else {
                    return Err("type.expected_list".into());
                };
                let range = items
                    .slice_range(from, to, inclusive)
                    .ok_or("bounds.slice")?;
                if range.len() != replacement.len() {
                    return Err("slice.length".into());
                }
                if let Some(ty) = declared {
                    self.program.ensure(ty, &value)?;
                }
                // Consuming a shared replacement materializes its elements.
                // Account for the replacement, even on a unique destination.
                self.charge_materialized(&value)?;
                let cost = self.detach_cost(target, range.clone(), false)?;
                self.detach(cost)?;
                let (Value::List(items), Value::List(replacement)) = (target, value) else {
                    unreachable!()
                };
                for (i, v) in range.zip(replacement) {
                    items.replace(i, v);
                }
            }
            _ => return Err("type.assignment".into()),
        }
        Ok(())
    }

    pub(super) fn index_value(&mut self, list: &Value, key: &Value) -> Result<Value> {
        if let Value::Dict(entries) = list {
            return self
                .dict_get(entries, key)?
                .ok_or_else(|| "bounds.index".into());
        }
        let value = super::eval::lookup(list, key)?.ok_or("bounds.index")?;
        // List slices allocate fresh pages. Byte slices only change the view.
        if matches!(key, Value::Range(..)) && matches!(list, Value::List(_)) {
            self.charge_materialized(&value)?;
        }
        Ok(value)
    }

    pub(super) fn write_cell(
        &mut self,
        target: &mut Value,
        y: Value,
        x: Value,
        value: Value,
        declared: Option<&str>,
    ) -> Result<()> {
        self.charge_read(target)?;
        let (Value::List(matrix), Value::Int(y), Value::Int(x)) = (&*target, y, x) else {
            return Err("type.index".into());
        };
        let y = usize::try_from(y).map_err(|_| "bounds.index")?;
        let row = matrix.get(y).ok_or("bounds.index")?;
        self.charge_read(row)?;
        let Value::List(items) = row else {
            return Err("type.assignment".into());
        };
        let x = usize::try_from(x).map_err(|_| "bounds.index")?;
        let old = items.get(x).ok_or("bounds.index")?;
        if let Some(ty) = declared {
            self.program.ensure_list_element(ty, &value, 2)?;
        }
        self.charge_replacement(old, &value)?;
        let shared =
            Arc::strong_count(&matrix.pages) > 1 || Arc::strong_count(&matrix.pages[y / PAGE]) > 1;
        let outer = self.detach_cost(target, y..y + 1, false)?;
        let inner = self.detach_cost(row, x..x + 1, shared)?;
        self.detach(outer + inner)?;
        let Value::List(matrix) = target else {
            unreachable!()
        };
        matrix.replace_cell(y, x, value);
        Ok(())
    }

    pub(super) fn charge_materialized(&mut self, value: &Value) -> Result<()> {
        if matches!(value, Value::Bytes(_))
            || matches!(value, Value::List(items) if items.integers() || items.matrix())
        {
            self.charge_for(value, Charge::Materialize)?;
        }
        Ok(())
    }

    pub(super) fn push_item(
        &mut self,
        target: &mut Value,
        value: Value,
        declared: Option<&str>,
    ) -> Result<Value> {
        let Value::List(items) = &*target else {
            return Err("type.expected_list".into());
        };
        let len = items.len();
        if len >= super::eval::MAX_ITEMS {
            return Err("limit.collection".into());
        }
        if let Some(ty) = declared {
            self.program.ensure_list_element(ty, &value, 1)?;
        }
        self.charge_materialized(&value)?;
        let cost = self.detach_cost(target, len..len + 1, false)?;
        self.detach(cost)?;
        let Value::List(items) = target else {
            unreachable!()
        };
        items.push(value);
        Ok(Value::Unit)
    }

    pub(super) fn charge_replacement(&mut self, old: &Value, value: &Value) -> Result<()> {
        // A shared numeric row of the same width adds no cells. An outer
        // matrix with the same height can still contain much wider rows.
        if matches!((old, value), (Value::List(a), Value::List(b))
            if a.integers() && b.integers() && b.len() <= a.len())
        {
            return Ok(());
        }
        self.charge_materialized(value)
    }
    // A direct list parameter shares pages. Validation visits record and
    // field names and borrows each scalar, but never clones the fields.
    // Charge for those visits too, so checking a large argument repeatedly
    // is still bounded. Iteration, writes, composites and returns keep their
    // normal charges. In particular Row::next clones the record it yields.
    pub(super) fn charge_argument(&mut self, value: &Value) -> Result<()> {
        if let Value::List(items) = value {
            if let Some(bytes) = items.record_argument_bytes() {
                self.take_bytes(bytes, Charge::Read, || "list")?;
                self.usage.shared_read_bytes += bytes as u64;
                return Ok(());
            }
        }
        self.charge_read(value)
    }

    // Only numeric snapshots qualify for general reads and returns.
    pub(super) fn charge_read(&mut self, value: &Value) -> Result<()> {
        self.charge_snapshot(value, false)
    }

    pub(super) fn charge_return(&mut self, value: &Value) -> Result<()> {
        self.charge_snapshot(value, true)
    }

    #[inline]
    fn charge_snapshot(&mut self, value: &Value, returned: bool) -> Result<()> {
        let operation = if returned {
            Charge::Return
        } else {
            Charge::Read
        };
        if matches!(value, Value::Bytes(_)) {
            return self.take_bytes(size_of_val(value), operation, || "bytes");
        }
        if let Value::List(items) = value {
            if items.integers() || items.matrix() {
                self.take_bytes(size_of_val(value), operation, || "list")?;
                if returned {
                    self.usage.shared_return_bytes += size_of_val(value) as u64;
                } else {
                    self.usage.shared_read_bytes += size_of_val(value) as u64;
                }
                return Ok(());
            }
        }
        self.charge_for(value, operation)
    }

    fn detach_cost(
        &mut self,
        target: &Value,
        range: Range<usize>,
        parent_shared: bool,
    ) -> Result<usize> {
        let Value::List(items) = target else {
            unreachable!()
        };
        let bytes = items.detach_cost(range, parent_shared);
        if bytes != 0 && !(items.integers() || items.matrix()) {
            self.charge_for(target, Charge::Detach)?;
            return Ok(0);
        }
        Ok(bytes)
    }

    fn detach(&mut self, bytes: usize) -> Result<()> {
        self.take_bytes(bytes, Charge::Detach, || "pages")?;
        self.usage.detach_bytes += bytes as u64;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script::Script;

    #[test]
    fn ragged_rows_keep_their_full_cost_after_replacement_and_append() {
        let row = |n| Value::List(vec![Value::Int(1); n].into());
        let mut matrix: Items = vec![row(2), row(0), row(3)].into();
        let original = matrix.clone();
        assert_eq!(original.matrix_entries(), Some(8));
        matrix.replace(0, row(4));
        matrix.push(row(2));
        matrix.replace_cell(2, 1, Value::Bool(true));
        assert_eq!(matrix.matrix_entries(), None);
        matrix.replace_cell(2, 1, Value::Int(1));
        assert_eq!(matrix.matrix_entries(), Some(13));
        assert_eq!(matrix, [row(4), row(0), row(3), row(2)].into());
        assert_eq!(original.matrix_entries(), Some(8));
        let script = Script::default();
        let mut vm = Vm::new(&script, &[], None);
        let before = vm.bytes_left;
        vm.charge(&Value::List(matrix)).unwrap();
        assert_eq!(before - vm.bytes_left, 14 * size_of::<Value>());
    }

    #[test]
    fn matrix_refusals_keep_the_first_unpaid_row_or_cell() {
        let script = Script::default();
        let matrix = Value::List(
            [
                Value::List([Value::Int(1), Value::Int(2)].into()),
                Value::List([Value::Int(3)].into()),
            ]
            .into(),
        );
        let size = size_of::<Value>();
        for (paid, component) in ["list", "list", "int", "int", "list", "int"]
            .into_iter()
            .enumerate()
        {
            let mut vm = Vm::new(&script, &[], None);
            vm.bytes_left = size * paid + 1;
            assert_eq!(vm.charge(&matrix).unwrap_err(), "limit.memory");
            let refusal = vm.memory_failure.unwrap();
            assert_eq!(refusal.component, component);
            assert_eq!(refusal.requested_bytes, size as u64);
            assert_eq!(refusal.remaining_bytes, 1);
        }
        let wide = Value::List(vec![Value::Int(0); super::super::eval::MAX_ITEMS + 1].into());
        let mut vm = Vm::new(&script, &[], None);
        assert_eq!(
            vm.charge(&Value::List([wide].into())).unwrap_err(),
            "limit.collection"
        );
        let mut deep = matrix;
        for _ in 0..62 {
            deep = Value::Tuple(vec![deep]);
        }
        assert_eq!(vm.charge(&deep).unwrap_err(), "limit.value_depth");
    }

    #[test]
    fn a_shared_list_detaches_only_the_page_being_written() {
        let script = Script::default();
        let mut vm = Vm::new(&script, &[], None);
        let original: Items = (0..130).map(Value::Int).collect();
        let mut target = Value::List(original.clone());
        let expected = 3 * size_of::<Page>() + PAGE * size_of::<Value>();
        vm.write_item(&mut target, Value::Int(64), Value::Int(77), None)
            .unwrap();
        assert_eq!(vm.usage.detach_bytes, expected as u64);
        vm.write_item(&mut target, Value::Int(65), Value::Int(88), None)
            .unwrap();
        assert_eq!(vm.usage.detach_bytes, expected as u64);
        let Value::List(copy) = &target else {
            unreachable!()
        };
        assert!(Arc::ptr_eq(&copy.pages[0], &original.pages[0]));
        assert!(!Arc::ptr_eq(&copy.pages[1], &original.pages[1]));
        assert!(Arc::ptr_eq(&copy.pages[2], &original.pages[2]));
        assert_eq!(original[64], Value::Int(64));
        assert_eq!(copy[64], Value::Int(77));
        assert_eq!(copy[65], Value::Int(88));
        vm.write_item(&mut target, Value::Int(129), Value::Int(3), None)
            .unwrap();
        assert_eq!(
            vm.usage.detach_bytes,
            (expected + 2 * size_of::<Value>()) as u64
        );
    }

    #[test]
    fn failed_writes_leave_shared_storage_untouched() {
        let script = Script::default();
        let mut vm = Vm::new(&script, &[], None);
        let original = Value::List((0..130).map(Value::Int).collect());
        let mut target = original.clone();
        assert!(vm
            .write_item(
                &mut target,
                Value::Int(128),
                Value::Int(150),
                Some("List[int in 0..130]")
            )
            .is_err());
        assert_eq!(target, original);
        assert_eq!(
            vm.write_item(&mut target, Value::Int(130), Value::Int(1), None)
                .unwrap_err(),
            "bounds.index"
        );
        vm.bytes_left = size_of::<Value>();
        assert_eq!(
            vm.write_item(&mut target, Value::Int(63), Value::Int(0), None)
                .unwrap_err(),
            "limit.memory"
        );
        let failure = vm.memory_failure.unwrap();
        assert_eq!((failure.operation, failure.component), ("detach", "pages"));
        assert_eq!(failure.remaining_bytes, 0);
        assert_eq!(
            failure.requested_bytes,
            (3 * size_of::<Page>() + PAGE * size_of::<Value>()) as u64
        );
        assert_eq!(vm.usage.detach_bytes, 0);
        assert_eq!(target, original);
    }

    #[test]
    fn a_parent_snapshot_shares_rows_even_before_their_reference_counts_change() {
        let script = Script::default();
        let mut vm = Vm::new(&script, &[], None);
        let original: Items = (0..65)
            .map(|_| Value::List((0..65).map(Value::Int).collect()))
            .collect();
        let mut target = Value::List(original.clone());
        let table = 2 * size_of::<Page>();
        let page = PAGE * size_of::<Value>();
        // The last page has just one item in each dimension.
        vm.write_cell(
            &mut target,
            Value::Int(64),
            Value::Int(64),
            Value::Int(9),
            None,
        )
        .unwrap();
        let first = 2 * (table + size_of::<Value>());
        assert_eq!(vm.usage.detach_bytes, first as u64);
        // The table is private, but the first outer page is still shared.
        vm.write_cell(
            &mut target,
            Value::Int(0),
            Value::Int(0),
            Value::Int(7),
            None,
        )
        .unwrap();
        let second = first + page + table + page;
        assert_eq!(vm.usage.detach_bytes, second as u64);
        vm.write_cell(
            &mut target,
            Value::Int(0),
            Value::Int(1),
            Value::Int(8),
            None,
        )
        .unwrap();
        assert_eq!(vm.usage.detach_bytes, second as u64);
        let Value::List(old_row) = &original[0] else {
            unreachable!()
        };
        let Value::List(updated) = &target else {
            unreachable!()
        };
        let Value::List(row) = &updated[0] else {
            unreachable!()
        };
        assert_eq!(old_row[0], Value::Int(0));
        assert_eq!(row[0], Value::Int(7));
        assert_eq!(old_row[1], Value::Int(1));
        assert_eq!(row[1], Value::Int(8));
        assert!(Arc::ptr_eq(&old_row.pages[1], &row.pages[1]));
    }

    #[test]
    fn invalid_push_slice_and_cell_do_not_split_or_partially_update_a_snapshot() {
        let script = Script::default();
        let mut vm = Vm::new(&script, &[], None);
        let original: Items = (0..130).map(Value::Int).collect();
        let mut target = Value::List(original.clone());
        let ty = Some("List[int in 0..130]");
        assert!(vm.push_item(&mut target, Value::Int(130), ty).is_err());
        let key = Value::Range(63, Some(65), false);
        let values = Value::List([Value::Int(1), Value::Int(130)].into());
        assert!(vm
            .write_item(&mut target, key.clone(), values.clone(), ty)
            .is_err());
        vm.bytes_left = (4 + PAGE) * size_of::<Value>() + 3 * size_of::<Page>();
        assert_eq!(
            vm.write_item(&mut target, key, values, None).unwrap_err(),
            "limit.memory"
        );
        let Value::List(items) = &target else {
            unreachable!()
        };
        assert!(Arc::ptr_eq(&items.pages, &original.pages));
        let matrix: Items = [target].into();
        let mut grid = Value::List(matrix.clone());
        // A cell write has to pay for both the outer and inner split.
        // There is enough room to split only the outer page.
        vm.bytes_left = 3 * size_of::<Value>() + size_of::<Page>();
        assert_eq!(
            vm.write_cell(&mut grid, Value::Int(0), Value::Int(0), Value::Int(3), None)
                .unwrap_err(),
            "limit.memory"
        );
        let failure = vm.memory_failure.unwrap();
        assert_eq!((failure.operation, failure.component), ("detach", "pages"));
        assert_eq!(
            failure.requested_bytes,
            ((1 + PAGE) * size_of::<Value>() + 4 * size_of::<Page>()) as u64
        );
        assert_eq!(
            failure.remaining_bytes,
            (size_of::<Value>() + size_of::<Page>()) as u64
        );
        let Value::List(items) = grid else {
            unreachable!()
        };
        assert!(Arc::ptr_eq(&items.pages, &matrix.pages));
        assert_eq!(vm.usage.detach_bytes, 0);
    }

    #[test]
    fn changing_a_dynamic_cell_updates_the_numeric_shape_cache_in_both_directions() {
        let script = Script::default();
        let mut vm = Vm::new(&script, &[], None);
        let mut grid = Value::List([Value::List([Value::Int(0)].into())].into());
        vm.write_cell(
            &mut grid,
            Value::Int(0),
            Value::Int(0),
            Value::Str("x".into()),
            None,
        )
        .unwrap();
        assert!(script.ensure("List[List[int]]", &grid).is_err());
        let prior = vm.bytes_left;
        vm.charge_read(&grid).unwrap();
        assert_eq!(prior - vm.bytes_left, 3 * size_of::<Value>() + 1);
        vm.write_cell(&mut grid, Value::Int(0), Value::Int(0), Value::Int(1), None)
            .unwrap();
        script.ensure("List[List[int]]", &grid).unwrap();
        let prior = vm.bytes_left;
        vm.charge_read(&grid).unwrap();
        assert_eq!(prior - vm.bytes_left, size_of::<Value>());
    }

    #[test]
    fn append_does_not_detach_an_untouched_full_page() {
        let script = Script::default();
        let mut vm = Vm::new(&script, &[], None);
        let original: Items = (0..64).map(Value::Int).collect();
        let mut target = Value::List(original.clone());
        vm.push_item(&mut target, Value::Int(9), None).unwrap();
        let Value::List(updated) = &target else {
            unreachable!()
        };
        assert!(Arc::ptr_eq(&updated.pages[0], &original.pages[0]));
        assert_eq!(vm.usage.detach_bytes, size_of::<Page>() as u64);
        let snapshot = target.clone();
        vm.push_item(&mut target, Value::Int(10), None).unwrap();
        assert_eq!(
            vm.usage.detach_bytes,
            (3 * size_of::<Page>() + size_of::<Value>()) as u64
        );
        let Value::List(snapshot) = snapshot else {
            unreachable!()
        };
        assert_eq!(snapshot.len(), 65);
        assert_eq!(snapshot[64], Value::Int(9));
    }
}
