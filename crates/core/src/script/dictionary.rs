//! Entries determine iteration, equality and JSON order. The index never
//! stores a value, only the first position of a key. Keys cannot be changed
//! through the public API, and updating a value leaves the position alone.
use super::{eval, Charge, Fields, Result, Value, Vm};
use std::collections::BTreeMap;

const INDEX_AT: usize = 32;

/// Insertion-ordered dictionary. Construct from a vector of key/value pairs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entries {
    fields: Fields,
    positions: BTreeMap<String, usize>,
}

impl std::ops::Deref for Entries {
    type Target = [(String, Value)];
    fn deref(&self) -> &Self::Target {
        &self.fields
    }
}

impl From<Fields> for Entries {
    fn from(fields: Fields) -> Self {
        let mut entries = Self {
            fields,
            positions: BTreeMap::new(),
        };
        if entries.len() >= INDEX_AT {
            entries.index();
        }
        entries
    }
}

impl Entries {
    fn index(&mut self) {
        for (i, (key, _)) in self.fields.iter().enumerate() {
            self.positions.entry(key.clone()).or_insert(i);
        }
    }

    pub(super) fn indexed(fields: Fields, positions: BTreeMap<String, usize>) -> Self {
        if fields.len() < INDEX_AT {
            return fields.into();
        }
        Self { fields, positions }
    }

    pub(super) fn has_index(&self) -> bool {
        !self.positions.is_empty()
    }

    pub(super) fn position(&self, key: &str) -> Option<usize> {
        if self.has_index() {
            return self.positions.get(key).copied();
        }
        self.fields.iter().position(|(name, _)| name == key)
    }

    fn append(&mut self, key: String, value: Value) {
        if self.has_index() {
            self.positions.insert(key.clone(), self.len());
        }
        self.fields.push((key, value));
        if self.len() == INDEX_AT {
            self.index();
        }
    }
}

impl Vm<'_> {
    pub(super) fn charge_index_key(&mut self, key: &str, op: Charge) -> Result<()> {
        self.take_bytes(size_of::<(String, usize)>() + key.len(), op, || {
            "dict_index"
        })
    }

    fn dictionary_steps(&mut self, n: usize) -> Result<()> {
        self.spend_steps(n, "dict_lookup")?;
        self.usage.dict_steps += n as u64;
        Ok(())
    }

    fn dict_position(&mut self, entries: &Entries, key: &str) -> Result<Option<usize>> {
        self.usage.dict_lookups += 1;
        if entries.has_index() {
            // Charge a deterministic logarithmic search, independent of
            // the standard library's node layout and comparison order.
            self.dictionary_steps(search_cost(entries.len(), key))?;
            return Ok(entries.position(key));
        }
        let mut work = 0;
        let found = entries.iter().position(|(name, _)| {
            work += 1;
            if name.len() != key.len() {
                return false;
            }
            work += key.len() / 16;
            name == key
        });
        self.dictionary_steps(work / 16)?;
        Ok(found)
    }

    // Pay for new storage and the second tree walk before mutating either
    // structure. At promotion count every key, including the pending one.
    fn reserve_index(&mut self, entries: &Entries, key: &str) -> Result<()> {
        let next = entries.len() + 1;
        if next < INDEX_AT {
            return Ok(());
        }
        if next == INDEX_AT {
            for (name, _) in entries.iter() {
                self.dictionary_steps(search_cost(next, name))?;
                self.charge_index_key(name, Charge::Materialize)?;
            }
        }
        self.dictionary_steps(search_cost(next, key))?;
        self.charge_index_key(key, Charge::Materialize)
    }

    pub(super) fn dict_get(&mut self, entries: &Entries, key: &Value) -> Result<Option<Value>> {
        let Value::Str(k) = key else {
            return Err("type.index".into());
        };
        Ok(self
            .dict_position(entries, k)?
            .map(|i| entries[i].1.clone()))
    }

    pub(super) fn dict_for_edit(
        &mut self,
        entries: &Entries,
        key: &Value,
    ) -> Result<Option<Value>> {
        let item = self.dict_get(entries, key)?;
        if let Some(value) = &item {
            self.charge_read(value)?;
        }
        Ok(item)
    }

    pub(super) fn dict_contains(
        &mut self,
        entries: &Entries,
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
        entries: &mut Entries,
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
            entries.fields[i].1 = value;
        } else {
            self.charge_materialized(&value)?;
            self.reserve_index(entries, &k)?;
            entries.append(k, value);
        }
        Ok(())
    }
}

fn search_cost(n: usize, key: &str) -> usize {
    (1 + n.ilog2() as usize) * (1 + key.len() / 16)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script::Script;

    #[test]
    fn refusing_index_storage_never_changes_the_original_dictionary() {
        let program = Script::parse("fn f() -> int:\n    return 0").unwrap();
        for size in [INDEX_AT - 1, INDEX_AT, INDEX_AT + 1] {
            let mut rows = Entries::from(
                (0..size)
                    .map(|i| (i.to_string(), Value::Int(i as i64)))
                    .collect::<Fields>(),
            );
            let before = rows.clone();
            let mut vm = Vm::new(&program, &[], None);
            vm.bytes_left = 0;
            let key = Value::Str("new".into());
            assert_eq!(
                vm.write_dict(&mut rows, key.clone(), Value::Bool(true), None)
                    .unwrap_err(),
                "limit.memory"
            );
            assert_eq!(rows, before);
            assert_eq!(rows.position("new"), None);
            let mut vm = Vm::new(&program, &[], None);
            vm.write_dict(&mut rows, key, Value::Bool(true), None)
                .unwrap();
            assert_eq!(rows.position("new"), Some(size));
            assert_eq!(before.position("new"), None);
            assert_eq!(rows.position("0"), Some(0));
        }
    }

    #[test]
    fn an_index_does_not_change_the_first_duplicate_supplied_by_a_host() {
        let entries = Entries::from(
            (0..INDEX_AT)
                .map(|i| ("key".into(), Value::Int(i as i64)))
                .collect::<Fields>(),
        );
        assert_eq!(entries.position("key"), Some(0));
        assert_eq!(entries.len(), INDEX_AT);
    }
}
