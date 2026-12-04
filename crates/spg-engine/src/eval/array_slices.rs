//! `a[lo:hi]` of any array. A 1-D array is sliced through the element
//! menu; an array of more dimensions, or a chain of subscripts with a slice
//! in it (`a[1:2][1:1]`, `a[1][1:2]`), takes every subscript as a slice at
//! once, as PostgreSQL 18.6 does: a plain `[k]` there is `[1:k]`, a
//! dimension with no subscript is taken whole, each bound is clamped to the
//! array's, and more subscripts than dimensions, or an empty range, give an
//! empty array.

use alloc::format;
use alloc::vec::Vec;

use spg_sql::ast::Expr;
use spg_storage::{ArrayDim, Row, Value};

use super::{EvalContext, EvalError, eval_expr};

/// The slice `window(len)` picks, or `None` when `v` is no 1-D array.
pub(crate) fn slice(
    v: &Value<'_>,
    window: impl FnOnce(usize) -> (usize, usize),
) -> Option<Value<'static>> {
    let (s, e) = window(super::values::array_len(v)?);
    let elems: Vec<Value<'static>> = (s..e)
        .filter_map(|i| super::values::array_element_at(v, i))
        .collect();
    super::values::array_rebuild(v, &elems)
}

/// A catalog vector (`proargtypes`, `indkey`) is subscripted from 0, and its
/// slice is an ordinary array: the vector as its array, with the slice's
/// bounds moved to that array's 1-based subscripts.
pub(crate) fn from_vector(
    v: Value<'static>,
    lo: Option<i64>,
    hi: Option<i64>,
) -> (Value<'static>, Option<i64>, Option<i64>) {
    let array = match v {
        Value::OidVector(items) => {
            Value::BigIntArray(items.into_iter().map(|o| Some(i64::from(o))).collect())
        }
        Value::Int2Vector(items) => Value::SmallIntArray(items.into_iter().map(Some).collect()),
        // a shaped array's bounds count from its own lower bound
        Value::Shaped(a) if a.dims.len() == 1 => {
            let shift = 1 - i64::from(a.dims[0].0);
            let up = |b: Option<i64>| b.map(|b| b.saturating_add(shift));
            return (a.items, up(lo), up(hi));
        }
        other => return (other, lo, hi),
    };
    let up = |b: Option<i64>| b.map(|b| b.saturating_add(1));
    (array, up(lo), up(hi))
}

/// One subscript of a chain, outermost last once reversed.
enum Sub<'e> {
    At(&'e Expr),
    Range(Option<&'e Expr>, Option<&'e Expr>),
}

/// The expression a chain of subscripts reads, and the subscripts in the
/// order they are written.
fn chain(expr: &Expr) -> (&Expr, Vec<Sub<'_>>) {
    let mut subs = Vec::new();
    let mut base = expr;
    loop {
        match base {
            Expr::ArraySubscript { target, index } => {
                subs.push(Sub::At(index));
                base = target;
            }
            Expr::ArraySlice { target, lo, hi } => {
                subs.push(Sub::Range(lo.as_deref(), hi.as_deref()));
                base = target;
            }
            _ => break,
        }
    }
    subs.reverse();
    (base, subs)
}

/// Whether a chain of subscripts has a slice in it.
pub(super) fn has_slice(mut expr: &Expr) -> bool {
    loop {
        match expr {
            Expr::ArraySlice { .. } => return true,
            Expr::ArraySubscript { target, .. } => expr = target,
            _ => return false,
        }
    }
}

fn not_array(v: &Value<'_>) -> EvalError {
    EvalError::TypeMismatch {
        detail: format!(
            "slice target must be an array, got {}",
            crate::conversions::pg_type_name_for_error_opt(v.data_type())
        ),
    }
}

/// A bound's value; `Ok(None)` for NULL.
fn bound(e: &Expr, row: &Row<'static>, ctx: &EvalContext<'_>) -> Result<Option<i64>, EvalError> {
    match eval_expr(e, row, ctx)? {
        Value::Null => Ok(None),
        Value::Int(n) => Ok(Some(i64::from(n))),
        Value::BigInt(n) => Ok(Some(n)),
        Value::SmallInt(n) => Ok(Some(i64::from(n))),
        other => Err(EvalError::TypeMismatch {
            detail: format!(
                "array slice bound must be integer, got {}",
                crate::conversions::pg_type_name_for_error_opt(other.data_type())
            ),
        }),
    }
}

/// `expr`, a chain of subscripts with a slice in it.
#[inline(never)]
pub(super) fn eval(
    expr: &Expr,
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    let (base, subs) = chain(expr);
    let v = eval_expr(base, row, ctx)?;
    if matches!(v, Value::Null) {
        return Ok(Value::Null);
    }
    let deep = matches!(&v, Value::Shaped(a) if a.dims.len() > 1)
        || super::values::array_2d_dims(&v).is_some();
    if let ([Sub::Range(lo, hi)], false) = (subs.as_slice(), deep) {
        let opt = |e: Option<&Expr>| e.map_or(Ok(None), |e| bound(e, row, ctx));
        return one_dim(v, opt(*lo)?, opt(*hi)?);
    }
    let mut bounds = Vec::with_capacity(subs.len());
    for s in &subs {
        let (lo, hi) = match s {
            Sub::At(k) => (None, Some(*k)),
            Sub::Range(lo, hi) => (*lo, *hi),
        };
        // `None` where no bound is written, `Some(None)` for NULL
        let given = |e: Option<&Expr>| e.map(|e| bound(e, row, ctx)).transpose();
        let (lo, hi) = (given(lo)?, given(hi)?);
        // any NULL subscript makes the slice NULL
        if matches!(lo, Some(None)) || matches!(hi, Some(None)) {
            return Ok(Value::Null);
        }
        let lo = match s {
            Sub::At(_) => Some(1),
            Sub::Range(..) => lo.flatten(),
        };
        bounds.push((lo, hi.flatten()));
    }
    let (dims, items) = crate::array_order::shape(&v).ok_or_else(|| not_array(&v))?;
    sliced(&dims, &items, &bounds).ok_or_else(|| not_array(&v))
}

/// The elements `bounds` pick of an array of `dims` laid out in `items`;
/// a bound not given is the dimension's own.
fn sliced(
    dims: &[ArrayDim],
    items: &Value<'static>,
    bounds: &[(Option<i64>, Option<i64>)],
) -> Option<Value<'static>> {
    let empty = || super::values::array_rebuild(items, &[]);
    if dims.is_empty() || bounds.len() > dims.len() {
        return empty();
    }
    let mut ranges: Vec<(usize, usize)> = Vec::with_capacity(dims.len());
    for (d, &(lower, len)) in dims.iter().enumerate() {
        let (lb, ub) = (i64::from(lower), i64::from(lower) + i64::from(len) - 1);
        let (lo, hi) = bounds.get(d).copied().unwrap_or((None, None));
        let (lo, hi) = (lo.unwrap_or(lb).max(lb), hi.unwrap_or(ub).min(ub));
        if lo > hi {
            return empty();
        }
        ranges.push((
            usize::try_from(lo - lb).ok()?,
            usize::try_from(hi - lo + 1).ok()?,
        ));
    }
    let lens: Vec<usize> = dims.iter().map(|&(_, n)| n as usize).collect();
    let mut at = alloc::vec![0usize; ranges.len()];
    let mut elems = Vec::new();
    'all: loop {
        let mut off = 0usize;
        for (d, &(start, _)) in ranges.iter().enumerate() {
            off = off * lens[d] + start + at[d];
        }
        elems.push(super::values::array_element_at(items, off).unwrap_or(Value::Null));
        let mut d = ranges.len();
        loop {
            if d == 0 {
                break 'all;
            }
            d -= 1;
            at[d] += 1;
            if at[d] < ranges[d].1 {
                break;
            }
            at[d] = 0;
        }
    }
    let flat = super::values::array_rebuild(items, &elems)?;
    #[allow(clippy::cast_possible_truncation)] // a range is no longer than its dimension
    let out: Vec<ArrayDim> = ranges.iter().map(|&(_, n)| (1, n as u32)).collect();
    Some(Value::shaped(out, flat))
}

/// `v[lo:hi]` of a 1-D array or catalog vector.
fn one_dim(
    v: Value<'static>,
    lo: Option<i64>,
    hi: Option<i64>,
) -> Result<Value<'static>, EvalError> {
    let (v, lo, hi) = from_vector(v, lo, hi);
    let window = |len: usize| {
        let start = lo.map_or(0, |l| (l.max(1) - 1) as usize).min(len);
        let end = hi.map_or(len, |h| h.max(0) as usize).min(len);
        (start, end.max(start))
    };
    match v {
        Value::TextArray(items) => {
            let (s, e) = window(items.len());
            Ok(Value::TextArray(items[s..e].to_vec()))
        }
        Value::ElemArray(el, items) => {
            let (s, e) = window(items.len());
            Ok(Value::ElemArray(el, items[s..e].to_vec()))
        }
        Value::IntArray(items) => {
            let (s, e) = window(items.len());
            Ok(Value::IntArray(items[s..e].to_vec()))
        }
        Value::BigIntArray(items) => {
            let (s, e) = window(items.len());
            Ok(Value::BigIntArray(items[s..e].to_vec()))
        }
        other => slice(&other, window).ok_or_else(|| not_array(&other)),
    }
}
