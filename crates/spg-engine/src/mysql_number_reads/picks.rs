//! One value picked from several of different types (COALESCE, IF, CASE,
//! GREATEST): a string beside anything else, or a date beside a number,
//! makes the answer a string in MySQL, whichever of them it is, and a YEAR
//! is a number.

use alloc::boxed::Box;
use alloc::vec::Vec;

use spg_sql::ast::{BinOp, CastTarget, Expr, Literal};
use spg_storage::DataType;

use super::Scope;
use super::kind::wrap;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Number,
    Year,
    Temporal,
    Text,
}

impl Scope<'_> {
    /// `None` for a type that is none of them (JSON) or not known.
    fn class(&self, e: &Expr) -> Option<Class> {
        if self.kind(e).is_some() || super::bytes::is_literal(e) {
            return Some(Class::Text);
        }
        match crate::describe::describe_expr_type(e, self.cols)? {
            DataType::Text | DataType::Varchar(_) | DataType::Char(_) | DataType::Bytes => {
                Some(Class::Text)
            }
            DataType::Date | DataType::Time | DataType::Timestamp | DataType::Timestamptz => {
                Some(Class::Temporal)
            }
            DataType::Year => Some(Class::Year),
            t if crate::eval::is_numeric_type(t) => Some(Class::Number),
            _ => None,
        }
    }

    pub(super) fn picked<'e>(&self, es: impl Iterator<Item = &'e mut Expr>) {
        let es: Vec<&mut Expr> = es
            .filter(|e| !matches!(e, Expr::Literal(Literal::Null)))
            .collect();
        let Some(classes) = es.iter().map(|e| self.class(e)).collect::<Option<Vec<_>>>() else {
            return;
        };
        let numbers = |c: &Class| matches!(c, Class::Number | Class::Year);
        let (to, kept) = if classes.iter().all(numbers) {
            (CastTarget::Int, Class::Number)
        } else if classes.windows(2).all(|w| w[0] == w[1]) {
            return;
        } else {
            (CastTarget::Text, Class::Text)
        };
        for (e, class) in es.into_iter().zip(classes) {
            if class != kept {
                wrap(e, to.clone());
            }
        }
    }

    /// `NULLIF(a, b)` of different types compares them as `a = b` does.
    pub(super) fn nullif(&self, e: &mut Expr) {
        let Expr::FunctionCall { name, args, .. } = e else {
            return;
        };
        let [a, b] = args.as_slice() else {
            return;
        };
        if !name.eq_ignore_ascii_case("nullif")
            || self.class(a) == self.class(b) && !self.is_year(a)
        {
            return;
        }
        // the answer is a number, not a YEAR
        let mut answer = a.clone();
        self.year(&mut answer);
        let equal = Expr::Binary {
            lhs: Box::new(a.clone()),
            op: BinOp::Eq,
            rhs: Box::new(b.clone()),
        };
        *e = Expr::Case {
            operand: None,
            branches: alloc::vec![(equal, Expr::Literal(Literal::Null))],
            else_branch: Some(Box::new(answer)),
        };
    }
}
