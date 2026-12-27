//! The OID registry, kept both ways: by key, and by class and number. An
//! object found from its number walked every registered key, and catalog
//! queries ask that for each row (`pg_attribute` for each column).

use alloc::collections::BTreeMap;
use alloc::string::String;

use crate::{CowMeta, OidClass};

type Key = (OidClass, String);

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct OidMap {
    by_key: BTreeMap<Key, u32>,
    by_oid: BTreeMap<(OidClass, u32), String>,
    /// each temporary number with the catalog's next number when it was
    /// given, which places it among the catalog's; not in the image
    made_at: BTreeMap<u32, u32>,
}

impl OidMap {
    pub(crate) fn get(&self, key: &Key) -> Option<&u32> {
        self.by_key.get(key)
    }

    pub(crate) fn contains_key(&self, key: &Key) -> bool {
        self.by_key.contains_key(key)
    }

    /// The key of `class` numbered `oid`.
    pub(crate) fn key_of(&self, class: OidClass, oid: u32) -> Option<&str> {
        self.by_oid.get(&(class, oid)).map(String::as_str)
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (&Key, &u32)> {
        self.by_key.iter()
    }

    pub(crate) fn keys(&self) -> impl Iterator<Item = &Key> {
        self.by_key.keys()
    }

    pub(crate) fn values(&self) -> impl Iterator<Item = &u32> {
        self.by_key.values()
    }

    pub(crate) fn len(&self) -> usize {
        self.by_key.len()
    }

    pub(crate) fn by_key(&self) -> &BTreeMap<Key, u32> {
        &self.by_key
    }

    pub(crate) fn insert(&mut self, key: Key, oid: u32) -> Option<u32> {
        let old = self.by_key.insert(key.clone(), oid);
        if let Some(old) = old {
            self.unlink(key.0, old, &key.1);
        }
        self.link(key.0, oid, &key.1);
        old
    }

    pub(crate) fn remove(&mut self, key: &Key) -> Option<u32> {
        let old = self.by_key.remove(key)?;
        self.unlink(key.0, old, &key.1);
        Some(old)
    }

    /// [`Self::remove`] for an object that is gone: its number is never
    /// given again.
    pub(crate) fn forget(&mut self, key: &Key) {
        if let Some(oid) = self.remove(key) {
            self.made_at.remove(&oid);
        }
    }

    pub(crate) fn note_made_at(&mut self, oid: u32, at: u32) {
        self.made_at.insert(oid, at);
    }

    pub(crate) fn made_at(&self, oid: u32) -> Option<u32> {
        self.made_at.get(&oid).copied()
    }

    /// Each temporary number's place moved as `renumbered` moved the
    /// catalog's numbers; one placed at `end`, after them all, to `new_end`.
    pub(crate) fn replace_made_at(
        &mut self,
        renumbered: &BTreeMap<u32, u32>,
        end: u32,
        new_end: u32,
    ) {
        for at in self.made_at.values_mut() {
            *at = renumbered
                .get(at)
                .copied()
                .unwrap_or(if *at == end { new_end } else { *at });
        }
    }

    pub(crate) fn retain(&mut self, mut keep: impl FnMut(&Key, &mut u32) -> bool) {
        self.by_key.retain(|k, o| keep(k, o));
        self.reindex();
    }

    pub(crate) fn extend(&mut self, entries: impl IntoIterator<Item = (Key, u32)>) {
        for (key, oid) in entries {
            self.insert(key, oid);
        }
    }

    /// Two keys numbered alike in one class: the number names the first in
    /// key order, as a walk of the keys found it.
    fn link(&mut self, class: OidClass, oid: u32, key: &str) {
        let at = self
            .by_oid
            .entry((class, oid))
            .or_insert_with(|| String::from(key));
        if key < at.as_str() {
            *at = String::from(key);
        }
    }

    fn unlink(&mut self, class: OidClass, oid: u32, key: &str) {
        if self.by_oid.get(&(class, oid)).is_none_or(|k| k != key) {
            return;
        }
        self.by_oid.remove(&(class, oid));
        let next = (self.by_key.iter()).find(|((c, _), o)| *c == class && **o == oid);
        if let Some(((_, k), _)) = next {
            self.by_oid.insert((class, oid), k.clone());
        }
    }

    fn reindex(&mut self) {
        self.by_oid = BTreeMap::new();
        for ((c, k), o) in &self.by_key {
            self.by_oid.entry((*c, *o)).or_insert_with(|| k.clone());
        }
        // a number no longer given is never given again
        if !self.made_at.is_empty() {
            let live: alloc::collections::BTreeSet<u32> = self.by_key.values().copied().collect();
            self.made_at.retain(|o, _| live.contains(o));
        }
    }
}

impl CowMeta<OidMap> {
    /// Drop the entries `stays` refuses. The registry is made writable, a
    /// copy while another catalog shares it, only when there is one.
    pub(crate) fn keep_only(&mut self, stays: impl Fn(&Key) -> bool) {
        if !self.keys().all(&stays) {
            self.make_mut().retain(|k, _| stays(k));
        }
    }
}

impl From<BTreeMap<Key, u32>> for OidMap {
    fn from(by_key: BTreeMap<Key, u32>) -> Self {
        let mut m = Self {
            by_key,
            by_oid: BTreeMap::new(),
            made_at: BTreeMap::new(),
        };
        m.reindex();
        m
    }
}

#[cfg(test)]
mod tests {
    use alloc::collections::BTreeMap;
    use alloc::format;
    use alloc::string::String;
    use alloc::vec::Vec;

    use super::OidMap;
    use crate::{Catalog, OidClass};

    /// What the registry answered before it kept the numbers: the first
    /// key, in key order, with that number.
    fn walked(m: &OidMap, class: OidClass, oid: u32) -> Option<&str> {
        m.iter()
            .find(|((c, _), o)| *c == class && **o == oid)
            .map(|((_, k), _)| k.as_str())
    }

    #[test]
    fn a_registry_that_holds_what_is_wanted_stays_shared() {
        let mut c = Catalog::new();
        let wanted = |names: &[&str]| -> Vec<(OidClass, String, bool)> {
            let triggers = names
                .iter()
                .map(|n| (OidClass::Trigger, (*n).into(), false));
            triggers.collect()
        };
        c.sync_oids(&[OidClass::Trigger], &wanted(&["1/a", "1/b"]));
        let mark = c.clone();
        c.sync_oids(&[OidClass::Trigger], &wanted(&["1/a", "1/b"]));
        assert!(c.same_oids(&mark));
        c.sync_oids(&[OidClass::Trigger], &wanted(&["1/b"]));
        assert_eq!(c.oid_of(OidClass::Trigger, "1/a"), None);
        assert!(mark.oid_of(OidClass::Trigger, "1/a").is_some());
    }

    #[test]
    fn a_forgotten_number_has_no_place() {
        let mut m = OidMap::default();
        let key = (OidClass::View, String::from("v"));
        m.insert(key.clone(), 7);
        m.note_made_at(7, 3);
        m.forget(&key);
        assert_eq!(m, OidMap::default());
    }

    #[test]
    fn a_number_finds_the_key_a_walk_of_the_keys_found() {
        let classes = [OidClass::Table, OidClass::Type, OidClass::Function];
        let mut m = OidMap::default();
        let mut seed: u32 = 7;
        let mut next = || {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            seed >> 8
        };
        for step in 0..4000 {
            let class = classes[(next() % 3) as usize];
            let key = format!("k{}", next() % 40);
            // few numbers, so two keys share one now and then
            let oid = 16_384 + next() % 30;
            match next() % 10 {
                0..=4 => {
                    m.insert((class, key), oid);
                }
                5 | 6 => {
                    m.remove(&(class, key));
                }
                7 => m.retain(|(_, k), o| k.len() % 2 == 0 || *o % 3 != 0),
                8 => m.extend([((class, key), oid), ((class, String::from("k0")), oid + 1)]),
                _ => {
                    if step % 50 == 0 {
                        let copy: BTreeMap<_, _> = m.by_key().clone();
                        m = copy.into();
                    }
                }
            }
            for class in classes {
                for oid in 16_384..16_384 + 31 {
                    assert_eq!(m.key_of(class, oid), walked(&m, class, oid), "step {step}");
                }
            }
        }
    }
}
