//! A hexadecimal literal compared with what a character column holds is the
//! characters its bytes are, under the column's collation: `c = x'61'`
//! finds `A`. Beside a constant both compare as bytes.

use alloc::string::String;

use spg_sql::ast::{Expr, Literal};

use super::bytes::is_literal;
use super::kind::Kind;
use super::{Scope, years};

impl Scope<'_> {
    pub(super) fn literals(&self, e: &mut Expr) {
        match e {
            Expr::Binary { lhs, op, rhs } if years::compares(*op) => {
                self.characters_of(rhs, lhs);
                self.characters_of(lhs, rhs);
            }
            Expr::Like { expr, pattern, .. } => {
                self.characters_of(pattern, expr);
                self.characters_of(expr, pattern);
            }
            Expr::InList { expr, list, .. } => {
                list.iter_mut().for_each(|e| self.characters_of(e, expr));
            }
            _ => {}
        }
    }

    fn characters_of(&self, e: &mut Expr, beside: &Expr) {
        if !is_literal(e)
            || crate::eval::compiled::constant_expr(beside)
            || !matches!(self.kind(beside), Some(Kind::Plain | Kind::Text))
        {
            return;
        }
        if let Expr::Cast { expr, .. } = &*e
            && let Expr::Literal(Literal::String(hex)) = &**expr
            && let Ok(bytes) = crate::conversions::decode_bytea_literal(hex)
            && let Ok(s) = String::from_utf8(bytes)
        {
            *e = Expr::Literal(Literal::String(s));
        }
    }
}
