//! A renamed relation keeps everything that names it: a partition's or an
//! inheritance child's parent, a sequence's OWNED BY, a trigger, a
//! rule, an extended statistics object and a publication.

use alloc::string::String;
use alloc::sync::Arc;

use crate::{Catalog, PartitionRole};

impl Catalog {
    pub(crate) fn rename_relation_refs(&mut self, old: &str, new: &str) {
        let rename = |s: &mut String| {
            if s == old {
                *s = String::from(new);
            }
        };
        for t in self.tables.iter_mut() {
            let named = match &t.schema.partition_role {
                Some(
                    PartitionRole::Range { parent_name, .. }
                    | PartitionRole::List { parent_name, .. }
                    | PartitionRole::Hash { parent_name, .. }
                    | PartitionRole::Default { parent_name },
                ) => parent_name == old,
                Some(PartitionRole::Inherits { parent_names }) => {
                    parent_names.iter().any(|p| p == old)
                }
                _ => false,
            };
            if !named {
                continue;
            }
            match &mut Arc::make_mut(t).schema_mut().partition_role {
                Some(
                    PartitionRole::Range { parent_name, .. }
                    | PartitionRole::List { parent_name, .. }
                    | PartitionRole::Hash { parent_name, .. }
                    | PartitionRole::Default { parent_name },
                ) => rename(parent_name),
                Some(PartitionRole::Inherits { parent_names }) => {
                    parent_names.iter_mut().for_each(rename)
                }
                _ => {}
            }
        }
        if self
            .sequences
            .values()
            .any(|s| s.owned_by.as_ref().is_some_and(|(t, _)| t == old))
        {
            for seq in self.sequences.make_mut().values_mut() {
                if let Some((t, _)) = &mut seq.owned_by {
                    rename(t);
                }
            }
        }
        self.rename_statistics_table(old, new);
        self.rename_published_table(old, new);
        if self.triggers.iter().any(|t| t.table == old) {
            self.triggers
                .make_mut()
                .iter_mut()
                .for_each(|t| rename(&mut t.table));
        }
        if self.rules.iter().any(|r| r.table == old) {
            self.rules
                .make_mut()
                .iter_mut()
                .for_each(|r| rename(&mut r.table));
        }
    }
}
