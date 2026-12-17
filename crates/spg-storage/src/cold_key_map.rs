//! A table's cold rows by the primary key they hold. A cold row is filed
//! under the one index it was frozen through, so one filed under another
//! column than the key's is found by its key only by reading that index
//! whole; the map is that reading, made once. The copies of a table share
//! it until one of them changes its cold locators, indexes or columns, and
//! that one then starts a map of its own.

use super::*;

/// The handle a table and its copies share.
pub type ColdKeyCell = spin::Once<ColdKeyMap>;

/// One cold row: the index that files it, a position in
/// [`ColdKeyMap::indexes`], its key there, and its segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColdKeyEntry {
    pub index: usize,
    pub key: IndexKey,
    pub segment: u32,
}

/// The cold rows of the indexes [`Self::indexes`] names, by the values
/// their primary key columns [`Self::pk`] held when the map was made.
#[derive(Debug, Default)]
pub struct ColdKeyMap {
    pub pk: Vec<usize>,
    pub indexes: Vec<String>,
    incomplete: bool,
    rows: BTreeMap<Vec<IndexKey>, Vec<ColdKeyEntry>>,
}

impl ColdKeyMap {
    #[must_use]
    pub fn new(pk: Vec<usize>, indexes: Vec<String>) -> Self {
        Self {
            pk,
            indexes,
            ..Self::default()
        }
    }

    /// The key `values`, a row of the table, has here: one [`IndexKey`] per
    /// primary key column, as [`IndexKey::from_value`] makes it, which
    /// gives a smallint, an integer and a bigint of one value one key.
    #[must_use]
    pub fn key_of(&self, values: &[Value<'_>]) -> Option<Vec<IndexKey>> {
        (self.pk.iter())
            .map(|&c| values.get(c).and_then(IndexKey::from_value))
            .collect()
    }

    /// Files `entry`, a cold row whose values are `values`. A row no key
    /// can be made of is left out, and the map is then incomplete: a
    /// lookup in it cannot say that a key has no cold row.
    pub fn insert(&mut self, values: &[Value<'_>], entry: ColdKeyEntry) {
        match self.key_of(values) {
            Some(key) => self.rows.entry(key).or_default().push(entry),
            None => self.incomplete = true,
        }
    }

    /// Every cold row was filed.
    #[must_use]
    pub const fn is_complete(&self) -> bool {
        !self.incomplete
    }

    /// The cold rows filed under `key`.
    #[must_use]
    pub fn get(&self, key: &[IndexKey]) -> &[ColdKeyEntry] {
        self.rows.get(key).map_or(&[], Vec::as_slice)
    }
}

impl Table {
    /// The map of this table's cold rows by primary key, once made.
    #[must_use]
    pub fn cold_key_map(&self) -> &ColdKeyCell {
        &self.cold_keys
    }

    /// The cold locators, the indexes or the columns change: this table
    /// takes a new, empty handle. The shared one is never emptied or
    /// written, so a copy that did not change keeps a map that is right.
    pub(crate) fn forget_cold_keys(&mut self) {
        self.cold_keys = Arc::new(spin::Once::new());
    }

    pub(crate) fn push_index(&mut self, index: Index) {
        self.forget_cold_keys();
        self.indices.push(index);
    }

    /// Taken before a rebuild of the indexes: the handle, and the indexes
    /// holding cold rows, the ones a map is made from.
    pub(crate) fn cold_keys_before_rebuild(&self) -> (Arc<ColdKeyCell>, Vec<String>) {
        let names = self.cold_indices().map(|i| i.name.clone()).collect();
        (Arc::clone(&self.cold_keys), names)
    }

    /// A rebuild files the same cold locators under the same names, so the
    /// map it dropped is still right; but it clears `holds_cold` on an index
    /// with no cold locator left, and a map made from that index would then
    /// fail the check on every hit, so the empty handle stays.
    pub(crate) fn cold_keys_after_rebuild(&mut self, kept: (Arc<ColdKeyCell>, Vec<String>)) {
        let (cell, names) = kept;
        if self.cold_indices().map(|i| &i.name).eq(names.iter()) {
            self.cold_keys = cell;
        }
    }
}

impl Catalog {
    /// Whether segment `id` is registered: a cold locator into one that is
    /// not yet, while a follower or an open catches up, resolves to nothing.
    #[must_use]
    pub fn has_cold_segment(&self, id: u32) -> bool {
        self.cold_segments
            .get(id as usize)
            .is_some_and(Option::is_some)
    }
}
