//! The collation a B-tree's keys are ordered by.
//!
//! A text column's index keys under the column's collation (its own, else
//! the database's), unless the key names one of its own with `COLLATE`:
//! `CREATE INDEX i ON t (a COLLATE "C")` orders its entries by bytes on a
//! column that compares by a locale, and the other way round. Such a key
//! answers only the queries that ask for its collation, so it is never the
//! column's index.

use crate::{Index, IndexKind, TableSchema};

/// Whether two collation names order text alike: both by bytes, or both by
/// the same locale whatever the spelling of its encoding (`en_US`,
/// `en_US.utf8`).
#[must_use]
pub fn collations_order_alike(a: &str, b: &str) -> bool {
    let (sa, sb) = (
        crate::collation_uses_sort_key(a),
        crate::collation_uses_sort_key(b),
    );
    if !sa || !sb {
        return sa == sb;
    }
    let base = |n: &str| {
        let n = n.trim();
        n.split(['.', '@'])
            .next()
            .unwrap_or(n)
            .to_ascii_lowercase()
            .replace('-', "_")
    };
    base(a) == base(b)
}

/// The column a plain single-column B-tree keys on, when that column holds
/// text compared the PostgreSQL way; `None` for every other index, whose
/// keys a collation has no say in.
///
/// An expression or a composite key is a value or tuple this crate builds
/// from raw cells, and a GIN keys on lexemes or trigrams: reporting any of
/// them as collated would put the entries in one space and the probes in
/// another, which answers no rows (measured, before these exclusions, as
/// `WHERE id = 7 AND s = 'row7'` answering 0 and a MySQL `MATCH … AGAINST`
/// answering nothing). A MySQL column folds case, which is MySQL's model
/// and not a locale's.
fn text_key_column<'a>(schema: &'a TableSchema, idx: &Index) -> Option<&'a crate::ColumnSchema> {
    if idx.expression.is_some()
        || !idx.extra_column_positions.is_empty()
        || !matches!(idx.kind, IndexKind::BTree(_))
    {
        return None;
    }
    let col = schema.columns.get(idx.column_position)?;
    let text = matches!(
        col.ty,
        crate::DataType::Text | crate::DataType::Varchar(_) | crate::DataType::Char(_)
    );
    (text && !matches!(col.collation, crate::Collation::CaseInsensitive)).then_some(col)
}

/// The name a key's `COLLATE` is performed by. A collation `CREATE
/// COLLATION` made is kept as `\u{1}oid\u{1}performed\u{1}shown`.
fn performed(named: &str) -> &str {
    match named.strip_prefix('\u{1}') {
        Some(rest) => rest.split('\u{1}').nth(1).unwrap_or(named),
        None => named,
    }
}

/// The key's own `COLLATE` when it orders differently from `column`'s.
/// MySQL's folding names stay what they were, a spelling for the definition.
fn own_collation<'a>(idx: &'a Index, column: &str, db: &'a str) -> Option<&'a str> {
    let named = performed(idx.collation.as_deref()?);
    let lc = named.trim().to_ascii_lowercase();
    if lc.ends_with("_ci")
        || lc.ends_with("_cs")
        || lc.ends_with("_bin")
        || matches!(lc.as_str(), "binary" | "case_insensitive" | "nocase")
    {
        return None;
    }
    let named = if lc == "default" { db } else { named };
    (!collations_order_alike(named, column)).then_some(named)
}

/// The collation `idx`'s keys are supplied under, when this crate cannot
/// derive them from the cell: a locale (ICU sort keys), or a key collation
/// of the index's own that differs from the column's (byte order included).
pub(crate) fn supplied_key_collation<'a>(
    schema: &'a TableSchema,
    idx: &'a Index,
    db: &'a str,
) -> Option<&'a str> {
    let col = text_key_column(schema, idx)?;
    let column = col.collation_name.as_deref().unwrap_or(db);
    own_collation(idx, column, db).or(Some(column).filter(|n| crate::collation_uses_sort_key(n)))
}

/// Whether `idx` keys under its column's collation and so answers the
/// column's comparisons; `false` for a key with a `COLLATE` of its own that
/// orders differently.
pub(crate) fn follows_column(schema: &TableSchema, idx: &Index, db: &str) -> bool {
    text_key_column(schema, idx).is_none_or(|col| {
        own_collation(idx, col.collation_name.as_deref().unwrap_or(db), db).is_none()
    })
}
