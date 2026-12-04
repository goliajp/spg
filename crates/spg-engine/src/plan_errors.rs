//! The errors PostgreSQL 18.6 raises while it plans a SELECT, before any
//! row is read: it computes every constant part made of immutable
//! operations, so `SELECT 1/0 FROM t WHERE false`, a CASE arm no row
//! reaches and `sqrt(-1)` beside an advisory lock all fail, and the lock
//! is never taken. It skips what its own simplification drops first: the
//! arguments of AND after a constant false (of OR after a true), the THEN
//! of a WHEN that is constantly false or NULL, every arm after a WHEN that
//! is constantly true, and the arguments of COALESCE after a constant that
//! is not NULL. Nothing is rewritten; a part this walk does not know is
//! left to the row it is computed for.

use alloc::vec::Vec;

use spg_sql::ast::{BinOp, CteBody, Expr, SelectItem, SelectStatement};
use spg_storage::{Row, Value};

use crate::eval::{EvalContext, EvalError};

/// How deep an expression is walked; a part below is left to its row.
const DEPTH: u32 = 128;

impl crate::Engine {
    /// The first error computing a constant part of `s` raises.
    pub(crate) fn plan_errors(&self, s: &SelectStatement) -> Result<(), EvalError> {
        // MySQL computes such a part when a row needs it, or never; and an
        // outer row's value substituted in is no constant PostgreSQL folds
        if self.sess().speaks_mysql || crate::unread::outer_checked::active() {
            return Ok(());
        }
        Walk {
            engine: self,
            ctx: core::cell::OnceCell::new(),
        }
        .select(s, 0, true)
    }
}

struct Walk<'a> {
    engine: &'a crate::Engine,
    /// made when a constant is first computed, which most statements never do
    ctx: core::cell::OnceCell<EvalContext<'a>>,
}

impl Walk<'_> {
    /// `items` is false for an EXISTS, whose list is never computed. A
    /// subquery in FROM loses the outputs its reader does not use before it
    /// is planned, which was done before this walk. The FROM and WITH
    /// queries of a top-level SELECT are analysed when they run; those of a
    /// nested query, and a LATERAL query, run once per outer row with its
    /// values substituted, so they are walked here, before any value is.
    fn select(&self, s: &SelectStatement, depth: u32, items: bool) -> Result<(), EvalError> {
        let listed = s.items.iter().filter(|_| items).filter_map(|i| match i {
            SelectItem::Expr { expr, .. } => Some(expr),
            _ => None,
        });
        let clauses = (s.where_.iter().chain(&s.having))
            .chain(s.group_by.iter().flatten())
            .chain(s.order_by.iter().map(|o| &o.expr));
        for e in listed.chain(clauses) {
            self.expr(e, depth)?;
        }
        for (_, q) in &s.unions {
            self.select(q, depth + 1, items)?;
        }
        let from = (s.from.iter())
            .flat_map(|f| core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)));
        for t in from.filter(|t| depth > 0 || t.lateral) {
            if let Some(q) = &t.lateral_subquery {
                self.select(q, depth + 1, true)?;
            }
        }
        // read in place, a WITH query computes only what its reader reads; written
        // MATERIALIZED, all of it
        for c in (s.ctes.iter()).filter(|c| depth > 0 && c.materialized == Some(true)) {
            if let CteBody::Select(q) = &c.body {
                self.select(q, depth + 1, true)?;
            }
        }
        Ok(())
    }

    /// `e`'s value when it is a constant this pass computes.
    fn value(&self, e: &Expr) -> Result<Option<Value<'static>>, EvalError> {
        if !computable(e) {
            return Ok(None);
        }
        let ctx = self.ctx.get_or_init(|| self.engine.ev_ctx(&[], None));
        crate::eval::eval_expr(e, &Row::new(Vec::new()), ctx).map(Some)
    }

    /// Walk `e`, computing its constant parts; its value when it is one.
    /// A literal is answered by [`Self::known`], which needs its value.
    fn expr(&self, e: &Expr, depth: u32) -> Result<Option<Value<'static>>, EvalError> {
        if matches!(e, Expr::Column(_) | Expr::Literal(_) | Expr::Placeholder(_)) || depth > DEPTH {
            return Ok(None);
        }
        if let Some(v) = self.value(e)? {
            return Ok(Some(v));
        }
        let d = depth + 1;
        match e {
            Expr::Binary {
                op: op @ (BinOp::And | BinOp::Or),
                ..
            } => {
                self.chain(e, *op, d)?;
            }
            Expr::Binary { lhs, rhs, .. }
            | Expr::Like {
                expr: lhs,
                pattern: rhs,
                ..
            } => {
                self.expr(lhs, d)?;
                self.expr(rhs, d)?;
            }
            Expr::Unary { expr, .. } | Expr::Cast { expr, .. } | Expr::IsNull { expr, .. } => {
                self.expr(expr, d)?;
            }
            Expr::InList { expr, list, .. } => {
                self.expr(expr, d)?;
                for x in list {
                    self.expr(x, d)?;
                }
            }
            // a name nothing answers is refused first, as PostgreSQL resolves it before planning
            Expr::FunctionCall { name, .. } if !self.resolves(name) => {}
            Expr::FunctionCall { name, args, .. } => {
                let coalesce = name.eq_ignore_ascii_case("coalesce");
                for a in args {
                    if !coalesce {
                        self.expr(a, d)?;
                    } else if self.known(a, d)?.is_some_and(|v| !v.is_null()) {
                        break;
                    }
                }
            }
            Expr::Case {
                operand,
                branches,
                else_branch,
            } => {
                if let Some(o) = operand {
                    self.expr(o, d)?;
                }
                for (when, then) in branches {
                    // `CASE x WHEN v`, both constant, is `x = v`
                    let known = match operand {
                        None => self.known(when, d)?,
                        Some(o) => {
                            self.expr(when, d)?;
                            self.value(&Expr::Binary {
                                lhs: o.clone(),
                                op: BinOp::Eq,
                                rhs: alloc::boxed::Box::new(when.clone()),
                            })?
                        }
                    };
                    match known {
                        Some(Value::Bool(true)) => return self.expr(then, d).map(|_| None),
                        Some(Value::Bool(false) | Value::Null) => {}
                        _ => {
                            self.expr(then, d)?;
                        }
                    }
                }
                if let Some(x) = else_branch {
                    self.expr(x, d)?;
                }
            }
            Expr::ScalarSubquery(q) => self.select(q, d, true)?,
            Expr::Exists { subquery, .. } => self.select(subquery, d, false)?,
            Expr::InSubquery { expr, subquery, .. } => {
                self.expr(expr, d)?;
                self.select(subquery, d, true)?;
            }
            _ => {}
        }
        Ok(None)
    }

    /// Whether a call of `name` reaches a function: a built-in, one on the
    /// path, or one an installed extension supplies.
    fn resolves(&self, name: &str) -> bool {
        let bare = spg_sql::namespace::bare_of(name).to_ascii_lowercase();
        if crate::eval::arity::KNOWN_FUNCTION_NAMES
            .binary_search(&bare.as_str())
            .is_ok()
        {
            return true;
        }
        let cat = self.engine.active_catalog();
        let installed = crate::extension::supplying_extension(&bare)
            .is_some_and(|x| cat.extensions().keys().any(|k| k.eq_ignore_ascii_case(x)));
        installed
            || !cat.functions_on_path(name).is_empty()
            || !cat.aggregates_on_path(name).is_empty()
    }

    /// [`Self::expr`], with what a literal is too: NULL, a boolean, or some
    /// other value, read off the literal without computing it.
    fn known(&self, e: &Expr, depth: u32) -> Result<Option<Value<'static>>, EvalError> {
        use spg_sql::ast::Literal as L;
        match e {
            Expr::Literal(L::Null) => Ok(Some(Value::Null)),
            Expr::Literal(L::Bool(b)) => Ok(Some(Value::Bool(*b))),
            // not NULL and not a boolean, which is all a caller asks
            Expr::Literal(_) => Ok(Some(Value::Int(0))),
            _ => self.expr(e, depth),
        }
    }

    /// The operands of a chain of `op` in order, up to one that is
    /// constantly false for AND (true for OR); whether one was.
    fn chain(&self, e: &Expr, op: BinOp, depth: u32) -> Result<bool, EvalError> {
        match e {
            _ if depth > DEPTH => Ok(false),
            Expr::Binary { lhs, op: o, rhs } if *o == op => {
                Ok(self.chain(lhs, op, depth + 1)? || self.chain(rhs, op, depth + 1)?)
            }
            other => {
                let stop = matches!(op, BinOp::Or);
                Ok(self.known(other, depth)? == Some(Value::Bool(stop)))
            }
        }
    }
}

/// Whether `e` is a constant this pass computes: what constant folding
/// computes, and a comparison or connective of such, which reads a
/// collation folding has not got but this pass's context has.
fn computable(e: &Expr) -> bool {
    use BinOp as B;
    match e {
        Expr::Binary {
            lhs,
            op: B::Eq | B::NotEq | B::Lt | B::LtEq | B::Gt | B::GtEq | B::And | B::Or,
            rhs,
        } => computable(lhs) && computable(rhs),
        Expr::IsNull { expr, .. } => computable(expr),
        _ => crate::constfold::is_foldable(e),
    }
}
