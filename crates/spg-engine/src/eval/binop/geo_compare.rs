//! The comparison operators PostgreSQL 18.6 gives the geometric types.
//! Each compares one measure under the geometric tolerance of 1e-6: a box
//! and a circle by area, a line segment by length (and by its end points
//! for `=` and `<>`), a path by its number of points; a point has `<>`
//! only, a line `=` only, a box and a path no `<>`.

use spg_sql::ast::BinOp;
use spg_storage::{Point2D, Value};

const EPS: f64 = 1.0e-6;

fn feq(a: f64, b: f64) -> bool {
    a == b || (a - b).abs() <= EPS
}

/// `a op b` with the tolerance on each side, as PostgreSQL's `FPlt` etc.
fn fcmp(op: BinOp, a: f64, b: f64) -> Option<bool> {
    Some(match op {
        BinOp::Eq => feq(a, b),
        BinOp::NotEq => !feq(a, b),
        BinOp::Lt => a + EPS < b,
        BinOp::LtEq => a <= b + EPS,
        BinOp::Gt => a > b + EPS,
        BinOp::GtEq => a + EPS >= b,
        _ => return None,
    })
}

/// Two coordinates that are both NaN are the same one.
fn same_point(p: &Point2D, q: &Point2D) -> bool {
    let eq = |a: f64, b: f64| (a.is_nan() && b.is_nan()) || feq(a, b);
    eq(p.x, q.x) && eq(p.y, q.y)
}

fn length(p: &Point2D, q: &Point2D) -> f64 {
    libm::hypot(p.x - q.x, p.y - q.y)
}

fn box_area(ur: &Point2D, ll: &Point2D) -> f64 {
    (ur.x - ll.x).abs() * (ur.y - ll.y).abs()
}

/// Lines whose coefficients are proportional are one line.
fn same_line(l: (f64, f64, f64), r: (f64, f64, f64)) -> bool {
    if [l.0, l.1, l.2, r.0, r.1, r.2].iter().any(|v| v.is_nan()) {
        return l == r;
    }
    let ratio = [(l.0, r.0), (l.1, r.1), (l.2, r.2)]
        .iter()
        .find(|(_, d)| !feq(*d, 0.0))
        .map_or(1.0, |(n, d)| n / d);
    feq(l.0, ratio * r.0) && feq(l.1, ratio * r.1) && feq(l.2, ratio * r.2)
}

/// `l op r` for two values of one geometric type that has `op`; `None`
/// where PostgreSQL has no such operator.
pub(super) fn compare(op: BinOp, l: &Value<'_>, r: &Value<'_>) -> Option<bool> {
    match (l, r) {
        (Value::Point(a), Value::Point(b)) if op == BinOp::NotEq => Some(!same_point(a, b)),
        (Value::Lseg(a1, a2), Value::Lseg(b1, b2)) => match op {
            BinOp::Eq => Some(same_point(a1, b1) && same_point(a2, b2)),
            BinOp::NotEq => Some(!same_point(a1, b1) || !same_point(a2, b2)),
            _ => fcmp(op, length(a1, a2), length(b1, b2)),
        },
        (Value::Path { points: a, .. }, Value::Path { points: b, .. }) if op != BinOp::NotEq => {
            fcmp(op, a.len() as f64, b.len() as f64)
        }
        (Value::Line { a, b, c }, Value::Line { a: d, b: e, c: f }) if op == BinOp::Eq => {
            Some(same_line((*a, *b, *c), (*d, *e, *f)))
        }
        (Value::PgBox(aur, all), Value::PgBox(bur, bll)) if op != BinOp::NotEq => {
            fcmp(op, box_area(aur, all), box_area(bur, bll))
        }
        (Value::Circle { radius: a, .. }, Value::Circle { radius: b, .. }) => {
            let area = |r: f64| core::f64::consts::PI * r * r;
            fcmp(op, area(*a), area(*b))
        }
        _ => None,
    }
}
