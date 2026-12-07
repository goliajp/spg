use core::fmt;

use super::{CreateTableStatement, PartitionBySpec, PartitionKindAst, quote_ident};

impl fmt::Display for CreateTableStatement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.unlogged {
            "CREATE UNLOGGED TABLE "
        } else {
            "CREATE TABLE "
        })?;
        if self.if_not_exists {
            f.write_str("IF NOT EXISTS ")?;
        }
        write!(f, "{}", quote_ident(&self.name))?;
        // v7.37.6-B — `PARTITION OF parent <bounds>` child form has no column list and no
        // constraints; the table inherits its columns from the parent at engine-DDL time.
        if let Some(spec) = &self.partition_of {
            write!(
                f,
                " PARTITION OF {} {}",
                quote_ident(&spec.parent_name),
                spec.bounds
            )?;
            return write_partition_by(f, self.partition_by.as_ref());
        }
        f.write_str(" (")?;
        for (i, col) in self.columns.iter().enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            write!(f, "{col}")?;
        }
        // v7.6.0 — render FK constraints in table-level form, after the column list. WAL replay
        // round-trips through Display, so every FK must serialise here for replay to reconstruct
        // the schema bit-for-bit.
        for fk in &self.foreign_keys {
            f.write_str(", ")?;
            write!(f, "{fk}")?;
        }
        // v7.13.0 — render table-level constraints (PRIMARY KEY / UNIQUE / CHECK) so WAL replay
        // reconstructs them. Inline column-level UNIQUE / CHECK get lifted to this list at parse
        // time, so emitting only here avoids double-counting.
        for tc in &self.table_constraints {
            f.write_str(", ")?;
            write!(f, "{tc}")?;
        }
        f.write_str(")")?;
        if let Some((first, rest)) = self.inherits.split_first() {
            write!(f, " INHERITS ({first}", first = quote_ident(first))?;
            for parent in rest {
                write!(f, ", {}", quote_ident(parent))?;
            }
            f.write_str(")")?;
        }
        write_partition_by(f, self.partition_by.as_ref())
    }
}

/// The ` PARTITION BY …` suffix of a partitioned table, after its columns
/// or its bounds; nothing for any other table.
fn write_partition_by(f: &mut fmt::Formatter<'_>, spec: Option<&PartitionBySpec>) -> fmt::Result {
    let Some(spec) = spec else {
        return Ok(());
    };
    f.write_str(" PARTITION BY ")?;
    match spec.kind {
        PartitionKindAst::Range => f.write_str("RANGE ")?,
        PartitionKindAst::List => f.write_str("LIST ")?,
        PartitionKindAst::Hash => f.write_str("HASH ")?,
    }
    f.write_str("(")?;
    for (i, col) in spec.key_columns.iter().enumerate() {
        if i > 0 {
            f.write_str(", ")?;
        }
        f.write_str(&quote_ident(col))?;
    }
    f.write_str(")")
}
