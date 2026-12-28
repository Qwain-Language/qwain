//! Borrow a local dictionary for single-key operations. Whole dictionaries
//! still cross calls and assignments by value. Entries stay in insertion order.
use super::{eval, Fields, Result, Value, Vm};

impl Vm<'_> {
    // Without a copy there is no allocation to bill for an entire map.
    // Charge for search work instead, including long same-length keys. A
    // short lookup fits in the expression's own step. The search stops at
    // the first match, just like lookup on a computed dictionary.
    fn dict_position(&mut self, entries: &Fields, key: &str) -> Result<Option<usize>> {
        let mut work = 0;
        let found = entries.iter().position(|(name, _)| {
            work += 1;
            if name.len() != key.len() {
                return false;
            }
            work += key.len() / 16;
            name == key
        });
        self.steps = self.steps.checked_sub(work / 16).ok_or("limit.steps")?;
        Ok(found)
    }

    pub(super) fn dict_get(&mut self, entries: &Fields, key: &Value) -> Result<Option<Value>> {
        let Value::Str(k) = key else {
            return Err("type.index".into());
        };
        Ok(self
            .dict_position(entries, k)?
            .map(|i| entries[i].1.clone()))
    }

    pub(super) fn dict_for_edit(&mut self, entries: &Fields, key: &Value) -> Result<Option<Value>> {
        let item = self.dict_get(entries, key)?;
        if let Some(value) = &item {
            self.charge_read(value)?;
        }
        Ok(item)
    }

    pub(super) fn dict_contains(
        &mut self,
        entries: &Fields,
        key: &Value,
        negate: bool,
    ) -> Result<bool> {
        let Value::Str(k) = key else {
            return Err("type.membership".into());
        };
        Ok(self.dict_position(entries, k)?.is_some() != negate)
    }

    pub(super) fn write_dict(
        &mut self,
        entries: &mut Fields,
        key: Value,
        value: Value,
        declared: Option<&str>,
    ) -> Result<()> {
        let Value::Str(k) = key else {
            return Err("type.assignment".into());
        };
        let index = self.dict_position(entries, &k)?;
        if index.is_none() && entries.len() >= eval::MAX_ITEMS {
            return Err("limit.collection".into());
        }
        // Every other entry was checked at the last store. Validate the new
        // one against its original declared type before touching the slot.
        if let Some(ty) = declared {
            self.program.ensure_dict_entry(ty, &value)?;
        }
        if let Some(i) = index {
            self.charge_replacement(&entries[i].1, &value)?;
            entries[i].1 = value;
        } else {
            self.charge_materialized(&value)?;
            entries.push((k, value));
        }
        Ok(())
    }
}
