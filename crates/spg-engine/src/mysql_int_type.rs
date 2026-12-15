//! MySQL's integer type of a computed column: which of TINYINT … BIGINT it
//! is, whether UNSIGNED, and how many digits it may have, which with a sign
//! give its length. MySQL derives them from the operands: `i + 1` has a
//! digit more than `i`, `i * i` the digits of both, and COALESCE, IF and
//! CASE the narrowest type every value fits, an UNSIGNED one taking the
//! next wider type beside a signed one. A function's result is fixed:
//! `count` 20 digits, `length` 10, `month` 2.

use spg_sql::ast::{BinOp, CastTarget, ColumnName, Expr, ExtractField, Literal, UnOp};
use spg_storage::{ColumnSchema, DataType, MysqlIntWidth as W};

/// An integer's MySQL type; a width of `None` is past BIGINT, a DECIMAL.
#[derive(Clone, Copy)]
pub(crate) struct Int {
    width: Option<W>,
    digits: u32,
    unsigned: bool,
}

impl Int {
    /// A column of `width`, as many digits as its widest value.
    pub(crate) fn column(width: W, unsigned: bool) -> Self {
        let digits = match width {
            W::Tiny => 3,
            W::Small => 5,
            W::Medium => 8,
            W::Int => 10,
            W::Big if unsigned => 20,
            W::Big => 19,
        };
        Self {
            width: Some(width),
            digits,
            unsigned,
        }
    }

    pub(crate) const fn big(digits: u32, unsigned: bool) -> Self {
        Self {
            width: Some(W::Big),
            digits,
            unsigned,
        }
    }

    /// A YEAR beside a number: four digits, and of the narrowest type.
    pub(crate) const fn year() -> Self {
        Self {
            width: Some(W::Tiny),
            digits: 4,
            unsigned: true,
        }
    }

    /// The same type `len` long.
    pub(crate) fn with_len(self, len: u32) -> Self {
        Self {
            digits: len.saturating_sub(u32::from(!self.unsigned)),
            ..self
        }
    }

    pub(crate) const fn width(self) -> Option<W> {
        self.width
    }

    pub(crate) fn len(self) -> u32 {
        self.digits + u32::from(!self.unsigned)
    }

    pub(crate) const fn digits(self) -> u32 {
        self.digits
    }

    pub(crate) const fn is_unsigned(self) -> bool {
        self.unsigned
    }

    /// The type MySQL holds a value of this one in when it passes it through
    /// a temporary table (a window function's): one width up, TINYINT to INT
    /// and INT to BIGINT, as long as before.
    pub(crate) fn promoted(self) -> Self {
        let width = match self.width {
            Some(W::Tiny | W::Small | W::Medium) => Some(W::Int),
            Some(W::Int) => Some(W::Big),
            w => w,
        };
        Self { width, ..self }
    }
}

fn rank(w: Option<W>) -> u8 {
    match w {
        Some(W::Tiny) => 0,
        Some(W::Small) => 1,
        Some(W::Medium) => 2,
        Some(W::Int) => 3,
        Some(W::Big) => 4,
        None => 5,
    }
}

/// The type both of two values fit, as COALESCE gives it.
pub(crate) fn merge(a: Int, b: Int) -> Int {
    // an UNSIGNED type beside a signed one needs the next wider type
    let up = |x: Int, other: Int| rank(x.width) + u8::from(x.unsigned && !other.unsigned);
    let width = match up(a, b).max(up(b, a)) {
        0 => Some(W::Tiny),
        1 => Some(W::Small),
        2 => Some(W::Medium),
        3 => Some(W::Int),
        4 => Some(W::Big),
        _ => None,
    };
    Int {
        width,
        digits: a.digits.max(b.digits),
        unsigned: a.unsigned && b.unsigned,
    }
}

/// The merged type of `values`, NULLs aside; `None` if any is no integer.
fn merged<'a>(
    values: impl IntoIterator<Item = &'a Expr>,
    col: &dyn Fn(&ColumnName) -> Option<Int>,
) -> Option<Int> {
    let mut out: Option<Int> = None;
    for v in values {
        if matches!(v, Expr::Literal(Literal::Null)) {
            continue;
        }
        let v = of(v, col)?;
        out = Some(out.map_or(v, |o| merge(o, v)));
    }
    out
}

/// A comparison or another truth value: the number 1 or 0.
pub(crate) const fn is_truth(e: &Expr) -> bool {
    match e {
        Expr::Binary { op, .. } => matches!(
            op,
            BinOp::Eq
                | BinOp::NotEq
                | BinOp::Lt
                | BinOp::LtEq
                | BinOp::Gt
                | BinOp::GtEq
                | BinOp::IsDistinctFrom
                | BinOp::IsNotDistinctFrom
                | BinOp::And
                | BinOp::Or
                | BinOp::LogicalXor
        ),
        Expr::Literal(Literal::Bool(_))
        | Expr::Unary { op: UnOp::Not, .. }
        | Expr::IsNull { .. }
        | Expr::BoolTest { .. }
        | Expr::Like { .. }
        | Expr::InList { .. }
        | Expr::Exists { .. }
        | Expr::InSubquery { .. }
        | Expr::RowInSubquery { .. }
        | Expr::RowCmpSubquery { .. } => true,
        _ => false,
    }
}

/// `e`'s MySQL integer type, given each column's; `None` when it is no integer.
pub(crate) fn of(e: &Expr, col: &dyn Fn(&ColumnName) -> Option<Int>) -> Option<Int> {
    let int = |e: &Expr| of(e, col);
    if is_truth(e) {
        return Some(Int::big(1, false));
    }
    match e {
        Expr::Column(c) => col(c),
        Expr::Literal(Literal::Integer(n)) => Some(Int::big(digits(n.unsigned_abs()), false)),
        Expr::Unary { op, expr } => match op {
            UnOp::Neg => Some(Int::big(int(expr)?.digits, false)),
            UnOp::Plus => int(expr),
            UnOp::BitNot => Some(Int::big(21, true)),
            UnOp::Not => None,
        },
        Expr::Binary { lhs, op, rhs } => {
            let (a, b) = (int(lhs)?, int(rhs)?);
            let unsigned = a.unsigned || b.unsigned;
            match op {
                BinOp::Add | BinOp::Sub => Some(Int::big(a.digits.max(b.digits) + 1, unsigned)),
                BinOp::Mul => Some(Int::big(a.digits + b.digits, unsigned)),
                BinOp::IntDiv => Some(Int::big(a.digits, unsigned)),
                BinOp::Mod => Some(Int::big(a.digits.max(b.digits), a.unsigned)),
                BinOp::BitAnd
                | BinOp::BitOr
                | BinOp::BitXor
                | BinOp::InetContainedBy
                | BinOp::InetContains => Some(Int::big(21, true)),
                _ => None,
            }
        }
        // a truth value read as a number
        Expr::Cast {
            target: CastTarget::Int,
            ..
        } => Some(Int::big(1, true)),
        Expr::Cast {
            target: CastTarget::Named(n),
            ..
        } if n == "signed" || n == "unsigned" => Some(if n == "signed" {
            Int::big(20, false)
        } else {
            Int::big(21, true)
        }),
        Expr::Case {
            branches,
            else_branch,
            ..
        } => merged(
            branches
                .iter()
                .map(|(_, then)| then)
                .chain(else_branch.as_deref()),
            col,
        ),
        Expr::Extract {
            field: ExtractField::Year,
            ..
        } => Some(Int::big(4, false)),
        Expr::FunctionCall { name, args, .. } => function(&name.to_ascii_lowercase(), args, col),
        _ => None,
    }
}

fn function(name: &str, args: &[Expr], col: &dyn Fn(&ColumnName) -> Option<Int>) -> Option<Int> {
    let first = || of(args.first()?, col);
    let fixed = |digits| Some(Int::big(digits, false));
    match name {
        "coalesce" | "ifnull" | "greatest" | "least" => merged(args, col),
        "if" => merged(args.get(1..)?, col),
        "nullif" | "max" | "min" => first(),
        "abs" => first().map(|a| Int::big(a.digits, a.unsigned)),
        "mod" => {
            let (a, b) = (first()?, of(args.get(1)?, col)?);
            Some(Int::big(a.digits.max(b.digits), a.unsigned))
        }
        // of an integer argument; `sign` of any number
        "floor" | "ceil" | "ceiling" | "round" | "truncate" => first().and(fixed(20)),
        "sign" | "count" | "count_star" | "bit_count" | "ord" => fixed(20),
        "unix_timestamp" if !args.is_empty() => fixed(20),
        "length" | "char_length" | "character_length" | "octet_length" | "locate" | "instr"
        | "position" | "field" => fixed(10),
        "crc32" => Some(Int::big(10, true)),
        "year" => Some(Int::big(4, true)),
        "datediff" => fixed(8),
        "to_days" => fixed(7),
        "to_seconds" => fixed(12),
        "ascii" => fixed(3),
        "month" | "day" | "dayofmonth" | "week" => fixed(2),
        "dayofweek" | "quarter" => fixed(1),
        _ => None,
    }
}

fn digits(n: u64) -> u32 {
    n.checked_ilog10().map_or(1, |d| d + 1)
}

/// Gives computed column `c`, the result of `e`, MySQL's integer type and
/// length, and `year()` MySQL's YEAR.
pub(crate) fn apply(e: &Expr, c: &mut ColumnSchema, col: &dyn Fn(&ColumnName) -> Option<Int>) {
    if matches!(e, Expr::FunctionCall { name, args, .. }
        if name.eq_ignore_ascii_case("year") && args.len() == 1)
    {
        c.ty = DataType::Year;
        return;
    }
    if !is_truth(e)
        && let Some(int) = of(e, col)
    {
        set(c, int);
    }
}

/// Gives column `c` MySQL integer type `int`.
pub(crate) fn set(c: &mut ColumnSchema, int: Int) {
    c.mysql_int_width = int.width;
    c.is_unsigned = int.unsigned;
    c.mysql_len = Some(int.len());
    if int.width.is_some() && !matches!(c.ty, DataType::SmallInt | DataType::Int) {
        c.ty = DataType::BigInt;
    }
}
