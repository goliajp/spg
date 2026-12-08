//! `+ - * / %` over an operand PostgreSQL defines none of them for: an oid,
//! a string typed as text, varchar, char or name, a json or jsonb (but for
//! the keys `jsonb -` removes), a boolean, a uuid, a bytea or an array.
//! PostgreSQL refuses it from the declared types; SPG added the oid as an
//! integer and refused the others only once a row was read. pgvector gives a
//! vector `+ - *` with another of its own type alone.

use spg_sql::ast::{BinOp, Expr, Literal, UnOp};
use spg_storage::{Catalog, ColumnSchema, DataType, VecEncoding};

use crate::EngineError;
use crate::eval::EvalError;

fn symbol(op: BinOp) -> Option<&'static str> {
    Some(match op {
        BinOp::Add => "+",
        BinOp::Sub => "-",
        BinOp::Mul => "*",
        BinOp::Div => "/",
        BinOp::Mod => "%",
        _ => return None,
    })
}

fn without_arithmetic(t: DataType) -> bool {
    use DataType as D;
    matches!(
        t,
        D::Oid | D::Json | D::Jsonb | D::Bool | D::Uuid | D::Bytes
    ) || super::is_text(t)
        || crate::conversions::array_element_type(t).is_some()
}

/// What `jsonb -` takes: a key, an array element's index or keys.
fn jsonb_key(t: Option<DataType>) -> bool {
    use DataType as D;
    t.is_none_or(|t| {
        super::is_text(t) || matches!(t, D::SmallInt | D::Int | D::BigInt | D::TextArray)
    })
}

/// The type name PostgreSQL gives `e` in the message: `unknown` for a
/// quoted literal, `None` where the type is not known here: a parameter,
/// or a column of a user type, which a text type stands for.
fn shown(
    e: &Expr,
    cols: &[ColumnSchema],
    cat: &Catalog,
) -> Option<(&'static str, Option<DataType>)> {
    match e {
        Expr::Literal(Literal::String(_)) => return Some(("unknown", None)),
        Expr::Placeholder(_) | Expr::Literal(Literal::Null) => return None,
        Expr::Column(c) => {
            let col = crate::describe::columns::column(cols, c)?;
            if col.user_enum_type.is_some()
                || col.user_domain_type.is_some()
                || col.user_composite_type.is_some()
            {
                return None;
            }
        }
        _ => {}
    }
    // `-$1` is of its parameter's type, which describes as text here
    let mut bound = false;
    crate::describe::walk_expr(e, &mut |n| bound |= matches!(n, Expr::Placeholder(_)));
    if bound {
        return None;
    }
    let t = crate::describe::describe_expr_in(e, cols, Some(cat))?.ty;
    let name = match t {
        DataType::Vector {
            encoding: VecEncoding::F16,
            ..
        } => "halfvec",
        DataType::Vector { .. } => "vector",
        t => crate::eval::pg_typeof_name_for_datatype(t)?,
    };
    Some((name, Some(t)))
}

/// Whether a user defined an operator `sym`, a prefix one or one with two operands.
fn user_defined(cat: &Catalog, sym: &str, prefix: bool) -> bool {
    cat.operators_named(sym)
        .iter()
        .any(|((_, left, _), _)| left.is_empty() == prefix)
}

pub(super) fn check(
    lhs: &Expr,
    op: BinOp,
    rhs: &Expr,
    cols: &[ColumnSchema],
    cat: &Catalog,
) -> Result<(), EngineError> {
    // an operator a user defined under the name answers for its own types
    let Some(sym) = symbol(op).filter(|s| !user_defined(cat, s, false)) else {
        return Ok(());
    };
    let (Some((l, lt)), Some((r, rt))) = (shown(lhs, cols, cat), shown(rhs, cols, cat)) else {
        return Ok(());
    };
    // `jsonb - text` removes a key; `text % text` is pg_trgm's similarity
    let string = |t: Option<DataType>| t.is_none_or(super::is_text);
    if op == BinOp::Sub && lt == Some(DataType::Jsonb) && jsonb_key(rt)
        || op == BinOp::Mod && string(lt) && string(rt)
    {
        return Ok(());
    }
    let half = |t: Option<DataType>| match t {
        Some(DataType::Vector { encoding, .. }) => Some(encoding == VecEncoding::F16),
        _ => None,
    };
    // a vector's `+ - *` take a vector or a halfvec, or an untyped literal
    let defined = match (half(lt), half(rt)) {
        (None, None) => !(lt.is_some_and(without_arithmetic) || rt.is_some_and(without_arithmetic)),
        (l, r) => {
            matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul)
                && (l.is_some() && r.is_some() || lt.is_none() || rt.is_none())
        }
    };
    if defined {
        return Ok(());
    }
    Err(EngineError::Eval(EvalError::TypeMismatch {
        detail: alloc::format!(
            "operator does not exist: {l} {sym} {r}\nHINT:  No operator matches the given name \
             and argument types. You might need to add explicit type casts."
        ),
    }))
}

pub(super) fn check_unary(
    op: UnOp,
    e: &Expr,
    cols: &[ColumnSchema],
    cat: &Catalog,
) -> Result<(), EngineError> {
    if op == UnOp::Plus
        && let Expr::Literal(Literal::String(text)) = e
        && !user_defined(cat, "+", true)
        && !crate::replay_mode::older_release()
    {
        return super::operators::read_as(text, 701);
    }
    if op != UnOp::Neg || user_defined(cat, "-", true) {
        return Ok(());
    }
    // a bare NULL may be a typed parameter or variable substituted in
    // an untyped parameter is as unknown as a quoted literal (PG18 refuses both)
    let unknown = matches!(e, Expr::Literal(Literal::String(_)) | Expr::Placeholder(_));
    if unknown && !crate::replay_mode::active() {
        return Err(EngineError::Eval(EvalError::TypeMismatch {
            detail: alloc::string::String::from(
                "operator is not unique: - unknown\nHINT:  Could not choose a best candidate \
                 operator. You might need to add explicit type casts.",
            ),
        }));
    }
    match shown(e, cols, cat) {
        // money adds and subtracts but has no unary minus
        Some((name, Some(t))) if without_arithmetic(t) || t == DataType::Money => {
            Err(EngineError::Eval(EvalError::TypeMismatch {
                detail: alloc::format!(
                    "operator does not exist: - {name}\nHINT:  No operator matches the given \
                     name and argument type. You might need to add an explicit type cast."
                ),
            }))
        }
        _ => Ok(()),
    }
}
