//! Entries determine iteration, equality and JSON order. The index never
//! stores a value, only the first position of a key. Keys cannot be changed
//! through the public API, and updating a value leaves the position alone.
use super::{eval, Charge, Fields, Result, Value, Vm};
use std::collections::{
    btree_map::{Entry, VacantEntry},
    BTreeMap,
};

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

    fn indexed_lookup(&mut self, len: usize, key: &str) -> Result<()> {
        self.usage.dict_lookups += 1;
        self.dictionary_steps(search_cost(len, key))
    }

    fn dict_position(&mut self, entries: &Entries, key: &str) -> Result<Option<usize>> {
        if entries.has_index() {
            // Charge a deterministic logarithmic search, independent of
            // the standard library's node layout and comparison order.
            self.indexed_lookup(entries.len(), key)?;
            return Ok(entries.position(key));
        }
        self.usage.dict_lookups += 1;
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

    // A logical insertion still costs a search, even if Entry reuses the lookup.
    // Charge the entire promotion before changing either structure.
    fn charge_insertion(&mut self, fields: &Fields, key: &str, value: &Value) -> Result<()> {
        self.charge_materialized(value)?;
        let next = fields.len() + 1;
        if next < INDEX_AT {
            return Ok(());
        }
        if next == INDEX_AT {
            for (name, _) in fields.iter() {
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
        let len = entries.len();
        enum Write<'a> {
            Replace(usize),
            Append(String),
            Indexed(VacantEntry<'a, String, usize>),
        }
        let write = if entries.has_index() {
            self.indexed_lookup(len, &k)?;
            match entries.positions.entry(k) {
                Entry::Occupied(entry) => Write::Replace(*entry.get()),
                Entry::Vacant(entry) => Write::Indexed(entry),
            }
        } else {
            match self.dict_position(entries, &k)? {
                Some(i) => Write::Replace(i),
                None => Write::Append(k),
            }
        };
        if !matches!(write, Write::Replace(_)) && len >= eval::MAX_ITEMS {
            return Err("limit.collection".into());
        }
        // Every other entry was checked at the last store. Validate the new
        // one against its original declared type before touching the slot.
        if let Some(ty) = declared {
            self.program.ensure_dict_entry(ty, &value)?;
        }
        match write {
            Write::Replace(i) => {
                self.charge_replacement(&entries.fields[i].1, &value)?;
                entries.fields[i].1 = value;
            }
            Write::Append(key) => {
                self.charge_insertion(&entries.fields, &key, &value)?;
                entries.fields.push((key, value));
                if len + 1 == INDEX_AT {
                    entries.index();
                }
            }
            Write::Indexed(entry) => {
                self.charge_insertion(&entries.fields, entry.key(), &value)?;
                let key = entry.key().clone();
                entry.insert(len);
                entries.fields.push((key, value));
            }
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
    fn one_search_preserves_the_logical_cost_and_failed_writes_are_atomic() {
        let program = Script::parse("fn f() -> int:\n    return 0").unwrap();
        let declared = Some("Dict[str, int]");
        let key = Value::Str("new".into());
        // Short keys. At length 31 the linear scan costs one step, then
        // promotion costs six steps per key. A later insert pays both lookups.
        for (size, cost) in [(31, 1 + 32 * 6), (32, 6 + 6), (63, 6 + 7)] {
            let mut rows = Entries::from(
                (0..size)
                    .map(|i| (i.to_string(), Value::Int(i as i64)))
                    .collect::<Fields>(),
            );
            let before = rows.clone();
            for name in ["0", "new"] {
                let mut vm = Vm::new(&program, &[], None);
                let error = vm
                    .write_dict(
                        &mut rows,
                        Value::Str(name.into()),
                        Value::Bool(true),
                        declared,
                    )
                    .unwrap_err();
                assert_eq!(error, "type.expected Dict[str, int]");
                assert_eq!(rows, before);
            }
            let mut vm = Vm::new(&program, &[], None);
            vm.steps = cost - 1;
            assert_eq!(
                vm.write_dict(&mut rows, key.clone(), Value::Int(1), declared)
                    .unwrap_err(),
                "limit.steps"
            );
            assert_eq!(rows, before);

            let mut vm = Vm::new(&program, &[], None);
            vm.steps = cost;
            vm.write_dict(&mut rows, key.clone(), Value::Int(1), declared)
                .unwrap();
            assert_eq!(vm.steps, 0);
            assert_eq!(vm.usage.dict_steps, cost as u64);
            assert_eq!(vm.usage.dict_lookups, 1);
            assert_eq!(rows.position("new"), Some(size));

            let mut vm = Vm::new(&program, &[], None);
            vm.steps = if size == 63 { 7 } else { 6 };
            vm.write_dict(&mut rows, key.clone(), Value::Int(2), declared)
                .unwrap();
            assert_eq!(vm.steps, 0);
            assert_eq!(vm.usage.dict_lookups, 1);
            assert_eq!(rows.len(), size + 1);
            assert_eq!(&rows[..size], &before[..]);
            assert_eq!(rows[size], ("new".into(), Value::Int(2)));
        }
    }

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
        let mut entries = Entries::from(
            (0..INDEX_AT)
                .map(|i| ("key".into(), Value::Int(i as i64)))
                .collect::<Fields>(),
        );
        let program = Script::parse("fn f() -> int:\n    return 0").unwrap();
        let mut vm = Vm::new(&program, &[], None);
        vm.write_dict(&mut entries, Value::Str("key".into()), Value::Int(42), None)
            .unwrap();
        assert_eq!(entries[0].1, Value::Int(42));
        assert_eq!(entries[1].1, Value::Int(1));
        assert_eq!(entries.position("key"), Some(0));
        assert_eq!(entries.len(), INDEX_AT);
    }
}
