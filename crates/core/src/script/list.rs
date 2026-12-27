//! List snapshots share pages. A point update detaches at most one page
//! and the table of page references, even when the caller still owns a row.
use super::{Result, Value, Vm};
use std::sync::Arc;

const PAGE: usize = 64;
type Page = Arc<Vec<Value>>;

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Items {
    pages: Arc<Vec<Page>>,
    len: usize,
    ints: usize,
    rows: usize,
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
    pub fn iter(&self) -> impl Iterator<Item = &Value> {
        self.pages.iter().flat_map(|page| page.iter())
    }
    pub(super) fn integers(&self) -> bool {
        self.ints == self.len
    }
    pub(super) fn matrix(&self) -> bool {
        self.rows == self.len
    }
    fn row(value: &Value) -> bool {
        matches!(value, Value::List(items) if items.integers())
    }
    pub(super) fn push(&mut self, value: Value) {
        self.ints += usize::from(matches!(value, Value::Int(_)));
        self.rows += usize::from(Self::row(&value));
        let pages = Arc::make_mut(&mut self.pages);
        if self.len.is_multiple_of(PAGE) {
            pages.push(Arc::new(Vec::new()));
        }
        Arc::make_mut(pages.last_mut().unwrap()).push(value);
        self.len += 1;
    }
    pub(super) fn replace(&mut self, i: usize, value: Value) -> Result<()> {
        let old = self.get(i).ok_or("bounds.index")?;
        let old_int = matches!(old, Value::Int(_));
        let old_row = Self::row(old);
        self.ints = self.ints - usize::from(old_int) + usize::from(matches!(value, Value::Int(_)));
        self.rows = self.rows - usize::from(old_row) + usize::from(Self::row(&value));
        let pages = Arc::make_mut(&mut self.pages);
        Arc::make_mut(&mut pages[i / PAGE])[i % PAGE] = value;
        Ok(())
    }
    // A shared page table can contain pages whose own refcount is still one.
    fn detach_cost(&self, i: usize) -> usize {
        let shared = Arc::strong_count(&self.pages) > 1;
        let table = if shared {
            size_of_val(self.pages.as_slice())
        } else {
            0
        };
        table
            + self
                .pages
                .get(i / PAGE)
                .filter(|page| shared || Arc::strong_count(page) > 1)
                .map_or(0, |page| size_of_val(page.as_slice()))
    }
}

impl From<Vec<Value>> for Items {
    fn from(values: Vec<Value>) -> Self {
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
        let mut items = Self::default();
        for v in values {
            items.push(v);
        }
        items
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
        if let Some(ty) = declared {
            self.program.ensure_list_item(ty, &value)?;
        }
        self.charge_update(target, &key, &value)?;
        Self::update_item(target, key, value)
    }

    pub(super) fn index_value(&mut self, list: &Value, key: &Value) -> Result<Value> {
        let value = super::eval::lookup(list, key)?.ok_or("bounds.index")?;
        // A slice allocates fresh pages, whereas an indexed row shares them.
        if matches!(key, Value::Range(..)) {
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
    ) -> Result<()> {
        if !matches!(
            (&target, &y, &x),
            (Value::List(_), Value::Int(_), Value::Int(_))
        ) {
            return Err("type.index".into());
        }
        let mut row = self.index_value(target, &y)?;
        self.charge_read(&row)?;
        self.charge_update(&row, &x, &value)?;
        Self::update_item(&mut row, x, value)?;
        self.charge_update(target, &y, &row)?;
        Self::update_item(target, y, row)
    }

    pub(super) fn charge_materialized(&mut self, value: &Value) -> Result<()> {
        if matches!(value, Value::List(items) if items.integers() || items.matrix()) {
            self.charge(value)?;
        }
        Ok(())
    }

    pub(super) fn charge_push(&mut self, target: &Value, value: &Value) -> Result<()> {
        if let Value::List(items) = target {
            self.charge_materialized(value)?;
            self.detach(target, items.len())?;
        }
        Ok(())
    }

    pub(super) fn charge_update(
        &mut self,
        target: &Value,
        key: &Value,
        value: &Value,
    ) -> Result<()> {
        if let (Value::List(items), Value::Int(i)) = (target, key) {
            let i = usize::try_from(*i).map_err(|_| "bounds.index")?;
            if i >= items.len() {
                return Err("bounds.index".into());
            }
            // Replacing a shared row of the same width need not duplicate
            // its cells. Account for growth of the logical matrix as well.
            if let (Value::List(old), Value::List(new)) = (&items[i], value) {
                if new.len() > old.len() {
                    self.charge_materialized(value)?;
                }
            } else {
                self.charge_materialized(value)?;
            }
            self.detach(target, i)?;
        } else {
            self.charge_materialized(target)?;
        }
        Ok(())
    }
    // Only numeric snapshots qualify. Composite construction, data crossing
    // the host boundary and the stream state limit always use the full size.
    pub(super) fn charge_read(&mut self, value: &Value) -> Result<()> {
        self.charge_snapshot(value, false)
    }

    pub(super) fn charge_return(&mut self, value: &Value) -> Result<()> {
        self.charge_snapshot(value, true)
    }

    fn charge_snapshot(&mut self, value: &Value, returned: bool) -> Result<()> {
        if let Value::List(items) = value {
            if items.integers() || items.matrix() {
                self.bytes_left = self
                    .bytes_left
                    .checked_sub(size_of_val(value))
                    .ok_or("limit.memory")?;
                if returned {
                    self.usage.shared_return_bytes += size_of_val(value) as u64;
                } else {
                    self.usage.shared_read_bytes += size_of_val(value) as u64;
                }
                return Ok(());
            }
        }
        self.charge(value)
    }

    fn detach(&mut self, target: &Value, i: usize) -> Result<()> {
        if let Value::List(items) = target {
            let bytes = items.detach_cost(i);
            if bytes != 0 && !(items.integers() || items.matrix()) {
                return self.charge(target);
            }
            self.bytes_left = self.bytes_left.checked_sub(bytes).ok_or("limit.memory")?;
            self.usage.detach_bytes += bytes as u64;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script::Script;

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
        assert_eq!(target, original);
    }
}
