//! The collation each expression derives and how strongly, as PostgreSQL
//! assigns them: a `COLLATE` clause is explicit, a column's declaration
//! implicit, a text literal or an undeclared column the database default.
//! Explicit beats implicit, which beats the default; two different
//! explicit ones are refused on the spot; two different implicit ones
//! leave the expression without one, which only matters where something
//! has to sort or compare by it. A node whose result cannot carry a
//! collation (a comparison, `length()`) hands its parent none.

use alloc::boxed::Box;
use alloc::string::String;

use spg_sql::ast::{BinOp, Expr, SrcToken};

use super::Walk;
use super::scope::Scope;
use crate::EngineError;

#[derive(Debug, Clone)]
pub(super) enum Derived {
    None,
    /// A query's output column that two implicit collations met in: it
    /// has none, and yields to any other source.
    Indeterminate,
    Default,
    Implicit(String, SrcToken),
    Explicit(String, SrcToken),
    /// Two different implicit collations; the place is the second's.
    Conflict(String, String, SrcToken),
}

fn located(at: SrcToken, inner: EngineError) -> EngineError {
    match at.index() {
        Some(_) => EngineError::At {
            token: at,
            inner: Box::new(inner),
        },
        None => inner,
    }
}

fn mismatch(kind: &str, first: &str, second: &str, at: SrcToken) -> EngineError {
    let inner = EngineError::Raised {
        sqlstate: "42P21".into(),
        message: alloc::format!(
            "collation mismatch between {kind} collations \"{}\" and \"{}\"",
            crate::collate_identity::shown(first),
            crate::collate_identity::shown(second)
        ),
    };
    located(at, inner)
}

/// The two inputs of one node, merged.
pub(super) fn merge(a: Derived, b: Derived) -> Result<Derived, EngineError> {
    use Derived as D;
    Ok(match (a, b) {
        (D::Explicit(x, _), D::Explicit(y, at)) if x != y => {
            return Err(mismatch("explicit", &x, &y, at));
        }
        (e @ D::Explicit(..), _) | (_, e @ D::Explicit(..)) => e,
        (c @ D::Conflict(..), _) | (_, c @ D::Conflict(..)) => c,
        (D::Implicit(x, _), D::Implicit(y, at)) if x != y => D::Conflict(x, y, at),
        (i @ D::Implicit(..), _) | (_, i @ D::Implicit(..)) => i,
        (D::Default, _) | (_, D::Default) => D::Default,
        (D::Indeterminate, _) | (_, D::Indeterminate) => D::Indeterminate,
        (D::None, D::None) => D::None,
    })
}

/// Two different implicit collations met where something sorts by them.
pub(crate) fn implicit_mismatch(first: &str, second: &str, at: SrcToken) -> EngineError {
    EngineError::Hinted {
        hint: String::from(
            "HINT:  You can choose the collation by applying the COLLATE clause to one or both \
             expressions.",
        ),
        inner: Box::new(mismatch("implicit", first, second, at)),
    }
}

impl Derived {
    /// Refused where it has to be sorted (`hashed` false) or grouped by.
    pub(super) fn check_key(&self, hashed: bool) -> Result<(), EngineError> {
        match self {
            Self::Conflict(x, y, at) => Err(implicit_mismatch(x, y, *at)),
            Self::Indeterminate if hashed => Err(super::indeterminate("string hashing")),
            Self::Indeterminate => Err(super::indeterminate("string comparison")),
            _ => Ok(()),
        }
    }

    /// What a query's output column brings where an outer query reads it
    /// at `at`: a reference is implicit, however its source was written.
    pub(super) fn read_at(&self, at: SrcToken) -> Self {
        match self {
            Self::Implicit(n, _) | Self::Explicit(n, _) => Self::Implicit(n.clone(), at),
            Self::Conflict(..) | Self::Indeterminate => Self::Indeterminate,
            Self::Default => Self::Default,
            Self::None => Self::None,
        }
    }

    pub(super) fn is_conflict(&self) -> bool {
        matches!(self, Self::Conflict(..))
    }
}

impl Walk<'_> {
    pub(super) fn each<'e>(
        &self,
        exprs: impl Iterator<Item = &'e Expr>,
        sc: &Scope<'_>,
    ) -> Result<(), EngineError> {
        for e in exprs {
            self.expr(e, sc)?;
        }
        Ok(())
    }

    fn merged<'e>(
        &self,
        exprs: impl Iterator<Item = &'e Expr>,
        sc: &Scope<'_>,
    ) -> Result<Derived, EngineError> {
        let mut held = Derived::None;
        for e in exprs {
            held = merge(held, self.expr(e, sc)?)?;
        }
        Ok(held)
    }

    /// A sort or grouping key; an aggregate's ORDER BY key that is one of
    /// its arguments is reported at the argument, as PG reports it.
    pub(super) fn key(&self, e: &Expr, args: &[Expr], sc: &Scope<'_>) -> Result<(), EngineError> {
        match args.iter().find(|a| *a == e) {
            Some(a) => self.expr(a, sc)?.check_key(false),
            None => self.expr(e, sc)?.check_key(false),
        }
    }

    /// Whether a call's result can carry a collation; one whose type is
    /// not known is taken to, as most functions over text return text.
    fn carries(&self, call: &Expr) -> bool {
        crate::describe::describe_expr_in(call, &[], Some(self.engine.active_catalog()))
            .is_none_or(|shape| crate::collate::is_collatable(&shape.ty))
    }

    pub(super) fn expr(&self, e: &Expr, sc: &Scope<'_>) -> Result<Derived, EngineError> {
        Ok(match e {
            Expr::Literal(_) | Expr::Placeholder(_) => Derived::Default,
            Expr::Column(c) => sc.column(c),
            Expr::Collate {
                expr,
                collation,
                token,
            } => {
                self.expr(expr, sc)?;
                // by identity: `my_ci` and `public.my_ci` are one collation
                Derived::Explicit(
                    self.engine.resolve_clause_collation(collation, *token)?,
                    *token,
                )
            }
            Expr::Binary { lhs, op, rhs } => {
                let held = self.merged([&**lhs, &**rhs].into_iter(), sc)?;
                if matches!(op, BinOp::Concat) {
                    held
                } else {
                    Derived::None
                }
            }
            Expr::Like { expr, pattern, .. } => {
                self.merged([&**expr, &**pattern].into_iter(), sc)?;
                Derived::None
            }
            Expr::AnyAll { expr, array, .. } => {
                self.merged([&**expr, &**array].into_iter(), sc)?;
                Derived::None
            }
            Expr::InList { expr, list, .. } => {
                self.merged(core::iter::once(&**expr).chain(list), sc)?;
                Derived::None
            }
            Expr::Array(items) => self.merged(items.iter(), sc)?,
            Expr::FunctionCall { args, .. } => {
                let held = self.merged(args.iter(), sc)?;
                if self.carries(e) { held } else { Derived::None }
            }
            Expr::WindowFunction {
                args,
                partition_by,
                order_by,
                ..
            } => {
                for k in partition_by.iter().chain(order_by.iter().map(|o| &o.0)) {
                    self.key(k, &[], sc)?;
                }
                let held = self.merged(args.iter(), sc)?;
                if self.carries(e) { held } else { Derived::None }
            }
            Expr::AggregateOrdered {
                call,
                order_by,
                distinct,
                filter,
            } => {
                let held = self.expr(call, sc)?;
                let args: &[Expr] = match &**call {
                    Expr::FunctionCall { args, .. } => args,
                    _ => &[],
                };
                if *distinct {
                    for a in args {
                        self.key(a, &[], sc)?;
                    }
                }
                for o in order_by {
                    match &o.collation {
                        None => self.key(&o.expr, args, sc)?,
                        Some(name) => {
                            self.engine.resolve_clause_collation(name, SrcToken::NONE)?;
                        }
                    }
                }
                self.each(filter.as_deref().into_iter(), sc)?;
                held
            }
            Expr::Case {
                operand,
                branches,
                else_branch,
            } => {
                self.each(operand.as_deref().into_iter(), sc)?;
                self.each(branches.iter().map(|(w, _)| w), sc)?;
                let results = branches
                    .iter()
                    .map(|(_, t)| t)
                    .chain(else_branch.as_deref());
                self.merged(results, sc)?
            }
            Expr::Cast { expr, target } => {
                let held = self.expr(expr, sc)?;
                let ty = crate::orderby::cast_target_type(target);
                if ty.is_none_or(|t| crate::collate::is_collatable(&t)) {
                    held
                } else {
                    Derived::None
                }
            }
            Expr::NamedArg { expr, .. } | Expr::Variadic(expr) => self.expr(expr, sc)?,
            Expr::ArraySubscript { target, index } => {
                self.expr(index, sc)?;
                self.expr(target, sc)?
            }
            Expr::ScalarSubquery(s) | Expr::Exists { subquery: s, .. } => {
                self.select(s, sc)?;
                Derived::None
            }
            Expr::InSubquery { expr, subquery, .. } => {
                self.expr(expr, sc)?;
                self.select(subquery, sc)?;
                Derived::None
            }
            Expr::RowInSubquery { row, subquery, .. }
            | Expr::RowCmpSubquery { row, subquery, .. } => {
                self.each(row.iter(), sc)?;
                self.select(subquery, sc)?;
                Derived::None
            }
            Expr::Unary { expr, .. }
            | Expr::IsNull { expr, .. }
            | Expr::BoolTest { expr, .. }
            | Expr::FieldAccess { base: expr, .. }
            | Expr::Extract { source: expr, .. } => {
                self.expr(expr, sc)?;
                Derived::None
            }
            Expr::UserOperator { left, right, .. } => {
                let operands = left
                    .as_deref()
                    .into_iter()
                    .chain(core::iter::once(&**right));
                self.merged(operands, sc)?;
                Derived::None
            }
            _ => Derived::None,
        })
    }
}
