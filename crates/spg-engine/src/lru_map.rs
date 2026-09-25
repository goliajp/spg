//! 9.2.0 — a bounded map from SQL text that forgets the entry used least
//! recently.
//!
//! The query-statistics table and the plan cache each kept their own
//! copy of the same recency queue and found a key in it by comparing from
//! the oldest end, so a lookup compared its text with every older entry.
//! Here each entry carries the tick it was last used at: using one is a
//! map lookup, and only adding a new key to a full map looks for the
//! oldest.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

#[derive(Debug, Clone)]
pub(crate) struct LruMap<V> {
    entries: BTreeMap<String, (V, u64)>,
    clock: u64,
}

impl<V> Default for LruMap<V> {
    fn default() -> Self {
        Self {
            entries: BTreeMap::new(),
            clock: 0,
        }
    }
}

impl<V> LruMap<V> {
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The entry, without counting it as used.
    pub(crate) fn peek(&self, key: &str) -> Option<&V> {
        self.entries.get(key).map(|(v, _)| v)
    }

    /// The entry, counted as used.
    pub(crate) fn touch(&mut self, key: &str) -> Option<&mut V> {
        self.clock += 1;
        let clock = self.clock;
        self.entries.get_mut(key).map(|(v, used)| {
            *used = clock;
            v
        })
    }

    /// Put `value` under `key`, counted as used. A new key in a map that
    /// holds `cap` entries first displaces the one used least recently.
    pub(crate) fn insert(&mut self, key: String, value: V, cap: usize) {
        self.clock += 1;
        if !self.entries.contains_key(&key)
            && self.entries.len() >= cap
            && let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, (_, used))| *used)
                .map(|(k, _)| k.clone())
        {
            self.entries.remove(&oldest);
        }
        self.entries.insert(key, (value, self.clock));
    }

    pub(crate) fn remove(&mut self, key: &str) -> Option<V> {
        self.entries.remove(key).map(|(v, _)| v)
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
    }

    /// Every entry, in key order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&String, &V)> {
        self.entries.iter().map(|(k, (v, _))| (k, v))
    }

    /// Every entry, the one used least recently first.
    pub(crate) fn by_recency(&self) -> Vec<(&String, &V)> {
        let mut all: Vec<(&String, &V, u64)> = self
            .entries
            .iter()
            .map(|(k, (v, used))| (k, v, *used))
            .collect();
        all.sort_by_key(|(_, _, used)| *used);
        all.into_iter().map(|(k, v, _)| (k, v)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_entry_used_least_recently_is_the_one_displaced() {
        let mut m: LruMap<u32> = LruMap::default();
        m.insert("a".into(), 1, 2);
        m.insert("b".into(), 2, 2);
        assert_eq!(m.touch("a"), Some(&mut 1));
        m.insert("c".into(), 3, 2);
        assert_eq!(m.peek("b"), None, "b was used least recently");
        assert_eq!(m.peek("a"), Some(&1));
        let order: Vec<&str> = m.by_recency().iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(order, ["a", "c"]);
        // Replacing a present key displaces nothing.
        m.insert("a".into(), 10, 2);
        assert_eq!(m.len(), 2);
        assert_eq!(m.peek("c"), Some(&3));
    }
}
