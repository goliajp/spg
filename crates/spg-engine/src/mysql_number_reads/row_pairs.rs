use alloc::boxed::Box;
use alloc::string::ToString;

use spg_sql::ast::{BinOp, Expr, Literal};
use spg_storage::{DataType, Value};

use super::Scope;

/// The value and wire type information needed by MySQL row comparisons.
#[derive(Clone, Copy, Debug)]
pub enum MysqlRowParam<'a> {
    Value(&'a Value<'static>),
    Decimal(&'a str),
    NullAfterNumber,
}

impl Scope<'_> {
    pub(super) fn row_pair(&self, lhs: &mut Expr, op: BinOp, rhs: &mut Expr) {
        if op == BinOp::Eq {
            self.bind_date_number(lhs, rhs);
            self.bind_date_number(rhs, lhs);
            self.read_date_number(lhs, rhs);
            self.binary(lhs, op, rhs);
            return;
        }
        self.read_dates(lhs, rhs);
        if matches!(self.row_param(rhs), Some(MysqlRowParam::NullAfterNumber))
            && matches!(lhs, Expr::Column(_))
            && matches!(self.operand_type(lhs), Some(DataType::Varchar(_)))
        {
            // the retained numeric comparison reads its left operand before seeing a null on the right
            super::as_double(lhs, super::Kind::Plain);
        }
        if self.is_number(rhs) || self.is_year(rhs) {
            self.read_non_plain_string(lhs);
        }
        if self.is_number(lhs) || self.is_year(lhs) {
            self.read_non_plain_string(rhs);
        }
    }

    fn bind_date_number(&self, date: &Expr, parameter: &mut Expr) {
        let Some(number) = self
            .row_param(parameter)
            .and_then(MysqlRowParam::whole_number)
        else {
            return;
        };
        if !(1..=99_991_231_235_959).contains(&number)
            || self.operand_type(date) != Some(DataType::Date)
        {
            return;
        }
        // date comparisons use the calendar value of an encoded numeric parameter
        let literal = match crate::eval::mysql_dates::whole(&number.to_string()) {
            Some((Value::Date(days), false)) => Literal::Date {
                days,
                text: crate::eval::format_date(days),
            },
            Some((Value::Timestamp(micros), false)) => Literal::Timestamp {
                micros,
                text: crate::eval::format_timestamp(micros),
            },
            _ => Literal::Integer(number),
        };
        *parameter = Expr::Literal(literal);
    }

    fn row_param(&self, e: &Expr) -> Option<MysqlRowParam<'_>> {
        let Expr::Placeholder(index) = e else {
            return None;
        };
        self.params
            .get(usize::from(index.saturating_sub(1)))
            .copied()
    }

    fn operand_type(&self, e: &Expr) -> Option<DataType> {
        crate::describe::describe_expr_in(e, self.cols, Some(self.cat)).map(|shape| shape.ty)
    }

    fn read_date_number(&self, lhs: &mut Expr, rhs: &mut Expr) {
        let date = match (self.operand_type(lhs), self.operand_type(rhs)) {
            (Some(DataType::Date), Some(t)) if crate::eval::is_numeric_type(t) => lhs,
            (Some(t), Some(DataType::Date)) if crate::eval::is_numeric_type(t) => rhs,
            _ => return,
        };
        let date_value = core::mem::replace(date, Expr::Literal(Literal::Null));
        *date = Expr::Binary {
            lhs: Box::new(date_value),
            op: BinOp::Add,
            rhs: Box::new(Expr::Literal(Literal::Integer(0))),
        };
    }

    fn read_non_plain_string(&self, expr: &mut Expr) {
        if let Some(kind) = self.kind(expr).filter(|k| *k != super::Kind::Plain) {
            super::as_double(expr, kind);
        }
    }
}

impl MysqlRowParam<'_> {
    fn whole_number(self) -> Option<i64> {
        match self {
            Self::Value(Value::SmallInt(n)) => Some(i64::from(*n)),
            Self::Value(Value::Int(n)) => Some(i64::from(*n)),
            Self::Value(Value::BigInt(n)) => Some(*n),
            Self::Value(Value::Float(n)) if n.is_finite() && *n >= 0.0 && *n < i64::MAX as f64 => {
                Some(*n as i64)
            }
            Self::Decimal(s) => {
                let (scaled, scale) = crate::numeric::parse_numeric_text(s)?;
                i64::try_from(crate::numeric::numeric_truncate_to_integer(scaled, scale)).ok()
            }
            _ => None,
        }
    }
}
