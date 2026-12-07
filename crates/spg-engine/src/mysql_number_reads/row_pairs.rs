use alloc::boxed::Box;
use alloc::string::ToString;

use spg_sql::ast::{BinOp, CallSyntax, CastTarget, Expr, Literal};
use spg_storage::{DataType, Value};

use crate::eval::mysql_numbers::MYSQL_NUMBER_SPACE;

use super::Scope;

const LAST_DATETIME_NUMBER: i64 = 99_991_231_235_959;

/// The value and wire type information needed by MySQL row comparisons.
#[derive(Clone, Copy, Debug)]
pub enum MysqlRowParam<'a> {
    Value(&'a Value<'static>),
    Decimal(&'a str),
    NullAfterNumber,
    TextAfterNumber(&'a str),
}

impl Scope<'_> {
    pub(super) fn rewrite_select_item(&self, expr: &mut Expr, bind_projected_rows: bool) {
        if bind_projected_rows {
            crate::expr_analysis::rewrite_nodes_mut(expr, &mut |expr| {
                self.bind_unsigned_integer_cast(expr);
                if let Expr::Binary { lhs, op, rhs } = expr
                    && let Some(pairs) = crate::row_compare::pairs_mut(*op, lhs, rhs)
                {
                    for (left, right) in pairs {
                        match op {
                            BinOp::Eq => {
                                self.bind_invalid_date_number(left, right, true);
                                self.bind_invalid_date_number(right, left, false);
                            }
                            BinOp::Lt | BinOp::LtEq | BinOp::Gt | BinOp::GtEq => {
                                self.bind_order_text(left, right);
                                self.bind_order_text(right, left);
                            }
                            _ => {}
                        }
                    }
                }
                false
            });
        }
        self.rewrite(expr);
    }

    fn bind_unsigned_integer_cast(&self, expr: &mut Expr) {
        let Expr::Cast {
            expr,
            target: CastTarget::Named(name),
        } = expr
        else {
            return;
        };
        if !name.eq_ignore_ascii_case("unsigned") {
            return;
        }
        let text: &str = match self.row_param(expr) {
            Some(MysqlRowParam::Value(Value::Text(text))) => text,
            Some(MysqlRowParam::TextAfterNumber(text)) => text,
            _ => return,
        };
        if let Ok(number) = text.trim_matches(MYSQL_NUMBER_SPACE).parse::<i64>() {
            **expr = Expr::Literal(Literal::Integer(number));
        } else if text.trim_start_matches([' ', '\t']).starts_with('-') {
            // a negative parameter retains the integer truncation diagnostic
            // but does not warn about the unsigned complement
            super::wrap(expr, CastTarget::Named("signed".into()));
        }
    }

    fn bind_order_text(&self, column: &mut Expr, parameter: &mut Expr) {
        let Expr::Placeholder(index) = *parameter else {
            return;
        };
        let Some(MysqlRowParam::TextAfterNumber(text)) = self.row_param(parameter) else {
            return;
        };
        if !matches!(column, Expr::Column(_))
            || !matches!(self.operand_type(column), Some(DataType::Varchar(_)))
        {
            return;
        }
        *parameter = crate::eval::mysql_row_order::bind_text_as_double(index, text);
        super::as_double(column, super::Kind::Plain);
    }

    fn bind_invalid_date_number(&self, date: &Expr, parameter: &mut Expr, date_first: bool) {
        let Expr::Placeholder(index) = parameter else {
            return;
        };
        let index = *index;
        let Some(message_value) = self
            .row_param(parameter)
            .and_then(MysqlRowParam::out_of_range_date_number)
        else {
            return;
        };
        if !matches!(date, Expr::Column(_)) || self.operand_type(date) != Some(DataType::Date) {
            return;
        }
        // A NULL DATE on the left stops the comparison before the binding is read.
        let first = if date_first {
            date.clone()
        } else {
            Expr::Literal(Literal::Bool(true))
        };
        *parameter = Expr::Cast {
            expr: Box::new(Expr::FunctionCall {
                name: crate::eval::mysql_temporal_cmp::INVALID_DATE_ROW_BIND.into(),
                syntax: CallSyntax::Sql,
                args: alloc::vec![
                    first,
                    Expr::Literal(Literal::Integer(i64::from(index))),
                    Expr::Literal(Literal::String(message_value)),
                ],
            }),
            target: CastTarget::Date,
        };
    }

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
        if !(1..=LAST_DATETIME_NUMBER).contains(&number)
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
    fn out_of_range_date_number(self) -> Option<alloc::string::String> {
        let Self::Value(value) = self else {
            return None;
        };
        match value {
            Value::Float(n)
                if n.is_finite() && (*n <= -1.0 || *n >= (LAST_DATETIME_NUMBER + 1) as f64) =>
            {
                Some(crate::eval::format_float_mysql(*n))
            }
            _ => self
                .whole_number()
                .filter(|n| !(0..=LAST_DATETIME_NUMBER).contains(n))
                .map(|n| n.to_string()),
        }
    }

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
