//! The column a name reads in a statement's namespace. A qualified name
//! reads its own FROM item's column: `x.v` over `from u, t x` is `t.v`,
//! where the first `v` of the namespace is `u.v`, and typing it so
//! refused `x.v + 1` when `u.v` is text.

use alloc::borrow::Cow;
use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, Expr, SelectItem, SelectStatement, TableRef};
use spg_sql::namespace::bare_of;
use spg_storage::{Catalog, ColumnSchema, DataType};

/// Columns of a catalog table or of a standalone VALUES item.
pub(crate) fn item_columns<'a>(
    cat: &'a Catalog,
    item: &TableRef,
) -> Option<Cow<'a, [ColumnSchema]>> {
    if !item.lateral
        && let Some(rows) = item.values_rows()
    {
        // correlated cells and parameters are typed once the caller supplies their scope
        if !rows.flatten().all(scope_independent) {
            return None;
        }
        return super::relation_columns(item, cat, super::Typing::Static, &[], 0).map(Cow::Owned);
    }
    if !item.names_a_relation() {
        return None;
    }
    let table = cat.get_written(&item.name, item.qualified)?;
    Some(Cow::Borrowed(&table.schema().columns))
}

fn scope_independent(item: &SelectItem) -> bool {
    let SelectItem::Expr { expr, .. } = item else {
        return false;
    };
    let mut independent = true;
    super::walk_expr(expr, &mut |node| {
        independent &= !matches!(
            node,
            Expr::Column(_)
                | Expr::Placeholder(_)
                | Expr::ScalarSubquery(_)
                | Expr::Exists { .. }
                | Expr::InSubquery { .. }
        );
    });
    independent
}

/// Columns in FROM order, borrowing a lone catalog table's schema.
pub(crate) fn from_columns<'a>(
    cat: &'a Catalog,
    stmt: &SelectStatement,
) -> Cow<'a, [ColumnSchema]> {
    let Some(from) = &stmt.from else {
        return Cow::Borrowed(&[]);
    };
    let mut items = core::iter::once(&from.primary)
        .chain(from.joins.iter().map(|j| &j.table))
        .filter_map(|item| item_columns(cat, item))
        .peekable();
    let Some(first) = items.next() else {
        return Cow::Borrowed(&[]);
    };
    if items.peek().is_none() {
        return first;
    }
    let mut cols = first.into_owned();
    for item in items {
        cols.extend_from_slice(&item);
    }
    Cow::Owned(cols)
}

/// `ns`, the FROM items' columns in order (`widths` each), followed by a
/// `q.c` copy of each, `q` the item's alias or bare name. They go before
/// any outer columns, so an inner item shadows an outer one of the same
/// name.
fn qualify(ns: &mut Vec<ColumnSchema>, s: &SelectStatement, widths: &[usize]) {
    let Some(from) = &s.from else {
        return;
    };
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

/// [`qualify`], unless `s` has a `*`, which lists every column of `ns`.
pub(super) fn qualify_unstarred(ns: &mut Vec<ColumnSchema>, s: &SelectStatement, widths: &[usize]) {
    if s.items.iter().all(|i| matches!(i, SelectItem::Expr { .. })) {
        qualify(ns, s, widths);
    }
}

/// The columns an expression of `s` reads: a lone table's own, else those
/// `item` gives each FROM item, a `q.c` copy of each, and then `outer`.
pub(crate) fn in_scope<'a>(
    s: &SelectStatement,
    cat: &'a Catalog,
    outer: &'a [ColumnSchema],
    item: &dyn Fn(&TableRef) -> Vec<ColumnSchema>,
) -> Cow<'a, [ColumnSchema]> {
    let Some(from) = &s.from else {
        return Cow::Borrowed(outer);
    };
    let lone = from.joins.is_empty() && outer.is_empty() && from.primary.names_a_relation();
    if let Some(t) = lone
        .then(|| cat.get_written(&from.primary.name, from.primary.qualified))
        .flatten()
    {
        return Cow::Borrowed(t.schema().columns.as_slice());
    }
    let (mut cols, mut copies) = (Vec::new(), Vec::new());
    for t in core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table)) {
        let q = t.alias.as_deref().unwrap_or(bare_of(&t.name));
        for c in item(t) {
            copies.push(ColumnSchema {
                name: alloc::format!("{q}.{}", c.name),
                ..c.clone()
            });
            cols.push(c);
        }
    }
    cols.extend(copies);
    cols.extend_from_slice(outer);
    Cow::Owned(cols)
}

/// `cols`, a statement's own FROM columns as `from_columns` lists them,
/// with their `q.c` copies when a name in the statement is qualified, or
/// stands in a node the walk does not enter, which it reports nameless.
pub(crate) fn with_copies<'a>(
    s: &SelectStatement,
    cols: &'a [ColumnSchema],
    cat: &Catalog,
) -> Cow<'a, [ColumnSchema]> {
    let mut qualified = false;
    for e in crate::uncorrelated::own_exprs(s) {
        crate::expr_analysis::visit_expr_columns_and_subqueries(
            e,
            &mut |c| qualified |= c.qualifier.is_some() || c.name.is_empty(),
            &mut |_| {},
        );
    }
    if !qualified {
        return Cow::Borrowed(cols);
    }
    Cow::Owned(copied(s, cols, cat))
}

/// `cols`, a statement's own FROM columns, with their `q.c` copies.
pub(crate) fn copied(
    s: &SelectStatement,
    cols: &[ColumnSchema],
    cat: &Catalog,
) -> Vec<ColumnSchema> {
    let mut ns = cols.to_vec();
    let Some(from) = &s.from else {
        return ns;
    };
    let tables = core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table));
    let widths: Vec<usize> = tables
        .map(|t| item_columns(cat, t).map_or(0, |cols| cols.len()))
        .collect();
    qualify(&mut ns, s, &widths);
    ns
}

/// `from_columns`, where a qualified name reads its own FROM item's
/// column rather than the first of that name.
pub(crate) fn named<'a>(cat: &'a Catalog, stmt: &SelectStatement) -> Cow<'a, [ColumnSchema]> {
    let cols = from_columns(cat, stmt);
    if stmt.from.as_ref().is_none_or(|f| f.joins.is_empty()) {
        return cols;
    }
    let copied = match with_copies(stmt, &cols, cat) {
        Cow::Owned(c) => Some(c),
        Cow::Borrowed(_) => None,
    };
    copied.map_or(cols, Cow::Owned)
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

/// The type and nullability of the column `c` reads, else, for a bare
/// name, of the one column ending `.name`, else of a system column.
pub(super) fn find(cols: &[ColumnSchema], c: &ColumnName) -> Option<(DataType, bool)> {
    if let Some(col) = column(cols, c) {
        return Some((col.ty, col.nullable));
    }
    let suffix = alloc::format!(".{}", c.name);
    let bare = c.qualifier.is_none();
    let mut matches = (cols.iter()).filter(|s| bare && s.name.ends_with(&suffix));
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
