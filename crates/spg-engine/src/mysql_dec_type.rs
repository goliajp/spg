//! MySQL's DECIMAL type of a computed column: its precision and scale, which
//! give its length (one more for a point, one for a sign) and its decimals,
//! and to which MySQL pads every value (`coalesce(i, d)` of a DECIMAL(5,2) is
//! `3.00`). MySQL derives them from the operands: `+` keeps the wider integer
//! part and the larger scale and adds a digit, `*` adds both, `/` adds four
//! decimals, COALESCE, IF and CASE fit every value, SUM adds 22 digits and AVG
//! four decimals. FLOOR of a DECIMAL that fits a BIGINT is one.

use spg_sql::ast::{BinOp, CastTarget, ColumnName, Expr, Literal, UnOp};
use spg_storage::{ColumnSchema, DataType, MysqlIntWidth};

use crate::mysql_int_type::Int;

/// A number's MySQL type: an integer, or a DECIMAL of `prec` digits, `scale` of them decimals.
#[derive(Clone, Copy)]
pub(crate) enum Num {
    Int(Int),
    Dec {
        prec: u32,
        scale: u32,
        unsigned: bool,
    },
}

impl Num {
    /// A column's, from its integer width or DECIMAL precision and scale.
    pub(crate) fn column(
        width: Option<MysqlIntWidth>,
        decimal: Option<(u16, u16)>,
        unsigned: bool,
    ) -> Option<Self> {
        if let Some(w) = width {
            return Some(Self::Int(Int::column(w, unsigned)));
        }
        let (prec, scale) = decimal?;
        Some(Self::Dec {
            prec: prec.into(),
            scale: scale.into(),
            unsigned,
        })
    }

    /// Its digits before the point and after.
    fn parts(self) -> (u32, u32) {
        match self {
            Self::Int(i) => (i.digits(), 0),
            Self::Dec { prec, scale, .. } => (prec - scale, scale),
        }
    }

    /// MySQL's widest DECIMAL is 65 digits, 30 of them decimals.
    fn dec(int: u32, scale: u32) -> Self {
        Self::Dec {
            prec: (int + scale).min(65),
            scale: scale.min(30),
            unsigned: false,
        }
    }

    const fn is_dec(self) -> bool {
        matches!(self, Self::Dec { .. })
    }
}

/// `e`'s MySQL number type, given each column's; `None` when it is no number MySQL types here.
pub(crate) fn of(e: &Expr, col: &dyn Fn(&ColumnName) -> Option<Num>) -> Option<Num> {
    let int_col = |c: &ColumnName| match col(c)? {
        Num::Int(i) => Some(i),
        Num::Dec { .. } => None,
    };
    if let Some(i) = crate::mysql_int_type::of(e, &int_col) {
        return Some(Num::Int(i));
    }
    let num = |e: &Expr| of(e, col);
    match e {
        Expr::Column(c) => col(c),
        Expr::Literal(Literal::Numeric { unscaled, scale }) => {
            let scale = u32::from(*scale);
            let digits = unscaled
                .unsigned_abs()
                .checked_ilog10()
                .map_or(1, |d| d + 1);
            // a digit before the point at least: 0.5 is DECIMAL(2,1)
            Some(Num::dec(digits.saturating_sub(scale).max(1), scale))
        }
        Expr::Unary {
            op: UnOp::Neg,
            expr,
        } => {
            let (i, s) = num(expr)?.parts();
            Some(Num::dec(i, s))
        }
        Expr::Binary { lhs, op, rhs } => {
            let (a, b) = (num(lhs)?, num(rhs)?);
            let ((ai, as_), (bi, bs)) = (a.parts(), b.parts());
            match op {
                BinOp::Div => Some(Num::dec(ai + bs, as_ + 4)),
                BinOp::IntDiv => Some(Num::Int(Int::big(ai, false))),
                BinOp::Add | BinOp::Sub => Some(Num::dec(ai.max(bi) + 1, as_.max(bs))),
                BinOp::Mul => Some(Num::dec(ai + bi, as_ + bs)),
                BinOp::Mod => rem(a, b),
                _ => None,
            }
        }
        Expr::Cast {
            target: CastTarget::Named(n),
            ..
        } if n.eq_ignore_ascii_case("decimal") => Some(Num::dec(10, 0)),
        Expr::Case {
            branches,
            else_branch,
            ..
        } => merged(
            (branches.iter().map(|(_, then)| then)).chain(else_branch.as_deref()),
            &num,
        ),
        Expr::FunctionCall { name, args, .. } => function(&name.to_ascii_lowercase(), args, &num),
        _ => None,
    }
}

/// The remainder of DECIMALs `a` and `b`: the larger scale, as many digits as the wider.
fn rem(a: Num, b: Num) -> Option<Num> {
    let ((ai, as_), (bi, bs)) = (a.parts(), b.parts());
    let s = as_.max(bs);
    Some(Num::dec((ai + as_).max(bi + bs) - s, s))
}

/// The DECIMAL every one of `values` fits, NULLs aside; `None` when none is a DECIMAL.
/// The type MySQL merges two number types to, as UNION and COALESCE do.
pub(crate) fn merge(a: Num, b: Num) -> Num {
    if let (Num::Int(a), Num::Int(b)) = (a, b) {
        return Num::Int(crate::mysql_int_type::merge(a, b));
    }
    let ((ai, a_s), (bi, b_s)) = (a.parts(), b.parts());
    Num::dec(ai.max(bi), a_s.max(b_s))
}

fn merged<'a>(
    values: impl IntoIterator<Item = &'a Expr>,
    num: &dyn Fn(&Expr) -> Option<Num>,
) -> Option<Num> {
    let (mut int, mut scale, mut any) = (0, 0, false);
    for v in values {
        if matches!(v, Expr::Literal(Literal::Null)) {
            continue;
        }
        let n = num(v)?;
        any |= n.is_dec();
        let (i, s) = n.parts();
        (int, scale) = (int.max(i), scale.max(s));
    }
    any.then(|| Num::dec(int, scale))
}

fn function(name: &str, args: &[Expr], num: &dyn Fn(&Expr) -> Option<Num>) -> Option<Num> {
    let first = || num(args.first()?);
    match name {
        "coalesce" | "ifnull" | "greatest" | "least" => merged(args, num),
        "if" => merged(args.get(1..)?, num),
        "nullif" | "abs" | "max" | "min" => first().filter(|n| n.is_dec()),
        "floor" | "ceil" | "ceiling" => {
            let (i, s) = first().filter(|n| n.is_dec())?.parts();
            // a fraction may carry one more digit up
            let int = i + u32::from(s > 0);
            Some(if int > 18 {
                Num::dec(int, 0)
            } else {
                Num::Int(Int::big(20, false))
            })
        }
        "round" | "truncate" => {
            let (i, s) = first().filter(|n| n.is_dec())?.parts();
            let d = match args.get(1) {
                None => 0,
                Some(Expr::Literal(Literal::Integer(d))) => *d,
                #[allow(clippy::cast_possible_truncation)]
                Some(Expr::Literal(Literal::String(t))) => {
                    crate::eval::mysql_leading_number(t) as i64
                }
                Some(Expr::Unary {
                    op: UnOp::Neg,
                    expr,
                }) => match &**expr {
                    Expr::Literal(Literal::Integer(d)) => -d,
                    _ => return None,
                },
                Some(_) => return None,
            };
            let kept = u32::try_from(d.clamp(0, i64::from(s))).ok()?;
            // rounding decimals away may carry a digit; truncating them never does
            let carry = u32::from(name == "round" && i64::from(s) > d);
            Some(Num::dec(i + carry, kept))
        }
        "sum" => {
            let (i, s) = first()?.parts();
            Some(Num::dec(i + 22, s))
        }
        "avg" => {
            let (i, s) = first()?.parts();
            Some(Num::dec(i, s + 4))
        }
        "mod" => rem(first()?, num(args.get(1)?)?),
        _ => None,
    }
}

/// Gives computed column `c`, the result of `e`, MySQL's DECIMAL type and
/// length, or the BIGINT a DECIMAL's FLOOR or DIV is.
pub(crate) fn apply(e: &Expr, c: &mut ColumnSchema, col: &dyn Fn(&ColumnName) -> Option<Num>) {
    if c.ty == DataType::Float && c.mysql_len.is_none() && computes_double(e) {
        c.mysql_len = Some(23);
    }
    let int_col = |c: &ColumnName| match col(c)? {
        Num::Int(i) => Some(i),
        Num::Dec { .. } => None,
    };
    // an integer expression's type the integer pass gave
    if crate::mysql_int_type::of(e, &int_col).is_some() {
        return;
    }
    match of(e, col) {
        Some(Num::Dec {
            prec,
            scale,
            unsigned,
        }) => {
            c.ty = DataType::Numeric {
                precision: u16::try_from(prec).unwrap_or(65),
                scale: i16::try_from(scale).unwrap_or(30),
            };
            c.is_unsigned = unsigned;
            // COALESCE and its kin convert every value to the type; IF and CASE pass it as it is
            if converting(e).is_some() {
                c.mysql_pad_scale = u16::try_from(scale).ok();
            }
        }
        Some(Num::Int(int)) => crate::mysql_int_type::set(c, int),
        // and over NULLs only are of MySQL's type NULL
        None if converting(e).is_some_and(|args| {
            args.iter()
                .all(|a| matches!(a, Expr::Literal(Literal::Null)))
        }) =>
        {
            c.result_kind = spg_storage::ResultKind::NullLiteral;
        }
        None => {}
    }
}

/// The arguments of a COALESCE, IFNULL, GREATEST or LEAST call.
fn converting(e: &Expr) -> Option<&[Expr]> {
    match e {
        Expr::FunctionCall { name, args, .. }
            if ["coalesce", "ifnull", "greatest", "least"]
                .iter()
                .any(|f| name.eq_ignore_ascii_case(f)) =>
        {
            Some(args)
        }
        _ => None,
    }
}

/// A DOUBLE MySQL computes, one longer than a DOUBLE column: MAX, MIN and a
/// subquery pass their column's on, and a literal is as long as written.
fn computes_double(e: &Expr) -> bool {
    match e {
        Expr::Literal(_) | Expr::Column(_) | Expr::ScalarSubquery(_) => false,
        Expr::FunctionCall { name, .. } => {
            !matches!(name.to_ascii_lowercase().as_str(), "max" | "min")
        }
        _ => true,
    }
}
