//! The counters a catalog and all its clones draw numbers from: a
//! transaction's copy and the committed catalog never give two tables one.

use alloc::sync::Arc;
use core::sync::atomic::{AtomicU64, Ordering::Relaxed};

use crate::Catalog;
use crate::row_header::RelId;

#[derive(Debug, Default)]
pub(crate) struct Counters {
    /// The last [`RelId`] handed out.
    rel: AtomicU64,
}

impl Counters {
    /// A number no table of any clone has had, from 1 (0 is unassigned).
    pub(crate) fn next_rel(&self) -> RelId {
        RelId(self.rel.fetch_add(1, Relaxed) + 1)
    }

    pub(crate) fn raise_rel(&self, to: u64) {
        self.rel.fetch_max(to, Relaxed);
    }
}

impl Catalog {
    /// Hold what `other`, read from an image, holds, and go on drawing from
    /// this catalog's counters: clones made before still draw from them.
    pub fn install(&mut self, mut other: Self) {
        self.counters.raise_rel(other.counters.rel.load(Relaxed));
        other.counters = Arc::clone(&self.counters);
        *self = other;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ColumnSchema, DataType, TableSchema};

    /// Make `name` in `cat`, and the number it took.
    fn make(cat: &mut Catalog, name: &str) -> u64 {
        let i = ColumnSchema::new("i", DataType::Int, true);
        cat.create_table(TableSchema::new(name, alloc::vec![i]))
            .unwrap();
        number(cat, name)
    }

    fn number(cat: &Catalog, name: &str) -> u64 {
        cat.get(name).unwrap().rel_id().0
    }

    #[test]
    fn clones_give_no_two_tables_one_number() {
        let mut committed = Catalog::new();
        assert_eq!(make(&mut committed, "t"), 1);
        let (mut a, mut b) = (committed.clone(), committed.clone());
        assert_eq!(make(&mut a, "a1"), 2);
        assert_eq!(make(&mut b, "b1"), 3);
        assert_eq!(make(&mut a, "a2"), 4);
        assert_eq!(make(&mut committed, "c1"), 5);
    }

    #[test]
    fn a_catalog_read_back_numbers_on_from_its_tables() {
        let mut cat = Catalog::new();
        for name in ["t", "gone", "u"] {
            make(&mut cat, name);
        }
        cat.drop_table("gone");
        let mut back = Catalog::deserialize(&cat.serialize()).unwrap();
        assert_eq!((number(&back, "t"), number(&back, "u")), (1, 2));
        assert_eq!(make(&mut back, "v"), 3);
        // its counters are its own
        assert_eq!(make(&mut cat, "w"), 4);
    }

    #[test]
    fn an_installed_catalog_keeps_the_counters_of_the_clones() {
        let mut committed = Catalog::new();
        make(&mut committed, "t");
        let image = committed.serialize();
        let mut block = committed.clone();
        assert_eq!(make(&mut block, "a1"), 2);
        committed.install(Catalog::deserialize(&image).unwrap());
        assert_eq!(make(&mut committed, "b1"), 3);
        assert_eq!(make(&mut block, "a2"), 4);
    }

    #[test]
    fn an_installed_catalog_raises_the_counters_past_its_tables() {
        let mut other = Catalog::new();
        for name in ["t", "u", "v"] {
            make(&mut other, name);
        }
        let mut committed = Catalog::new();
        committed.install(Catalog::deserialize(&other.serialize()).unwrap());
        assert_eq!(number(&committed, "v"), 3);
        assert_eq!(make(&mut committed, "w"), 4);
    }
}
