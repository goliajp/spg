//! r1042 — evaluate the constant parts of a predicate once, at prepare
//! time, instead of once per row.
//!
//! A cast on a literal turned an index seek into a full scan (`WHERE id =
//! 7::int`, 23x slower at 400k rows): the seek resolver reads a literal,
//! and a `Cast` node is not one.
//!
//! PostgreSQL does this in `eval_const_expressions` before planning, and
//! prints the folded form in `EXPLAIN`, which is why its plans show
//! `Index Cond: (id = 7)` for both spellings.
//!
//! ## What is folded
//!
//! An allowlist on top of the shared shape test (`constant_expr`):
//! literals, casts to a type whose input reads no catalog or session,
//! unary operators, arithmetic and `||`. A function is folded only when
//! the shape test has cleared it as immutable (`random()` must not
//! collapse to one draw), and a cast to a catalog-named type is not
//! folded at all: against this pass's empty context `'u'::regclass` came
//! back as the text `u`.
//!
//! An expression that raises while being folded is left as it was, so
//! `WHERE x = 1/0` raises from where it always did. AND and OR then
//! absorb a constant false or true beside a predicate, as PostgreSQL's
//! planner does, so the other side is never evaluated.
//!
//! PostgreSQL plans after it has analysed the whole statement, so what the
//! planner drops has already been checked: `WHERE m = 'nope' AND false`
//! refuses the enum label. The checks here run when the statement runs, on
//! what this pass left, so a side is dropped only once the statement as
//! written has passed them (`analysed`).

use spg_sql::ast::{BinOp, CastTarget, Expr, Literal, SelectStatement, Statement, UnOp};
use spg_storage::Row;

use crate::eval::{self, EvalContext};

mod analysed;
mod connective;

pub(crate) use analysed::Decided;
use analysed::{conjuncts, is_false_or_null};

/// Fold the constant parts of every predicate in `stmt`.
///
/// WHERE and JOIN ON only: that is where a folded constant changes what
/// the executor DOES (an index seek instead of a scan) rather than only
/// what it costs, and a narrow pass is one whose effects can be stated.
/// A `mysql` session's constants are MySQL's: `3 / 2` is 1.5000.
pub(crate) fn fold_statement(stmt: &mut Statement, mysql: bool, drop: Decided) {
    match stmt {
        Statement::Select(s) => fold_select(s, mysql, drop),
        Statement::Update(u) => {
            if let Some(w) = u.where_.as_mut() {
                fold_where(w, mysql, drop);
            }
        }
        Statement::Delete(d) => {
            if let Some(w) = d.where_.as_mut() {
                fold_where(w, mysql, drop);
            }
        }
        // EXPLAIN wraps the statement it explains. Folding through it
        // is not cosmetic: the plan a reader is shown has to be the plan
        // that runs, and without this arm `EXPLAIN` printed `Seq Scan`
        // for a query that seeks.
        Statement::Explain(x) => fold_statement(&mut x.inner, mysql, drop),
        _ => {}
    }
}

fn fold_select(s: &mut SelectStatement, mysql: bool, drop: Decided) {
    if let Some(w) = s.where_.as_mut() {
        fold_where(w, mysql, drop);
    }
    // a select item a constant decides, under the name it had (an unnamed
    // AND or OR is `?column?`)
    for item in &mut s.items {
        if let spg_sql::ast::SelectItem::Expr { expr, alias } = item
            && matches!(
                expr,
                Expr::Binary {
                    op: BinOp::And | BinOp::Or,
                    ..
                }
            )
        {
            let mut folded = expr.clone();
            fold_expr(&mut folded, mysql, drop);
            if let Expr::Literal(Literal::Bool(_)) = folded {
                *expr = folded;
                alias.get_or_insert_with(|| alloc::string::String::from("?column?"));
            }
        }
    }
    if let Some(from) = s.from.as_mut() {
        for j in &mut from.joins {
            if let Some(on) = j.on.as_mut() {
                fold_expr(on, mysql, drop);
            }
        }
    }
}

/// A WHERE clause folded, and false whole when a conjunct is a constant
/// false or NULL: PostgreSQL then reads no row and evaluates nothing else,
/// so `WHERE a / b > 0 AND false` does not divide by zero.
fn fold_where(w: &mut Expr, mysql: bool, drop: Decided) {
    fold_expr(w, mysql, drop);
    let (mut never, mut others_droppable) = (false, true);
    for c in conjuncts(w) {
        if is_false_or_null(c) {
            never = true;
        } else {
            others_droppable &= connective::droppable(c, mysql, drop);
        }
    }
    if never && others_droppable {
        *w = Expr::Literal(Literal::Bool(false));
    }
}

/// Replace every constant subtree of `e` with the value it evaluates to.
///
/// Top-down: a node that folds whole is replaced and not descended into,
/// so `(1 + 2)::text` becomes one literal rather than a cast over one.
fn fold_expr(e: &mut Expr, mysql: bool, drop: Decided) {
    if is_foldable(e) && !matches!(e, Expr::Literal(_)) {
        if let Some(folded) = evaluate(e, mysql) {
            *e = folded;
        }
        return;
    }
    for child in children_mut(e) {
        fold_expr(child, mysql, drop);
    }
    if let Some(simpler) = connective::simplify(e, mysql, drop) {
        *e = simpler;
    }
}

/// Evaluate a constant expression, or `None` if it raises.
///
/// `None` leaves the node alone, so an expression that errors keeps
/// erroring from wherever it did before this pass existed.
pub(super) fn evaluate(e: &Expr, mysql: bool) -> Option<Expr> {
    let cols = [];
    let mut ctx = EvalContext::new(&cols, None);
    ctx.mysql_dialect = mysql;
    let row = Row::new(alloc::vec::Vec::new());
    let v = eval::eval_expr(e, &row, &ctx).ok()?;
    // a NULL literal carries no type: `NULL::int` stays the cast it is, so
    // `ARRAY[2] || NULL::int` still appends an element
    if v.is_null() {
        return None;
    }
    Some(typed_literal(v))
}

/// The folded value as a literal of its own type.
///
/// A string literal has no type, so folding `n = '1'::text` to `n = '1'`
/// compared an integer with an untyped string and matched, where
/// PostgreSQL refuses `integer = text`. Text, uuid and bytea therefore
/// keep their cast, and a numeric becomes a numeric literal.
fn typed_literal(v: spg_storage::Value<'static>) -> Expr {
    use spg_storage::{NumericKind, Value};
    let target = match &v {
        Value::Text(_) => CastTarget::Text,
        Value::Uuid(_) => CastTarget::Uuid,
        Value::Bytes(_) => CastTarget::Bytea,
        Value::Numeric {
            scaled,
            scale,
            kind: NumericKind::Finite,
        } => {
            return Expr::Literal(Literal::Numeric {
                unscaled: *scaled,
                scale: *scale,
            });
        }
        _ => return Expr::Literal(crate::clock::value_to_literal(v)),
    };
    Expr::Cast {
        expr: alloc::boxed::Box::new(Expr::Literal(crate::clock::value_to_literal(v))),
        target,
    }
}

/// The type a folded constant keeps as a cast on a string literal.
pub(crate) fn kept_type(e: &Expr) -> Option<&CastTarget> {
    match e {
        Expr::Cast { expr, target }
            if matches!(**expr, Expr::Literal(Literal::String(_)))
                && matches!(
                    target,
                    CastTarget::Text | CastTarget::Uuid | CastTarget::Bytea
                ) =>
        {
            Some(target)
        }
        _ => None,
    }
}

/// Whether this node is a constant this pass is willing to evaluate.
///
/// Deliberately a list of node kinds rather than "does it mention a
/// column": a node this walk does not know about would otherwise be
/// admitted by default, and the ones it does not know about include
/// every function call.
pub(crate) fn is_foldable(e: &Expr) -> bool {
    crate::eval::compiled::constant_expr(e) && is_context_free(e)
}

/// Whether every part of this expression means the same thing without a
/// catalog and without a session.
///
/// Separate from the SHAPE test above on purpose. Round 605 folds these
/// same expressions inside the row loop, where the real `EvalContext` is
/// in hand, so `'u'::regclass` folds there to the oid it means. This pass
/// runs at prepare time against an empty context, and folded that to the
/// text `u` — twenty-six catalog tests went red comparing an oid column
/// to a string. Same question, two different safe answers, because the
/// two folders can supply different amounts of context.
fn is_context_free(e: &Expr) -> bool {
    match e {
        Expr::Literal(_) => true,
        Expr::Cast { expr, target } => target_is_context_free(target) && is_context_free(expr),
        Expr::Unary { op, expr } => matches!(op, UnOp::Neg | UnOp::Plus) && is_context_free(expr),
        Expr::Binary { lhs, op, rhs } => {
            // arithmetic and `||`, which reads no collation; a text
            // comparison reads one, so the comparison family is absent
            matches!(
                op,
                BinOp::Add
                    | BinOp::Sub
                    | BinOp::Mul
                    | BinOp::Div
                    | BinOp::IntDiv
                    | BinOp::Mod
                    | BinOp::Concat
            ) && is_context_free(lhs)
                && is_context_free(rhs)
        }
        // r1043 — a call to a function the shape test already cleared as
        // immutable. Immutable means "depends only on its arguments",
        // which is the same statement as context-free; the arguments
        // still have to be.
        Expr::FunctionCall { args, .. } => args.iter().all(is_context_free),
        // Not "not constant" — the shape test already answered that.
        // False because this pass has not been shown what the node
        // depends on.
        _ => false,
    }
}

/// Whether a cast to this target means the same thing without a catalog
/// and without a session.
///
/// Listed one by one on purpose. `RegClass` / `RegType` resolve a NAME
/// against the catalog; `Named` is a user type, which may be an enum or
/// a domain with a constraint; both would be folded against nothing at
/// all here. Everything below parses its input by fixed rules that no
/// DDL can change.
fn target_is_context_free(t: &CastTarget) -> bool {
    matches!(
        t,
        CastTarget::Int
            | CastTarget::BigInt
            | CastTarget::Float
            | CastTarget::Text
            | CastTarget::Bool
            | CastTarget::Date
            | CastTarget::Timestamp
            | CastTarget::Uuid
            | CastTarget::Bytea
    )
}

/// The sub-expressions to recurse into for a node this pass will not
/// fold whole. Only the positions a predicate can hold — anything not
/// listed simply is not descended into, which costs a missed fold and
/// never costs correctness.
fn children_mut(e: &mut Expr) -> alloc::vec::Vec<&mut Expr> {
    match e {
        Expr::Binary { lhs, rhs, .. } => alloc::vec![&mut **lhs, &mut **rhs],
        Expr::Unary { expr, .. } | Expr::Cast { expr, .. } | Expr::IsNull { expr, .. } => {
            alloc::vec![&mut **expr]
        }
        Expr::Like { expr, pattern, .. } => alloc::vec![&mut **expr, &mut **pattern],
        Expr::InList { expr, list, .. } => {
            let mut out = alloc::vec![&mut **expr];
            out.extend(list.iter_mut());
            out
        }
        _ => alloc::vec::Vec::new(),
    }
}
