//! What a column name of a SELECT reads through derived tables, WITH queries
//! and views.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    ColumnName, Expr, FromClause, JoinKind, SelectItem, SelectStatement, TableRef, UnionKind,
};
use spg_storage::{ColumnSchema, ViewDef};

use crate::mysql_origins::{Ctx, DEPTH, Relation, from_items, relation, shown};

/// Where a column comes from.
pub(crate) enum Source<'a> {
    Stored(&'a ColumnSchema),
    /// An expression, with the SELECT that computes it.
    Computed(Box<(Expr, SelectStatement)>),
    /// What each branch of a UNION gives it.
    Union(Vec<Branch>),
    /// One of a body not read here.
    Unknown,
}

/// A branch of a UNION: how it is added to those before it, what it gives
/// the column, and its SELECT.
pub(crate) type Branch = (UnionKind, Expr, SelectStatement);

pub(crate) struct Traced<'a> {
    pub(crate) source: Source<'a>,
    /// The body of the outermost derived table, WITH query or view it is
    /// read through, when there is one.
    pub(crate) through: Option<Box<SelectStatement>>,
    /// Whether an outer join on the way may pad it with NULLs.
    pub(crate) padded: bool,
}

/// The expression `c` reads, with the SELECT that computes it, when a
/// derived table or a view among the FROM items of `s` computes it, through
/// any that only pass a column on.
pub(crate) fn computed(
    c: &ColumnName,
    s: &SelectStatement,
    cx: &Ctx<'_>,
    depth: usize,
) -> Option<(Expr, SelectStatement)> {
    match trace(c, s, cx, depth)?.source {
        Source::Computed(found) => Some(*found),
        _ => None,
    }
}

/// What `c` of `s`, its WITH queries read in place, reads through any
/// derived table or view that only passes it on; `None` when no FROM item known here has it.
pub(crate) fn trace<'a>(
    c: &ColumnName,
    s: &SelectStatement,
    cx: &Ctx<'a>,
    depth: usize,
) -> Option<Traced<'a>> {
    if depth > DEPTH {
        return None;
    }
    // the first FROM item with a column of the name is the one read
    for (at, t) in from_items(s).into_iter().enumerate() {
        let names_it = (c.qualifier.as_deref()).is_none_or(|q| shown(t).eq_ignore_ascii_case(q));
        let found = match &t.lateral_subquery {
            // a parenthesised join's items go by their own names outside it
            Some(join) if t.nested_join && names_it => {
                trace(&ColumnName::bare(c.name.as_str()), join, cx, depth + 1)
            }
            Some(join) if t.nested_join => trace(c, join, cx, depth + 1),
            _ if names_it => held(c, t, cx, depth),
            _ => None,
        };
        if let Some(mut found) = found {
            found.padded |= s.from.as_ref().is_some_and(|f| padded(f, at));
            return Some(found);
        }
    }
    None
}

/// Whether an outer join pads the `at`th item of `f`.
fn padded(f: &FromClause, at: usize) -> bool {
    use JoinKind::{FullOuter, Left, Right};
    let own = at > 0 && matches!(f.joins[at - 1].kind, Left | FullOuter);
    own || (f.joins[at..].iter()).any(|j| matches!(j.kind, Right | FullOuter))
}

/// What column `c` of `t` reads.
fn held<'a>(c: &ColumnName, t: &TableRef, cx: &Ctx<'a>, depth: usize) -> Option<Traced<'a>> {
    if t.srf_wrapper {
        return None;
    }
    let (body, placed) = match (&t.lateral_subquery, relation(cx.cat, t)) {
        (Some(sub), _) => named(sub, &t.unnest_column_aliases, cx),
        // a WITH query left by its name is one not read here
        (None, _) if cx.ctes.iter().any(|c| c.name.eq_ignore_ascii_case(&t.name)) => return None,
        (None, Some(Relation::Table(table))) => {
            let column = (table.schema().columns.iter())
                .find(|col| col.name.eq_ignore_ascii_case(&c.name))?;
            return Some(Traced {
                source: Source::Stored(column),
                through: None,
                padded: false,
            });
        }
        (None, Some(Relation::View(view))) => view_body(view, cx)?,
        (None, None) => return None,
    };
    let through = |source, body| {
        Some(Traced {
            source,
            through: Some(Box::new(body)),
            padded: false,
        })
    };
    if !placed {
        return through(Source::Unknown, body);
    }
    if !body.unions.is_empty() {
        let source = branches(&c.name, &body, cx);
        return through(source.map_or(Source::Unknown, Source::Union), body);
    }
    let (source, padded) = body.items.iter().find_map(|item| {
        let inner = |c: &ColumnName| {
            trace(c, &body, cx, depth + 1).map(|found| (found.source, found.padded))
        };
        match item {
            SelectItem::Expr { expr, alias } => {
                let name = alias.as_deref().or(match expr {
                    Expr::Column(col) => Some(col.name.as_str()),
                    _ => None,
                });
                if !name.is_some_and(|n| n.eq_ignore_ascii_case(&c.name)) {
                    return None;
                }
                Some(match expr {
                    Expr::Column(col) => inner(col).unwrap_or((Source::Unknown, false)),
                    e => {
                        let found = Box::new((e.clone(), body.clone()));
                        (Source::Computed(found), false)
                    }
                })
            }
            // a `*` passes the columns of its FROM items on
            SelectItem::Wildcard => inner(&ColumnName::bare(c.name.as_str())),
            SelectItem::QualifiedWildcard(q) => {
                inner(&ColumnName::qualified(q.as_str(), c.name.as_str()))
            }
        }
    })?;
    Some(Traced {
        source,
        through: Some(Box::new(body)),
        padded,
    })
}

/// What each branch of the UNION `body` gives its column `name`.
fn branches(name: &str, body: &SelectStatement, cx: &Ctx<'_>) -> Option<Vec<Branch>> {
    let mut first = body.clone();
    let arms = core::mem::take(&mut first.unions);
    let first = starless(&first, cx)?;
    let at = first.items.iter().position(|item| match item {
        SelectItem::Expr {
            alias: Some(alias), ..
        } => alias.eq_ignore_ascii_case(name),
        SelectItem::Expr {
            expr: Expr::Column(c),
            ..
        } => c.name.eq_ignore_ascii_case(name),
        _ => false,
    })?;
    let arms = arms.iter().map(|(kind, arm)| {
        if !arm.unions.is_empty() {
            let (expr, arm) = whole(arm, at);
            return Some((*kind, expr, arm));
        }
        let arm = starless(arm, cx)?;
        let SelectItem::Expr { expr, .. } = arm.items.get(at)? else {
            return None;
        };
        Some((*kind, expr.clone(), arm))
    });
    let SelectItem::Expr { expr, .. } = &first.items[at] else {
        return None;
    };
    let own = (UnionKind::All, expr.clone(), first.clone());
    core::iter::once(Some(own)).chain(arms).collect()
}

/// The `at`th column of `arm`, a UNION within another, as one read from a
/// derived table of it.
fn whole(arm: &SelectStatement, at: usize) -> (Expr, SelectStatement) {
    let name = |n: usize| alloc::format!("c{n}");
    let from = TableRef {
        name: String::from("arm"),
        lateral_subquery: Some(Box::new(arm.clone())),
        unnest_column_aliases: (0..=at).map(name).collect(),
        ..TableRef::default()
    };
    let read = SelectStatement {
        from: Some(FromClause {
            primary: from,
            joins: Vec::new(),
        }),
        ..SelectStatement::default()
    };
    (Expr::Column(ColumnName::bare(name(at).as_str())), read)
}

/// `s` with each `*` spelled out; `None` where a join merges columns, or a
/// FROM item's are not known.
fn starless(s: &SelectStatement, cx: &Ctx<'_>) -> Option<SelectStatement> {
    let star = |i: &SelectItem| !matches!(i, SelectItem::Expr { .. });
    let mut out = s.clone();
    if !s.items.iter().any(star) {
        return Some(out);
    }
    if s.from.as_ref().is_some_and(crate::join_using::merges) {
        return None;
    }
    let mut items = Vec::new();
    for item in out.items.drain(..) {
        let of = match &item {
            SelectItem::Expr { .. } => {
                items.push(item);
                continue;
            }
            SelectItem::Wildcard => None,
            SelectItem::QualifiedWildcard(q) => Some(q.as_str()),
        };
        let named = |t: &&TableRef| of.is_none_or(|q| shown(t).eq_ignore_ascii_case(q));
        for t in from_items(s).into_iter().filter(named) {
            if t.nested_join {
                return None;
            }
            let typing = crate::describe_sample::Typing::Static;
            let cols = crate::describe::relation_columns(t, cx.cat, typing, cx.ctes, 0)?;
            let own = |c: &ColumnSchema| {
                crate::mysql_invisible::visible(c)
                    && !crate::select::is_synthetic_group_col(&c.name)
            };
            items.extend(cols.into_iter().filter(own).map(|c| SelectItem::Expr {
                expr: Expr::Column(ColumnName::qualified(shown(t), c.name)),
                alias: None,
            }));
        }
    }
    out.items = items;
    Some(out)
}

/// `body` with its WITH queries read in place and its leading items named
/// `names`, and whether it is: a WITH query that could not be, and a `*` not
/// spelled out among the items to name, leave its columns unknown.
pub(crate) fn named(
    body: &SelectStatement,
    names: &[String],
    cx: &Ctx<'_>,
) -> (SelectStatement, bool) {
    // a WITH query of the body's own may go by a table's name
    let Some(mut body) = super::with_queries::read_in_place(body) else {
        return (body.clone(), false);
    };
    let star = |i: &SelectItem| !matches!(i, SelectItem::Expr { .. });
    if body.items.iter().take(names.len()).any(star) {
        match starless(&body, cx) {
            Some(spelled) => body = spelled,
            None => return (body, false),
        }
    }
    for (item, name) in body.items.iter_mut().zip(names) {
        if let SelectItem::Expr { alias, .. } = item {
            *alias = Some(name.clone());
        }
    }
    (body, true)
}

/// The body of `view`, as [`named`] with the names its columns are given.
fn view_body(view: &ViewDef, cx: &Ctx<'_>) -> Option<(SelectStatement, bool)> {
    let body = crate::view_database::body(view, cx.cat)?;
    Some(named(&body, &view.columns, cx))
}
