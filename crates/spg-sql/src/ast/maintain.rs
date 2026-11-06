//! REINDEX and CLUSTER.

/// v7.39 (round 535) — which maintenance statement, and therefore what
/// its target names. Measured on PG18: INDEX / TABLE / CLUSTER name a
/// relation, SCHEMA names a schema, and SYSTEM / DATABASE name neither
/// in a way SPG can refuse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum MaintainKind {
    ReindexRelation,
    ReindexSchema,
    /// `REINDEX SYSTEM` / `REINDEX DATABASE`, and a bare `CLUSTER`.
    Whole,
    ClusterRelation,
}

/// A relation a VACUUM or ANALYZE names, with the columns its list names
/// (none for the whole table).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaintainedRelation {
    pub name: alloc::string::String,
    pub columns: alloc::vec::Vec<alloc::string::String>,
}

/// A statement's relation list as it is written, ` a, b (x, y)`; nothing
/// for none.
pub(super) fn write_relations(
    f: &mut core::fmt::Formatter<'_>,
    relations: &[MaintainedRelation],
) -> core::fmt::Result {
    for (i, r) in relations.iter().enumerate() {
        let sep = if i == 0 { " " } else { ", " };
        write!(f, "{sep}{}", super::quote_ident(&r.name))?;
        if !r.columns.is_empty() {
            let cols: alloc::vec::Vec<_> =
                r.columns.iter().map(|c| super::quote_ident(c)).collect();
            write!(f, " ({})", cols.join(", "))?;
        }
    }
    Ok(())
}
