use alloc::boxed::Box;

use spg_sql::ast::{BinOp, Expr, Literal};
use spg_storage::DataType;

use super::Scope;

impl Scope<'_> {
    pub(super) fn row_pair(&self, lhs: &mut Expr, op: BinOp, rhs: &mut Expr) {
        if op == BinOp::Eq {
            self.read_date_number(lhs, rhs);
            self.binary(lhs, op, rhs);
            return;
        }
        self.read_dates(lhs, rhs);
        if self.is_number(rhs) || self.is_year(rhs) {
            self.read_non_plain_string(lhs);
        }
        if self.is_number(lhs) || self.is_year(lhs) {
            self.read_non_plain_string(rhs);
        }
    }

    fn read_date_number(&self, lhs: &mut Expr, rhs: &mut Expr) {
        let ty = |e: &Expr| {
            crate::describe::describe_expr_in(e, self.cols, Some(self.cat)).map(|shape| shape.ty)
        };
        let date = match (ty(lhs), ty(rhs)) {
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
