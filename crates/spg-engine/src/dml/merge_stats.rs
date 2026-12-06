use alloc::{string::String, vec::Vec};

use crate::QueryResult;

#[derive(Clone, Copy)]
pub(super) enum MergeProfile {
    Off,
    Stages,
}

pub(crate) struct MergeStage {
    pub(crate) target: String,
    pub(crate) join_filter: String,
    pub(crate) kind: MergeStageKind,
    pub(crate) keeps_unmatched: bool,
    pub(crate) inputs: MergeInputs,
    pub(crate) candidates: usize,
}

pub(crate) enum MergeStageKind {
    Member,
    Unmatched,
}

pub(crate) type MergeResult = (QueryResult, MergeStats);

#[derive(Default)]
pub(crate) struct MergeStats {
    pub(crate) inserted: usize,
    pub(crate) updated: usize,
    pub(crate) deleted: usize,
    pub(crate) candidates: Option<usize>,
    pub(crate) inputs: Option<MergeInputs>,
    pub(crate) stages: Option<Vec<MergeStage>>,
}

pub(crate) struct MergeInputs {
    pub(crate) source_rows: usize,
    pub(crate) source_member_rows: Vec<usize>,
    pub(crate) source_member_names: Vec<String>,
    pub(crate) target_rows: usize,
}

impl MergeStats {
    pub(crate) fn affected(&self) -> usize {
        self.inserted + self.updated + self.deleted
    }

    pub(super) fn add_partition(&mut self, other: Self) {
        self.inserted += other.inserted;
        self.updated += other.updated;
        self.deleted += other.deleted;
        self.candidates = self.candidates.zip(other.candidates).map(|(a, b)| a + b);
    }

    pub(crate) fn tuple_counts(&self) -> impl Iterator<Item = (&'static str, usize)> {
        [
            ("Inserted", self.inserted),
            ("Updated", self.updated),
            ("Deleted", self.deleted),
        ]
        .into_iter()
        .chain(self.candidates.map(|n| ("Skipped", n - self.affected())))
    }
}
