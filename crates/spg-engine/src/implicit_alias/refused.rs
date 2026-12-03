//! The qualifiers a statement may not use, marked by the rewrite with why,
//! and PostgreSQL's sentence for each.

use alloc::string::String;

use crate::EngineError;
use crate::eval::EvalError;

/// An entry named by a schema it is not in.
pub(crate) const INVALID_REFERENCE: char = '\u{1}';
/// A bare name two entries share.
pub(crate) const AMBIGUOUS_REFERENCE: char = '\u{2}';
/// `{mark}table{mark}alias`: a table the statement holds under an alias.
pub(crate) const ALIASED_REFERENCE: char = '\u{3}';
/// `{mark}column`, of a bare name two items have a column of.
pub(super) const AMBIGUOUS_COLUMN: char = '\u{4}';
/// `{mark}column{mark}table`, of a bare name only an item out of its sight
/// has a column of; no table where PostgreSQL names none.
pub(super) const UNSEEN_COLUMN: char = '\u{5}';
/// A FROM item joined after the ON that names it.
pub(super) const LATER_REFERENCE: char = '\u{6}';

const MARKS: [char; 6] = [
    LATER_REFERENCE,
    INVALID_REFERENCE,
    AMBIGUOUS_REFERENCE,
    ALIASED_REFERENCE,
    AMBIGUOUS_COLUMN,
    UNSEEN_COLUMN,
];

/// The refusal of a reference through a marked qualifier.
pub(crate) fn refusal(c: spg_sql::ast::ColumnName, mysql: bool) -> EngineError {
    let q = c.qualifier.unwrap_or_default();
    let detail = match q.strip_prefix([UNSEEN_COLUMN, LATER_REFERENCE, INVALID_REFERENCE]) {
        _ if q.starts_with(AMBIGUOUS_COLUMN) => refused_reference(&q),
        Some(_) if mysql && q.starts_with(UNSEEN_COLUMN) => {
            Some(alloc::format!("Unknown column '{}' in 'on clause'", c.name))
        }
        Some(t) if mysql => Some(alloc::format!(
            "Unknown column '{t}.{}' in 'on clause'",
            c.name
        )),
        _ => None,
    };
    let token = c.token;
    let Some(detail) = detail else {
        return EngineError::Eval(EvalError::UnknownQualifier {
            qualifier: q,
            column: c.name,
            token,
        });
    };
    let inner = alloc::boxed::Box::new(EngineError::Eval(EvalError::TypeMismatch { detail }));
    EngineError::At { token, inner }
}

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
    if let Some(t) = q.strip_prefix(LATER_REFERENCE) {
        return Some(alloc::format!(
            "missing FROM-clause entry for table \"{t}\""
        ));
    }
    if let Some(c) = q.strip_prefix(AMBIGUOUS_COLUMN) {
        return Some(alloc::format!("column reference \"{c}\" is ambiguous"));
    }
    if let Some((c, t)) = q
        .strip_prefix(UNSEEN_COLUMN)
        .and_then(|r| r.split_once(UNSEEN_COLUMN))
    {
        let missing = alloc::format!("column \"{c}\" does not exist");
        if t.is_empty() {
            return Some(missing);
        }
        return Some(alloc::format!(
            "{missing}\nDETAIL:  There is a column named \"{c}\" in table \"{t}\", but it \
             cannot be referenced from this part of the query."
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
    exprs.extend(&stmt.distinct_on);
    let from = stmt.from.as_ref();
    exprs.extend(
        from.into_iter()
            .flat_map(|f| f.joins.iter().filter_map(|j| j.on.as_ref())),
    );
    let derived = from.into_iter().flat_map(|f| {
        core::iter::once(&f.primary)
            .chain(f.joins.iter().map(|j| &j.table))
            .filter_map(|t| t.lateral_subquery.as_deref())
    });
    let mut inner = derived.chain(stmt.unions.iter().map(|(_, s)| s));
    first_refused_in(&exprs).or_else(|| inner.find_map(first_refused))
}

/// [`first_refused`] of expressions and the subqueries in them.
pub(crate) fn first_refused_in(exprs: &[&spg_sql::ast::Expr]) -> Option<spg_sql::ast::ColumnName> {
    let mut refs = alloc::vec::Vec::new();
    let mut subs = alloc::vec::Vec::new();
    for e in exprs {
        crate::select::collect_plain_column_refs(e, &mut refs);
        crate::subquery::collect_scalar_subqueries(e, &mut subs);
        crate::subquery::collect_exists_subqueries(e, &mut subs);
    }
    refs.into_iter()
        .find(|c| c.qualifier.as_ref().is_some_and(|q| q.starts_with(MARKS)))
        .or_else(|| subs.into_iter().find_map(first_refused))
}
