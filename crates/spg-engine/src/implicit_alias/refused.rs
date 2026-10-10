//! The qualifiers a statement may not use, marked by the rewrite with why,
//! and PostgreSQL's sentence for each.

use alloc::string::String;

/// An entry named by a schema it is not in.
pub(crate) const INVALID_REFERENCE: char = '\u{1}';
/// A bare name two entries share.
pub(crate) const AMBIGUOUS_REFERENCE: char = '\u{2}';
/// `{mark}table{mark}alias`: a table the statement holds under an alias.
pub(crate) const ALIASED_REFERENCE: char = '\u{3}';

/// The sentence for a qualifier `rewrite` marked as refused.
pub(crate) fn refused_reference(q: &str) -> Option<String> {
    if let Some(t) = q.strip_prefix(INVALID_REFERENCE) {
        return Some(alloc::format!(
            "invalid reference to FROM-clause entry for table \"{t}\" DETAIL: There is an entry \
             for table \"{t}\", but it cannot be referenced from this part of the query."
        ));
    }
    if let Some((t, alias)) = q
        .strip_prefix(ALIASED_REFERENCE)
        .and_then(|r| r.split_once(ALIASED_REFERENCE))
    {
        return Some(alloc::format!(
            "invalid reference to FROM-clause entry for table \"{t}\"\nHINT:  Perhaps you \
             meant to reference the table alias \"{alias}\"."
        ));
    }
    let t = q.strip_prefix(AMBIGUOUS_REFERENCE)?;
    Some(alloc::format!("table reference \"{t}\" is ambiguous"))
}

/// The first reference `stmt` makes through a refused qualifier, in its
/// clauses or in a subquery of them (scalar, EXISTS, derived, a UNION
/// branch): PostgreSQL refuses it before any row is read, so an empty
/// table must not let it pass.
pub(crate) fn first_refused(
    stmt: &spg_sql::ast::SelectStatement,
) -> Option<spg_sql::ast::ColumnName> {
    use spg_sql::ast::SelectItem;
    let refused =
        |q: &str| q.starts_with([INVALID_REFERENCE, AMBIGUOUS_REFERENCE, ALIASED_REFERENCE]);
    let mut exprs: alloc::vec::Vec<&spg_sql::ast::Expr> = stmt
        .items
        .iter()
        .filter_map(|i| match i {
            SelectItem::Expr { expr, .. } => Some(expr),
            _ => None,
        })
        .collect();
    exprs.extend(stmt.where_.iter().chain(&stmt.having));
    exprs.extend(stmt.group_by.iter().flatten());
    exprs.extend(stmt.order_by.iter().map(|o| &o.expr));
    let from = stmt.from.as_ref();
    exprs.extend(
        from.into_iter()
            .flat_map(|f| f.joins.iter().filter_map(|j| j.on.as_ref())),
    );
    let mut refs = alloc::vec::Vec::new();
    let mut subs = alloc::vec::Vec::new();
    for e in &exprs {
        crate::select::collect_plain_column_refs(e, &mut refs);
        crate::subquery::collect_scalar_subqueries(e, &mut subs);
        crate::subquery::collect_exists_subqueries(e, &mut subs);
    }
    if let Some(c) = refs
        .into_iter()
        .find(|c| c.qualifier.as_deref().is_some_and(refused))
    {
        return Some(c);
    }
    let derived = from.into_iter().flat_map(|f| {
        core::iter::once(&f.primary)
            .chain(f.joins.iter().map(|j| &j.table))
            .filter_map(|t| t.lateral_subquery.as_deref())
    });
    subs.into_iter()
        .chain(derived)
        .chain(stmt.unions.iter().map(|(_, s)| s))
        .find_map(first_refused)
}
