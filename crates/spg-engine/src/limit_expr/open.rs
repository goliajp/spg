//! The row counts a statement still holds as expressions: finding them, and
//! resolving them where the pass over the whole statement does not reach.

use alloc::borrow::Cow;
use alloc::boxed::Box;

use spg_sql::ast::{CteBody, Expr, LimitExpr, SelectStatement, Statement, TableRef};

use crate::eval::EvalError;
use crate::{CancelToken, Engine, EngineError};

/// What a row count is evaluated under: the role of the body it is in, and
/// whether that is nested in a statement that may supply what it reads.
#[derive(Clone, Copy)]
pub(crate) struct By<'a> {
    pub(super) cancel: CancelToken<'a>,
    pub(super) role: Option<&'a str>,
    pub(super) nested: bool,
}

impl<'a> By<'a> {
    pub(super) const fn session(cancel: CancelToken<'a>) -> Self {
        Self {
            cancel,
            role: None,
            nested: false,
        }
    }

    pub(super) const fn nested(self) -> Self {
        Self {
            nested: true,
            ..self
        }
    }
}

pub(crate) const fn is_open(l: &Option<LimitExpr>) -> bool {
    matches!(l, Some(LimitExpr::Expr(_)))
}

pub(super) const fn own_open(s: &SelectStatement) -> bool {
    is_open(&s.limit) || is_open(&s.offset)
}

/// The row counts of `s` still to be evaluated.
pub(crate) fn open_counts_mut(s: &mut SelectStatement) -> impl Iterator<Item = &mut Expr> {
    let counts = s.limit.iter_mut().chain(&mut s.offset);
    counts.filter_map(|l| match l {
        LimitExpr::Expr(e) => Some(&mut **e),
        _ => None,
    })
}

/// Whether a row count of `s` reads the row `s` is run for: a column it
/// names is never one of `s`'s own, nor one of the `siblings` beside it.
pub(crate) fn counts_read_outside(s: &SelectStatement, siblings: &[&str]) -> bool {
    s.limit.iter().chain(&s.offset).any(|l| {
        let LimitExpr::Expr(e) = l else {
            return false;
        };
        let (mut named, mut nested) = (false, false);
        crate::expr_analysis::visit_expr_columns_and_subqueries(
            e,
            &mut |c| {
                let beside = c
                    .qualifier
                    .as_deref()
                    .is_some_and(|q| siblings.contains(&q));
                named |= !c.name.is_empty() && !beside;
            },
            &mut |sub| nested |= crate::subquery::select_is_correlated(sub),
        );
        named || nested
    })
}

fn items(s: &SelectStatement) -> impl Iterator<Item = &TableRef> {
    s.from
        .iter()
        .flat_map(|f| core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)))
}

fn bodies(s: &SelectStatement) -> impl Iterator<Item = &SelectStatement> {
    items(s)
        .filter_map(|t| t.lateral_subquery.as_deref())
        .chain(s.unions.iter().map(|(_, p)| p))
}

/// Whether a row count of `s`, or of a SELECT whose rows are read as part
/// of its own, is an expression.
pub(crate) fn reads_open(s: &SelectStatement) -> bool {
    own_open(s) || bodies(s).any(reads_open)
}

/// Whether a row count in `s`, at any depth, is an expression.
fn holds_open(s: &SelectStatement) -> bool {
    let inside = |e: &Expr| match e {
        Expr::Literal(_) | Expr::Column(_) | Expr::Placeholder(_) => false,
        e => {
            let mut open = |sub: &SelectStatement| {
                if holds_open(sub) { Err(()) } else { Ok(()) }
            };
            e.for_each_subquery(&mut open).is_err()
        }
    };
    own_open(s)
        || crate::uncorrelated::own_exprs_iter(s).any(inside)
        || bodies(s).any(holds_open)
        || (s.ctes.iter()).any(|c| matches!(&c.body, CteBody::Select(b) if holds_open(b)))
}

/// `s` without the row counts still to be evaluated, its own and those of
/// each SELECT whose rows are read as part of its own.
fn drop_open(s: &mut SelectStatement) {
    if is_open(&s.limit) {
        s.limit = None;
    }
    if is_open(&s.offset) {
        s.offset = None;
    }
    let from = s.from.iter_mut();
    let items = from.flat_map(|f| {
        core::iter::once(&mut f.primary).chain(f.joins.iter_mut().map(|j| &mut j.table))
    });
    items
        .filter_map(|t| t.lateral_subquery.as_deref_mut())
        .chain(s.unions.iter_mut().map(|(_, p)| p))
        .for_each(drop_open);
}

/// What is wrong where the column `why` says is missing is of `s` itself: a
/// row count is evaluated once, before there is a row of `s` to read.
pub(super) fn own_column(
    s: &SelectStatement,
    cat: &spg_storage::Catalog,
    label: &str,
    why: &EvalError,
) -> Option<EngineError> {
    let variables = || {
        let msg = alloc::format!("argument of {label} must not contain variables");
        EngineError::Unsupported(msg)
    };
    // 9.1.0 answered this for a bare column of any row, and a qualified one
    // as evaluating it failed
    if crate::replay_mode::older_release() {
        return matches!(why, EvalError::ColumnNotFound { .. }).then(variables);
    }
    let own = |q: &str| {
        items(s).any(|t| {
            let name = || spg_sql::namespace::bare_of(&t.name);
            t.alias.as_deref().unwrap_or_else(name) == q
        })
    };
    let has = |c: &str| {
        crate::subquery::inner_scope_column_names(s, cat).is_none_or(|names| names.contains(c))
    };
    let token = match why {
        EvalError::ColumnNotFound { name, token } if has(name) || own(name) => *token,
        EvalError::UnknownQualifier {
            qualifier,
            column,
            token,
        } if own(qualifier) => {
            if !has(column) {
                return Some(EngineError::Eval(EvalError::QualifiedColumnNotFound {
                    qualifier: qualifier.clone(),
                    column: column.clone(),
                    token: *token,
                }));
            }
            *token
        }
        _ => return None,
    };
    Some(EngineError::At {
        token,
        inner: Box::new(variables()),
    })
}

impl Engine {
    /// The order 9.1.0 took: the sequence and large object calls it folds
    /// into the statement, then the row counts, which read what those left,
    /// then the calls that write, which run over the rows, limited. A call
    /// naming its sequence by a literal outside VALUES is still per row.
    #[inline(never)]
    pub(crate) fn sequences_then_limits_as_older_release(
        &mut self,
        stmt: &mut Statement,
        cancel: CancelToken<'_>,
    ) -> Result<(), EngineError> {
        if crate::replay_mode::older_release() {
            self.pre_resolve_sequence_calls_in_statement(stmt)?;
            self.resolve_limit_exprs_in_statement(stmt, cancel)?;
        }
        Ok(())
    }

    /// `s` with every row count it holds resolved, copied only when one is
    /// an expression: the read paths run a statement they share.
    pub(crate) fn counts_resolved<'s>(
        &self,
        s: &'s SelectStatement,
        cancel: CancelToken<'_>,
    ) -> Result<Cow<'s, SelectStatement>, EngineError> {
        if !holds_open(s) {
            return Ok(Cow::Borrowed(s));
        }
        let mut owned = s.clone();
        self.resolve_limits_in_select(&mut owned, By::session(cancel))?;
        Ok(Cow::Owned(owned))
    }

    /// `s` with the row counts its own rows depend on resolved, where the
    /// pass over the whole statement did not reach them or left them for
    /// each outer row: a view's or a function's body, `LIMIT` over an outer
    /// column. `None` when there is none to resolve.
    #[inline(never)]
    pub(crate) fn own_counts_resolved(
        &self,
        s: &SelectStatement,
        cancel: CancelToken<'_>,
        role: Option<&str>,
    ) -> Result<Option<Box<SelectStatement>>, EngineError> {
        if !reads_open(s) {
            return Ok(None);
        }
        let mut owned = Box::new(s.clone());
        // 9.1.0 evaluated counts in the pass over the whole statement alone:
        // one that pass left, a view's or a CREATE TABLE AS's, limited nothing
        if crate::replay_mode::older_release() {
            drop_open(&mut owned);
            return Ok(Some(owned));
        }
        let by = By {
            cancel,
            role,
            nested: false,
        };
        Ok(self.resolve_read(&mut owned, by)?.then_some(owned))
    }

    /// Whether a count was resolved: one over a row beside it is left.
    fn resolve_read(&self, s: &mut SelectStatement, by: By<'_>) -> Result<bool, EngineError> {
        let mut any = false;
        let from = s.from.iter_mut();
        let items = from.flat_map(|f| {
            core::iter::once(&mut f.primary).chain(f.joins.iter_mut().map(|j| &mut j.table))
        });
        for body in items
            .filter_map(|t| t.lateral_subquery.as_deref_mut())
            .chain(s.unions.iter_mut().map(|(_, p)| p))
        {
            any |= self.resolve_read(body, by.nested())?;
        }
        if own_open(s) {
            let before = open_counts_mut(s).count();
            self.resolve_own(s, by)?;
            any |= open_counts_mut(s).count() < before;
        }
        Ok(any)
    }
}
