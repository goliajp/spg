//! pgvector 0.8's arithmetic over two vectors of one dimension, element by
//! element (`'[1,2]'::vector + '[3,4]'::vector` is `[4,6]`; `-`, `*` too),
//! and `||`, which joins them; the same for `halfvec`, each element rounded
//! to half precision; and the comparisons, which order two vectors element
//! by element and then the shorter first. Measured on PG 18.

use alloc::borrow::Cow;
use alloc::vec::Vec;
use core::cmp::Ordering;

use spg_sql::ast::{BinOp, Expr};
use spg_storage::halfvec::HalfVector;
use spg_storage::{DataType, Value, VecEncoding};

use crate::eval::EvalError;

fn error(sqlstate: &'static str, message: alloc::string::String) -> EvalError {
    EvalError::Raised {
        sqlstate: Cow::Borrowed(sqlstate),
        message,
    }
}

/// `x` rounded to half precision; past 65504 it is infinite.
pub(crate) fn to_half(x: f32) -> f32 {
    use spg_storage::halfvec::{f16_from_f32_bits, f16_to_f32_bits};
    f32::from_bits(f16_to_f32_bits(f16_from_f32_bits(x.to_bits())))
}

/// `t`, a vector type taken without its declared dimension, which an
/// operator's operand does not carry.
pub(crate) fn any_dimension(t: DataType) -> DataType {
    match t {
        DataType::Vector { encoding, .. } => DataType::Vector { dim: 0, encoding },
        t => t,
    }
}

/// `l op r` where one side is an untyped literal read as the other side's
/// tsquery or vector. Out of line: the evaluator's frame bounds expression
/// depth.
#[inline(never)]
pub(crate) fn literal_beside_typed(
    op: BinOp,
    l: (&Expr, &Value<'static>),
    r: (&Expr, &Value<'static>),
) -> Option<Result<Value<'static>, EvalError>> {
    crate::eval::textsearch::literal_beside_tsquery(op, l, r).or_else(|| literal_beside(op, l, r))
}

/// `l op r` where one side is a quoted literal still untyped, read as the
/// other side's type of any dimension (`v * '[0.5,2]'`, `v <-> '[9,9]'`).
fn literal_beside(
    op: BinOp,
    (lhs, l): (&Expr, &Value<'static>),
    (rhs, r): (&Expr, &Value<'static>),
) -> Option<Result<Value<'static>, EvalError>> {
    let distance = match op {
        BinOp::L2Distance => "<->",
        BinOp::InnerProduct => "<#>",
        BinOp::CosineDistance => "<=>",
        _ if arithmetic(op) => "",
        _ => return None,
    };
    if !distance.is_empty() {
        return crate::eval::pgvector::operator_beside(distance, (lhs, l), (rhs, r));
    }
    let unknown = crate::eval::is_unknown_string_literal;
    let pair = match (l, r) {
        (Value::Text(s), r) if vector(r) && unknown(lhs) => read(s, r).map(|l| (l, r.clone())),
        (l, Value::Text(s)) if vector(l) && unknown(rhs) => read(s, l).map(|r| (l.clone(), r)),
        _ => return None,
    };
    Some(pair.and_then(|(l, r)| super::apply_binary(op, l, r)))
}

fn vector(v: &Value<'_>) -> bool {
    matches!(v, Value::Vector(_) | Value::HalfVector(_))
}

/// `s` read as `like`'s type of any dimension.
fn read(s: &str, like: &Value<'_>) -> Result<Value<'static>, EvalError> {
    let ty = any_dimension(like.data_type().expect("a vector's type"));
    crate::conversions::coerce_value(Value::text(s), ty, "", 0).map_err(|e| match e {
        crate::EngineError::Eval(e) => e,
        e => EvalError::TypeMismatch {
            detail: alloc::format!("{e}"),
        },
    })
}

/// The input error of an untyped literal `l` or `r` beside a vector it does
/// not read as, which PostgreSQL raises in place of comparing.
pub(crate) fn unknown_literal_error(
    (lhs, l): (&Expr, &Value<'_>),
    (rhs, r): (&Expr, &Value<'_>),
) -> Option<EvalError> {
    let unknown = crate::eval::is_unknown_string_literal;
    match (l, r) {
        (Value::Text(s), r) if vector(r) && unknown(lhs) => read(s, r).err(),
        (l, Value::Text(s)) if vector(l) && unknown(rhs) => read(s, l).err(),
        _ => None,
    }
}

fn arithmetic(op: BinOp) -> bool {
    matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Concat)
}

fn comparison(op: BinOp) -> bool {
    matches!(
        op,
        BinOp::Eq | BinOp::NotEq | BinOp::Lt | BinOp::LtEq | BinOp::Gt | BinOp::GtEq
    )
}

/// pgvector's order: element by element, then the shorter first. A vector
/// holds no NaN.
pub(crate) fn order(a: &[f32], b: &[f32]) -> Ordering {
    a.iter()
        .zip(b)
        .map(|(x, y)| x.partial_cmp(y).expect("no NaN in a vector"))
        .find(|o| o.is_ne())
        .unwrap_or_else(|| a.len().cmp(&b.len()))
}

pub(crate) fn cells(v: &Value<'_>) -> Vec<f32> {
    match v {
        Value::Vector(a) => a.to_vec(),
        Value::HalfVector(h) => h.to_f32_vec(),
        Value::Sq8Vector(q) => spg_storage::quantize::dequantize(q),
        _ => unreachable!("a vector"),
    }
}

/// [`order`] over two vector values.
pub(crate) fn value_order(a: &Value<'_>, b: &Value<'_>) -> Ordering {
    order(&cells(a), &cells(b))
}

/// A vector's sort key: its elements, compared as [`order`] compares them.
pub(crate) fn order_key(v: &Value<'_>) -> crate::orderby::OrderKey {
    use crate::orderby::OrderKey;
    let keys = cells(v).into_iter().map(|x| OrderKey::Num(f64::from(x)));
    OrderKey::Array(keys.collect())
}

/// `l op r` where both are vectors or both halfvecs, else `None`.
pub(crate) fn apply(
    op: BinOp,
    l: &Value<'_>,
    r: &Value<'_>,
) -> Option<Result<Value<'static>, EvalError>> {
    if !arithmetic(op) && !comparison(op) {
        return None;
    }
    let (a, b, half) = match (l, r) {
        (Value::Vector(a), Value::Vector(b)) => (a.to_vec(), b.to_vec(), false),
        (Value::HalfVector(a), Value::HalfVector(b)) => (a.to_f32_vec(), b.to_f32_vec(), true),
        // a vector beside a halfvec becomes one, as pgvector casts it implicitly
        (Value::Vector(_) | Value::HalfVector(_), Value::Vector(_) | Value::HalfVector(_)) => {
            let half = |v: &Value<'_>| {
                crate::eval::cast::vector::convert(v, 0, VecEncoding::F16).expect("a vector")
            };
            let pair = half(l).and_then(|l| half(r).map(|r| (l, r)));
            return Some(pair.and_then(|(l, r)| apply(op, &l, &r).expect("two halfvecs")));
        }
        _ => return None,
    };
    if comparison(op) {
        let o = order(&a, &b);
        return Some(Ok(Value::Bool(match op {
            BinOp::Eq => o.is_eq(),
            BinOp::NotEq => o.is_ne(),
            BinOp::Lt => o.is_lt(),
            BinOp::LtEq => o.is_le(),
            BinOp::Gt => o.is_gt(),
            _ => o.is_ge(),
        })));
    }
    let out = if op == BinOp::Concat {
        if a.len() + b.len() > 16000 {
            let message = alloc::format!(
                "{} cannot have more than 16000 dimensions",
                if half { "halfvec" } else { "vector" }
            );
            return Some(Err(error("54000", message)));
        }
        a.into_iter().chain(b).collect()
    } else {
        if a.len() != b.len() {
            let message = alloc::format!(
                "different {} dimensions {} and {}",
                if half { "halfvec" } else { "vector" },
                a.len(),
                b.len()
            );
            return Some(Err(error("22000", message)));
        }
        let f = match op {
            BinOp::Add => |x: f32, y: f32| x + y,
            BinOp::Sub => |x: f32, y: f32| x - y,
            _ => |x: f32, y: f32| x * y,
        };
        let mut out = Vec::with_capacity(a.len());
        for (x, y) in a.iter().zip(&b) {
            let v = if half { to_half(f(*x, *y)) } else { f(*x, *y) };
            let bound = if v.is_infinite() {
                "overflow"
            } else if op == BinOp::Mul && v == 0.0 && *x != 0.0 && *y != 0.0 {
                "underflow"
            } else {
                out.push(v);
                continue;
            };
            let message = alloc::format!("value out of range: {bound}");
            return Some(Err(error("22003", message)));
        }
        out
    };
    Some(Ok(if half {
        Value::HalfVector(HalfVector::from_f32_slice(&out))
    } else {
        Value::Vector(Cow::Owned(out))
    }))
}

/// Whether `lhs op rhs` is a vector distance between a column and a vector
/// literal, which [`distance_in_place`] measures without copying either.
pub(crate) fn column_distance(op: BinOp, lhs: &Expr, rhs: &Expr) -> bool {
    use spg_sql::ast::Literal;
    let column_and_vector = |a: &Expr, b: &Expr| {
        matches!(a, Expr::Column(_)) && matches!(b, Expr::Literal(Literal::Vector(_)))
    };
    matches!(
        op,
        BinOp::L2Distance | BinOp::InnerProduct | BinOp::CosineDistance
    ) && (column_and_vector(lhs, rhs) || column_and_vector(rhs, lhs))
}

/// `lhs op rhs` for the shape [`column_distance`] admits, reading the row's
/// vector and the literal where they lie. Neither side has an effect, so a
/// cell that is no f32 vector is measured as any other operands are.
#[inline(never)]
pub(crate) fn distance_in_place(
    op: BinOp,
    lhs: &Expr,
    rhs: &Expr,
    row: &spg_storage::Row<'static>,
    ctx: &crate::eval::EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    use spg_sql::ast::Literal;
    let (column, v, literal_left) = match (lhs, rhs) {
        (Expr::Literal(Literal::Vector(v)), column) => (column, v, true),
        (column, Expr::Literal(Literal::Vector(v))) => (column, v, false),
        _ => unreachable!("admitted by column_distance"),
    };
    let cell = crate::eval::resolve::eval_expr_cow(column, row, ctx)?;
    let literal = Value::Vector(Cow::Borrowed(v.as_slice()));
    let (l, r) = if literal_left {
        (&literal, cell.as_ref())
    } else {
        (cell.as_ref(), &literal)
    };
    let sym = match op {
        BinOp::L2Distance => "<->",
        BinOp::InnerProduct => "<#>",
        _ => "<=>",
    };
    if let Some(measured) = crate::eval::pgvector::operator(sym, l, r) {
        return measured;
    }
    let (literal, cell) = (Value::Vector(Cow::Owned(v.clone())), cell.into_owned());
    let (l, r) = if literal_left {
        (literal, cell)
    } else {
        (cell, literal)
    };
    super::apply_binary(op, l, r)
}
