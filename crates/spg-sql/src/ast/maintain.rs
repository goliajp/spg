//! REINDEX and CLUSTER.

/// v7.39 (round 535) — which maintenance statement, and therefore what
/// its target names. Measured on PG18: INDEX / TABLE / CLUSTER name a
/// relation, SCHEMA names a schema, and SYSTEM / DATABASE may name only
/// the database the session is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum MaintainKind {
    ReindexRelation,
    ReindexSchema,
    /// `REINDEX DATABASE`: every index of the current database's tables.
    ReindexDatabase,
    /// `REINDEX SYSTEM`: the system catalogs' indexes only.
    ReindexSystem,
    ReindexVerbose(ReindexTarget),
    /// A bare `CLUSTER`.
    Whole,
    ClusterRelation,
}

/// The object named by a `REINDEX (VERBOSE)` statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReindexTarget {
    Index,
    Table,
    Schema,
    Database,
    System,
}

impl ReindexTarget {
    #[must_use]
    pub const fn maintain_kind(self) -> MaintainKind {
        match self {
            Self::Index | Self::Table => MaintainKind::ReindexRelation,
            Self::Schema => MaintainKind::ReindexSchema,
            Self::Database => MaintainKind::ReindexDatabase,
            Self::System => MaintainKind::ReindexSystem,
        }
    }

    pub(super) const fn keyword(self) -> &'static str {
        match self {
            Self::Index => "INDEX",
            Self::Table => "TABLE",
            Self::Schema => "SCHEMA",
            Self::Database => "DATABASE",
            Self::System => "SYSTEM",
        }
    }
}

impl MaintainKind {
    #[must_use]
    pub const fn without_verbose(self) -> Self {
        match self {
            Self::ReindexVerbose(target) => target.maintain_kind(),
            other => other,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MysqlTableOperation {
    Analyze,
    Check,
    Optimize,
    Repair,
    Flush,
}

impl MysqlTableOperation {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Analyze => "analyze",
            Self::Check => "check",
            Self::Optimize => "optimize",
            Self::Repair => "repair",
            Self::Flush => "flush",
        }
    }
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

pub(super) fn write_mysql_operation(
    f: &mut core::fmt::Formatter<'_>,
    operation: MysqlTableOperation,
    tables: &[MaintainedRelation],
) -> core::fmt::Result {
    f.write_str(match operation {
        MysqlTableOperation::Analyze => "ANALYZE TABLE",
        MysqlTableOperation::Check => "CHECK TABLE",
        MysqlTableOperation::Optimize => "OPTIMIZE TABLE",
        MysqlTableOperation::Repair => "REPAIR TABLE",
        MysqlTableOperation::Flush => "FLUSH TABLES",
    })?;
    write_relations(f, tables)
}

pub(super) fn write_mysql_checksum(
    f: &mut core::fmt::Formatter<'_>,
    tables: &[MaintainedRelation],
    quick: bool,
) -> core::fmt::Result {
    f.write_str("CHECKSUM TABLE")?;
    write_relations(f, tables)?;
    f.write_str(if quick { " QUICK" } else { "" })
}
