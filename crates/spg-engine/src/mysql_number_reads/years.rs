//! A YEAR beside other types: a number where MySQL takes one, and the
//! first day of it where it takes a date. A constant compared with a YEAR is
//! read as one (`y = 7`, `y = '07'` are 2007); a column is not.

use spg_sql::ast::{BinOp, CastTarget, Expr, Literal};
use spg_storage::{DataType, Value};

use super::Scope;
use super::kind::{Kind, as_double, wrap};

/// The cast target that reads a constant as a YEAR's number, where it is
/// one: a spelling no parsed cast has.
const AS_YEAR: &str = "Int2";

pub(super) const fn compares(op: BinOp) -> bool {
    matches!(
        op,
        BinOp::Eq
            | BinOp::NotEq
            | BinOp::Lt
            | BinOp::LtEq
            | BinOp::Gt
            | BinOp::GtEq
            | BinOp::IsDistinctFrom
            | BinOp::IsNotDistinctFrom
    )
}

impl Scope<'_> {
    pub(super) fn is_year(&self, e: &Expr) -> bool {
        // arithmetic is described as its left operand
        !matches!(e, Expr::Binary { .. } | Expr::Unary { .. })
            && crate::describe::describe_expr_type(e, self.cols) == Some(DataType::Year)
    }

    pub(super) fn year(&self, e: &mut Expr) {
        if self.is_year(e) {
            wrap(e, CastTarget::Int);
        }
    }

    /// The arguments of the functions that take a number, a date or a string.
    pub(super) fn year_arguments(&self, name: &str, args: &mut [Expr]) {
        let to = match name {
            "sum" | "avg" | "std" | "stddev" | "stddev_pop" | "stddev_samp" | "variance"
            | "var_pop" | "var_samp" | "bit_or" | "bit_and" | "bit_xor" | "hex" | "bin" | "oct"
            | "conv" | "format" | "char" | "interval" | "field" | "bit_count" | "makedate"
            | "maketime" => CastTarget::Int,
            "date_add" | "date_sub" | "adddate" | "subdate" | "unix_timestamp" => {
                CastTarget::Timestamp
            }
            "regexp_like" | "regexp_replace" | "regexp_instr" | "regexp_substr" | "reverse"
            | "instr" | "substr" | "substring" | "locate" | "position" | "ascii" | "ord"
            | "find_in_set" | "str_to_date" => CastTarget::Text,
            _ => return,
        };
        let regexp = name.starts_with("regexp");
        for (i, e) in args.iter_mut().enumerate() {
            // a regexp's position, occurrence and return option stay numbers
            if regexp && !regexp_takes_string(name, i) {
                continue;
            }
            if self.is_year(e) || (regexp && self.is_number(e) && !self.read_as_number(name, i, e))
            {
                wrap(e, to.clone());
            }
        }
    }

    /// An integer column of this statement's own FROM, as regexp_substr's
    /// or regexp_replace's string, which MySQL reads as a number's digits
    /// beside a binary string; an outer query's column is given as a value.
    fn read_as_number(&self, name: &str, i: usize, e: &Expr) -> bool {
        let Expr::Column(c) = e else {
            return false;
        };
        let string = match name {
            "regexp_substr" => i < 2,
            "regexp_replace" => i < 3,
            _ => false,
        };
        let own = &self.cols[..self.own];
        let col = crate::describe::columns::column(self.cols, c);
        string
            && !crate::replay_mode::older_release()
            && col.is_some_and(|col| {
                own.iter().any(|o| core::ptr::eq(o, col))
                    && crate::mysql_derived::regexp_shape::number_width(col).is_some()
            })
    }

    pub(super) fn years(&self, lhs: &mut Expr, op: BinOp, rhs: &mut Expr) {
        match op {
            op if compares(op) => match (self.is_year(lhs), self.is_year(rhs)) {
                (true, false) => self.compared(lhs, rhs),
                (false, true) => self.compared(rhs, lhs),
                _ => {}
            },
            op if crate::eval::is_mysql_numeric_binop(op) => {
                for e in [lhs, rhs] {
                    if self.is_year(e) {
                        wrap(e, CastTarget::Named("unsigned".into()));
                    }
                }
            }
            _ => {}
        }
    }

    fn compared(&self, year: &mut Expr, other: &mut Expr) {
        // an index of the column answers a literal's number
        if let Expr::Literal(l) = other
            && let Some(Value::Int(n)) = literal(l)
        {
            *other = Expr::Literal(Literal::Integer(i64::from(n)));
            return;
        }
        if matches!(other, Expr::Literal(Literal::Null | Literal::Integer(_))) {
            return;
        }
        wrap(year, CastTarget::Int);
        if crate::eval::compiled::constant_expr_with(other, is_constant_year_function) {
            wrap(other, CastTarget::Named(AS_YEAR.into()));
        } else if self.is_temporal(other) {
            as_double(other, Kind::Ordinal);
        } else {
            self.read_string(other);
        }
    }
}

fn is_constant_year_function(name: &str) -> bool {
    // these string functions may use session settings, but are constant for this comparison
    ["concat", "concat_ws", "lower", "upper"]
        .iter()
        .any(|f| name.eq_ignore_ascii_case(f))
        || crate::immutable_fn::is_immutable_builtin(name)
}

/// Whether argument `i` of a regexp function is a string: the subject, the
/// pattern, regexp_replace's replacement and the trailing match type.
fn regexp_takes_string(name: &str, i: usize) -> bool {
    let (replacement, match_type) = match name {
        "regexp_replace" => (true, 5),
        "regexp_instr" => (false, 5),
        "regexp_substr" => (false, 4),
        _ => (false, 2),
    };
    i < 2 || (replacement && i == 2) || i == match_type
}

fn literal(l: &Literal) -> Option<Value<'static>> {
    let v = crate::eval::literal_to_value(l);
    crate::mysql_store::constant_year(&v)
}

/// What the cast to a YEAR's number answers.
pub(crate) fn constant(v: &Value<'static>, target: &CastTarget) -> Option<Value<'static>> {
    let reads = matches!(target, CastTarget::Named(n) if n == AS_YEAR);
    reads.then(|| crate::mysql_store::constant_year(v).unwrap_or_else(|| v.clone()))
}

/// A YEAR cast to `target`, as the value to cast.
pub(crate) fn cast(v: &Value<'static>, target: &CastTarget) -> Option<Value<'static>> {
    let Value::Year(y) = v else {
        return None;
    };
    let day = || crate::eval::days_from_civil(i32::from(*y), 1, 1);
    Some(match target {
        CastTarget::Date => Value::Date(day()),
        CastTarget::Timestamp => Value::Timestamp(i64::from(day()) * 86_400_000_000),
        CastTarget::Named(n) if n.get(..4).is_some_and(|t| t.eq_ignore_ascii_case("time")) => {
            Value::Time(0)
        }
        t if crate::eval::cast::cast_reads_bytes_as_characters(t) => return None,
        _ => Value::Int(i32::from(*y)),
    })
}
