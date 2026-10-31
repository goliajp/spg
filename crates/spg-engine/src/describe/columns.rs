//! The column a name reads in a statement's namespace. A qualified name
//! reads its own FROM item's column: `x.v` over `from u, t x` is `t.v`,
//! where the first `v` of the namespace is `u.v`, and typing it so
//! refused `x.v + 1` when `u.v` is text.

use alloc::borrow::Cow;
use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, SelectItem, SelectStatement};
use spg_sql::namespace::bare_of;
use spg_storage::{Catalog, ColumnSchema, DataType};

/// `ns`, the FROM items' columns in order (`widths` each), followed by a
/// `q.c` copy of each, `q` the item's alias or bare name. They go before
/// any outer columns, so an inner item shadows an outer one of the same
/// name. A `*` lists every column of the namespace, so it gets none.
pub(super) fn qualify(ns: &mut Vec<ColumnSchema>, s: &SelectStatement, widths: &[usize]) {
    let star =
        |i: &SelectItem| matches!(i, SelectItem::Wildcard | SelectItem::QualifiedWildcard(_));
    let Some(from) = &s.from else {
        return;
    };
    if s.items.iter().any(star) {
        return;
    }
    let tables = core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table));
    let mut copies = Vec::new();
    let mut at = 0;
    for (t, w) in tables.zip(widths) {
        let q = t.alias.as_deref().unwrap_or(bare_of(&t.name));
        copies.extend(ns[at..at + w].iter().map(|c| ColumnSchema {
            name: alloc::format!("{q}.{}", c.name),
            ..c.clone()
        }));
        at += w;
    }
    ns.extend(copies);
}

/// `cols`, a statement's own FROM columns as `from_columns` lists them,
/// with their `q.c` copies when a name in the statement is qualified.
pub(crate) fn with_copies<'a>(
    s: &SelectStatement,
    cols: &'a [ColumnSchema],
    cat: &Catalog,
) -> Cow<'a, [ColumnSchema]> {
    let mut qualified = false;
    for e in crate::uncorrelated::own_exprs(s) {
        crate::expr_analysis::visit_expr_columns_and_subqueries(
            e,
            &mut |c| qualified |= c.qualifier.is_some(),
            &mut |_| {},
        );
    }
    let Some(from) = s.from.as_ref().filter(|_| qualified) else {
        return Cow::Borrowed(cols);
    };
    let tables = core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table));
    let widths: Vec<usize> = tables
        .map(|t| {
            cat.get_written(&t.name, t.qualified)
                .map_or(0, |t| t.schema().columns.len())
        })
        .collect();
    let mut ns = cols.to_vec();
    qualify(&mut ns, s, &widths);
    Cow::Owned(ns)
}

/// The column `c` reads. A qualified name reads its item's copy; one with
/// none names an item further out, so it reads only the columns behind
/// the last copy, the outer ones. Otherwise the column of the name
/// (spelled so, else in any case, as MySQL keeps `userId` as declared and
/// folds a reference).
pub(crate) fn column<'a>(cols: &'a [ColumnSchema], c: &ColumnName) -> Option<&'a ColumnSchema> {
    let named = |cols: &'a [ColumnSchema], name: &str| {
        (cols.iter().find(|s| s.name == name))
            .or_else(|| cols.iter().find(|s| s.name.eq_ignore_ascii_case(name)))
    };
    let Some(q) = &c.qualifier else {
        return named(cols, &c.name);
    };
    if let Some(col) = named(cols, &alloc::format!("{}.{}", bare_of(q), c.name)) {
        return Some(col);
    }
    let outer = cols
        .iter()
        .rposition(|s| s.name.contains('.'))
        .map_or(0, |i| i + 1);
    named(&cols[outer..], &c.name)
}

/// The type and nullability of the column `c` reads, else of the one
/// column ending `.name`, else of a system column.
pub(super) fn find(cols: &[ColumnSchema], c: &ColumnName) -> Option<(DataType, bool)> {
    if let Some(col) = column(cols, c) {
        return Some((col.ty, col.nullable));
    }
    let suffix = alloc::format!(".{}", c.name);
    let mut matches = cols.iter().filter(|s| s.name.ends_with(&suffix));
    let Some(first) = matches.next() else {
        // a system column is on every table and in no schema; a user
        // column of the same name was found above and wins
        return Some((crate::select::system_column_type(&c.name)?, false));
    };
    // ambiguous: no arbitrary tiebreak
    if matches.next().is_some() {
        return None;
    }
    Some((first.ty, first.nullable))
}
