//! A view binds the user operators it uses when it is made, as PostgreSQL
//! 18.6 does: the operator keeps its schema, follows `ALTER OPERATOR … SET
//! SCHEMA`, holds off `DROP OPERATOR`, and is written `OPERATOR(s.op)`
//! where the search path does not reach it by its bare symbol.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, Literal, SelectStatement, Statement};
use spg_sql::namespace::{bare_of, is_qualified, qualified_key, schema_of, written_key};
use spg_storage::{Catalog, ColumnSchema, OperatorKey};

use crate::eval::EvalContext;
use crate::{Engine, EngineError};

/// What an operand tells of the operator it reaches before a row is read:
/// its type, nothing to tell (an untyped string or NULL takes the
/// operator's type), or nothing known without a value.
enum Operand {
    Typed(String),
    Any,
    Unknown,
}

fn operand(e: &Expr, ctx: &EvalContext<'_>) -> Operand {
    let Some(cat) = ctx.catalog else {
        return Operand::Unknown;
    };
    if let Some(key) =
        crate::user_operators::declared_user_type(e, ctx).and_then(|n| cat.user_type_key(n))
    {
        return Operand::Typed(key);
    }
    if matches!(e, Expr::Literal(Literal::String(_) | Literal::Null)) {
        return Operand::Any;
    }
    match crate::describe::describe_expr_type(e, ctx.columns) {
        Some(ty) => Operand::Typed(crate::conversions::pg_type_name_for_error(ty)),
        None => Operand::Unknown,
    }
}

/// The operators `name` may reach with these operands, nearest first, and
/// whether an operand's type is not known before a row is read.
fn candidates<'c>(
    cat: &'c Catalog,
    name: &str,
    left: Option<&Expr>,
    right: &Expr,
    ctx: &EvalContext<'_>,
) -> (Vec<&'c OperatorKey>, bool) {
    let lt = left.map(|e| operand(e, ctx));
    let rt = operand(right, ctx);
    let fits = |want: &str, got: &Operand| match got {
        Operand::Typed(t) => t == want,
        Operand::Any | Operand::Unknown => true,
    };
    let found = (cat.operators_named(name).into_iter())
        // a shell names an operator not made yet
        .filter(|((_, l, r), d)| {
            !d.function.is_empty()
                && fits(r, &rt)
                && match &lt {
                    Some(lt) => !l.is_empty() && fits(l, lt),
                    None => l.is_empty(),
                }
        })
        .map(|(k, _)| k)
        .collect();
    let unknown = matches!(rt, Operand::Unknown) || matches!(lt, Some(Operand::Unknown));
    (found, unknown)
}

/// The operator `name` reaches with these operands, as a call reaches it
/// when it runs: the nearest whose types fit. Where an operand's type is
/// only known from a value, only when every operator it may reach is in
/// one schema, and then the schema is all that is told.
fn reached<'c>(
    cat: &'c Catalog,
    name: &str,
    left: Option<&Expr>,
    right: &Expr,
    ctx: &EvalContext<'_>,
) -> Option<&'c OperatorKey> {
    let (found, unknown) = candidates(cat, name, left, right, ctx);
    let first = *found.first()?;
    let one_schema = || {
        let s = schema_of(&first.0);
        found.iter().all(|k| schema_of(&k.0) == s)
    };
    (!unknown || one_schema()).then_some(first)
}

/// Bind each bare user operator of a view body being stored, and each
/// built-in spelling (`r -> 7`) a user operator answers over the columns
/// of the body's FROM tables.
pub(crate) fn bind_operators(s: &mut SelectStatement, cat: &Catalog) {
    each_scoped(s, cat, &[], &mut |n, ctx| {
        claimed_spelling(n, cat, ctx);
        bind_node(n, cat, ctx.columns);
    });
}

/// Each node of `s` and its subqueries, with the columns its SELECT reads
/// (its own FROM tables', then the enclosing ones').
fn each_scoped(
    s: &mut SelectStatement,
    cat: &Catalog,
    outer: &[ColumnSchema],
    f: &mut dyn FnMut(&mut Expr, &EvalContext<'_>),
) {
    let mut cols = crate::user_operators::extension_spelling::from_columns(cat, s);
    cols.extend_from_slice(outer);
    let ctx = EvalContext::new(&cols, None).with_catalog(cat);
    let f = core::cell::RefCell::new(f);
    let _ = crate::substitute::walk_select_exprs_mut(s, &mut |e| {
        let Ok(()) = e.for_each_node_mut::<core::convert::Infallible>(
            &mut |n| {
                (*f.borrow_mut())(n, &ctx);
                Ok(())
            },
            &mut |sub| {
                each_scoped(sub, cat, &cols, *f.borrow_mut());
                Ok(())
            },
        );
        Ok(())
    });
}

/// A built-in operator's spelling a user operator answers, as that operator.
fn claimed_spelling(n: &mut Expr, cat: &Catalog, ctx: &EvalContext<'_>) {
    use crate::user_operators::builtin_named as named;
    let (sym, mut left, mut right) = match n {
        Expr::Binary { lhs, op, rhs } if named::binary_claimed(*op, lhs, rhs, ctx) => {
            let Some(sym) = named::binary_symbol(*op) else {
                return;
            };
            (sym, Some(lhs.clone()), rhs.clone())
        }
        Expr::Unary { op, expr } if named::prefix_claimed(*op, expr, ctx) => {
            let Some(sym) = named::prefix_symbol(*op) else {
                return;
            };
            (alloc::string::String::from(sym), None, expr.clone())
        }
        _ => return,
    };
    let Some(key) = reached(cat, &sym, left.as_deref(), &right, ctx) else {
        return;
    };
    type_literals(left.as_deref_mut(), &mut right, key);
    *n = Expr::UserOperator {
        token: spg_sql::ast::SrcToken::NONE,
        name: written_key(&qualified_key(schema_of(&key.0), &sym)),
        left,
        right,
    };
}

/// Bind `n` when it is a bare user operator; `cols` are the columns it reads.
pub(super) fn bind_node(n: &mut Expr, cat: &Catalog, cols: &[ColumnSchema]) {
    let ctx = EvalContext::new(cols, None).with_catalog(cat);
    if let Expr::UserOperator {
        name, left, right, ..
    } = n
        && !is_qualified(name)
        && let Some(key) = reached(cat, name, left.as_deref(), right, &ctx)
    {
        *name = written_key(&qualified_key(schema_of(&key.0), name));
        type_literals(left.as_deref_mut(), right, key);
    }
}

/// An untyped string or NULL operand of a bound operator, cast to the type
/// the operator takes there, as PostgreSQL writes it back (`'z'::text`).
fn type_literals(left: Option<&mut Expr>, right: &mut Expr, (_, lt, rt): &OperatorKey) {
    let operands = left.map(|l| (l, lt)).into_iter().chain([(right, rt)]);
    for (e, ty) in operands {
        if !matches!(e, Expr::Literal(Literal::String(_) | Literal::Null)) {
            continue;
        }
        let target = if crate::conversions::regtype_name_to_oid(ty).is_some() {
            ty.clone()
        } else {
            written_key(ty)
        };
        let inner = core::mem::replace(e, Expr::Literal(Literal::Null));
        *e = Expr::Cast {
            expr: alloc::boxed::Box::new(inner),
            target: spg_sql::ast::CastTarget::Named(target),
        };
    }
}

/// Write each bound operator of a view body bare where `cat`'s search path
/// reaches it by its symbol.
pub(crate) fn write_operators_for_path(s: &mut SelectStatement, cat: &Catalog) {
    each_scoped(s, cat, &[], &mut |n, ctx| write_node(n, cat, ctx.columns));
}

/// Write `n` bare when it is a bound operator `cat`'s path reaches by its
/// symbol with the same operands; `cols` are the columns it reads.
pub(super) fn write_node(n: &mut Expr, cat: &Catalog, cols: &[ColumnSchema]) {
    let ctx = EvalContext::new(cols, None).with_catalog(cat);
    if let Expr::UserOperator {
        name, left, right, ..
    } = n
        && is_qualified(name)
        && let Some(bound) = reached(cat, name, left.as_deref(), right, &ctx)
        && reached(cat, bare_of(name), left.as_deref(), right, &ctx) == Some(bound)
    {
        *name = String::from(bare_of(name));
    }
}

impl Engine {
    /// The views and materialized views using operator `key`, with each
    /// body rewritten to name it `to` (its new name key) instead when given.
    /// A use whose operand types are only known from a value counts when
    /// `key` is among the operators it may reach.
    pub(crate) fn views_using_operator(
        &self,
        key: &OperatorKey,
        to: Option<&str>,
    ) -> Vec<(String, String, bool)> {
        let cat = self.active_catalog();
        let views = cat.views_all().iter().map(|(k, d)| (k, &d.body, false));
        let matviews = cat.materialized_views().iter().map(|(k, b)| (k, b, true));
        let mut out = Vec::new();
        for (view, body, materialized) in views.chain(matviews) {
            let Ok(Statement::Select(mut sel)) = spg_sql::parser::parse_stored_statement(body)
            else {
                continue;
            };
            // a body names the operator without its database: only this one's views
            if !cat.in_current_database(view) {
                continue;
            }
            let mut hit = false;
            each_scoped(&mut sel, cat, &[], &mut |n, ctx| {
                if let Expr::UserOperator {
                    name, left, right, ..
                } = n
                    && is_qualified(name)
                {
                    let (found, unknown) = candidates(cat, name, left.as_deref(), right, ctx);
                    let uses = if unknown {
                        found.contains(&key)
                    } else {
                        found.first() == Some(&key)
                    };
                    if uses {
                        hit = true;
                        if let Some(to) = to {
                            *name = written_key(to);
                        }
                    }
                }
            });
            if hit {
                let body = alloc::format!("{}", Statement::Select(sel));
                out.push((view.clone(), body, materialized));
            }
        }
        out.sort_by_key(|(v, ..)| crate::system_catalog::relation_oid(cat, v));
        out
    }

    /// Refuse to drop operator `key` while a view uses it, or under CASCADE
    /// drop those views.
    pub(crate) fn drop_operator_dependents(
        &mut self,
        key: &OperatorKey,
        cascade: bool,
    ) -> Result<(), EngineError> {
        let views = self.views_using_operator(key, None);
        let cat = self.active_catalog();
        if views.is_empty() {
            return Ok(());
        }
        let shown = crate::user_operators::signature(cat, key);
        let kind = |m: bool| if m { "materialized view" } else { "view" };
        let listed: Vec<(&'static str, String)> = views
            .iter()
            .map(|(v, _, m)| (kind(*m), super::shown_relation(cat, v)))
            .collect();
        if !cascade {
            let detail: Vec<String> = listed
                .iter()
                .map(|(k, v)| alloc::format!("{k} {v} depends on operator {shown}"))
                .collect();
            return Err(EngineError::Unsupported(alloc::format!(
                "cannot drop operator {shown} because other objects depend on it\nDETAIL:  {}\n\
                 HINT:  Use DROP ... CASCADE to drop the dependent objects too.",
                detail.join("\n")
            )));
        }
        self.notice_cascade(&listed);
        for (view, _, materialized) in views {
            if materialized {
                self.exec_drop_materialized_view(&[view], true)?;
            } else {
                self.exec_drop_view(&[view], true, true)?;
            }
        }
        Ok(())
    }
}
