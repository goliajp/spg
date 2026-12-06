use crate::QueryResult;

pub(crate) type MergeResult = (QueryResult, MergeStats);

#[derive(Default)]
pub(crate) struct MergeStats {
    pub(crate) inserted: usize,
    pub(crate) updated: usize,
    pub(crate) deleted: usize,
}

impl MergeStats {
    pub(crate) fn affected(&self) -> usize {
        self.inserted + self.updated + self.deleted
    }

    pub(super) fn add_actions(&mut self, other: Self) {
        self.inserted += other.inserted;
        self.updated += other.updated;
        self.deleted += other.deleted;
    }

    pub(crate) fn actions(&self) -> [(&'static str, usize); 3] {
        [
            ("Inserted", self.inserted),
            ("Updated", self.updated),
            ("Deleted", self.deleted),
        ]
    }
}
