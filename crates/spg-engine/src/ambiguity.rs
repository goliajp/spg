//! A name that could mean two things. A bare column two of a statement's
//! own items have is PostgreSQL's 42702 `column reference "id" is
//! ambiguous`; an ORDER BY name two different outputs carry is its
//! `ORDER BY "id" is ambiguous`.

use alloc::string::String;

use spg_sql::ast::SelectStatement;

use crate::derived_qualifiers::Source;
use crate::eval::EvalError;
use crate::{Engine, EngineError};

/// The ORDER BY refusal, at the name's position; MySQL is left as it was.
pub(crate) fn refuse_ambiguous_output_name(
    stmt: &SelectStatement,
    mysql: bool,
) -> Result<(), EngineError> {
    match crate::orderby::ambiguous_output_name(stmt) {
        Some(c) if !mysql => Err(EngineError::At {
            token: c.token,
            inner: alloc::boxed::Box::new(EngineError::Eval(EvalError::TypeMismatch {
                detail: alloc::format!("ORDER BY \"{}\" is ambiguous", c.name),
            })),
        }),
        _ => Ok(()),
    }
}

/// Whether an item other than the one at `idx` carries the name `name`: a
/// position at a set-returning item then stays a position, as the name
/// would be ambiguous (`generate_series(1, 3) AS a, … AS a ORDER BY 2`).
pub(crate) fn shared_alias(items: &[spg_sql::ast::SelectItem], idx: usize, name: &str) -> bool {
    (items.iter().enumerate()).any(|(i, it)| {
        i != idx
            && matches!(it, spg_sql::ast::SelectItem::Expr { alias: Some(a), .. }
                if a.eq_ignore_ascii_case(name))
    })
}

impl Engine {
    pub(crate) fn source_column_count(&self, source: &Source<'_>, name: &str) -> usize {
        match source {
            Source::Derived(cols) => cols.iter().filter(|n| self.col_name_eq(n, name)).count(),
            Source::Table(t) => t
                .schema()
                .columns
                .iter()
                .filter(|column| self.col_name_eq(crate::derived_names::shown(&column.name), name))
                .count(),
        }
    }

    /// A name two columns of this statement's own items have, or two of
    /// the item it is qualified by (a derived table's `(SELECT 1 AS a, 2 AS
    /// a)`). A USING or NATURAL join merges its name, and a DML
    /// statement's `old` and `new` are its target again.
    pub(crate) fn ambiguous(
        &self,
        from: &spg_sql::ast::FromClause,
        sources: &[(String, Source<'_>)],
        c: &spg_sql::ast::ColumnName,
    ) -> bool {
        let count = |t| self.source_column_count(t, &c.name);
        if let Some(q) = &c.qualifier {
            // a system column a join's rewrite appends is that item's own again
            let named = named_by(sources, q);
            return !crate::select::is_system_column(&c.name)
                && !self.sess().speaks_mysql
                && named.map(|(_, t)| count(t)).sum::<usize>() > 1;
        }
        let merged = from.joins.iter().any(|j| {
            j.natural
                || j.using_cols
                    .as_ref()
                    .is_some_and(|u| u.iter().any(|n| self.col_name_eq(n, &c.name)))
        });
        if self.sess().speaks_mysql || merged {
            return false;
        }
        let target = &sources[0].1;
        let owners = sources.iter().enumerate().filter(|(i, (a, t))| {
            let again = *i > 0
                && matches!(a.as_str(), "old" | "new")
                && crate::column_hint::same_table(t, target);
            !again
        });
        owners.map(|(_, (_, t))| count(t)).sum::<usize>() > 1
    }
}

/// The sources qualifier `q` names: only the one listed as `q` itself when
/// there is one, as two relations sharing a bare name are told apart by
/// the schema one of them is listed with (`s2\0t` beside `t`).
pub(crate) fn named_by<'a, T>(
    sources: &'a [(String, T)],
    q: &'a str,
) -> impl Iterator<Item = &'a (String, T)> {
    let exact = sources.iter().any(|(a, _)| a == q);
    (sources.iter()).filter(move |(a, _)| if exact { a == q } else { labels(a, q) })
}

/// The column listed as `composite` (`q.name`): the one listed under the
/// qualifier itself before one that `same` reaches by a bare name.
pub(crate) fn listed_column<'a>(
    cols: &'a [spg_storage::ColumnSchema],
    composite: &str,
    same: &impl Fn(&str, &str) -> bool,
) -> Option<&'a spg_storage::ColumnSchema> {
    let exact = cols.iter().find(|s| s.name == composite);
    exact.or_else(|| cols.iter().find(|s| same(&s.name, composite)))
}

/// Whether qualifier `q` names the source listed as `a`: a relation
/// written with its schema is named by its bare name too, and a qualifier
/// with `public` names a relation of `public`, as in PostgreSQL 18.6.
pub(crate) fn labels(a: &str, q: &str) -> bool {
    use spg_sql::namespace::{PUBLIC, bare_of, is_qualified, schema_of};
    a == q
        || match (is_qualified(a), is_qualified(q)) {
            (true, false) => bare_of(a) == q,
            (false, true) => schema_of(q) == PUBLIC && bare_of(q) == a,
            _ => false,
        }
}
