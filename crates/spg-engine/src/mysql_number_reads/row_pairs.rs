use spg_sql::ast::{BinOp, Expr};

use super::Scope;

impl Scope<'_> {
    pub(super) fn row_pair(&self, lhs: &mut Expr, op: BinOp, rhs: &mut Expr) {
        if op == BinOp::Eq {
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

    fn read_non_plain_string(&self, expr: &mut Expr) {
        if let Some(kind) = self.kind(expr).filter(|k| *k != super::Kind::Plain) {
            super::as_double(expr, kind);
        }
    }
}
