//! The built-in prefix operators, written bare or as `OPERATOR(pg_catalog.op)`.

use alloc::boxed::Box;
use alloc::string::String;

use super::user_ops::OP_RUNG;
use super::{ParseError, Parser};
use crate::ast::{CallSyntax, CastTarget, Expr, Literal, UnOp};
use crate::lexer::Token;

/// What a prefix operator lowers onto.
#[derive(Clone, Copy)]
enum Prefix {
    Unary(UnOp),
    /// a function in disguise: `@ x` is `abs(x)`, `# p` is `npoints(p)`
    Call(&'static str),
    /// `|/ x` and `||/ x`, float8 only
    FloatCall(&'static str),
}

/// A built-in prefix operator: the rung its bare spelling parses its operand
/// at, and what it lowers onto. Bare `-` is not here: it folds its literal.
///
/// Outside `-` and `+`, PostgreSQL binds every prefix operator at the generic
/// operator rung, so the operand takes `+` and `*` with it: `~ 1 + 1` is
/// `~ 2`, `@ -3 + 1` is 2. MySQL's `~` binds tighter than anything.
fn prefix_operator(tok: &Token, mysql: bool) -> Option<(u8, Prefix)> {
    let rung = OP_RUNG + 1;
    Some(match tok {
        Token::Minus => (10, Prefix::Unary(UnOp::Neg)),
        Token::Plus => (10, Prefix::Unary(UnOp::Plus)),
        Token::Tilde if mysql => (9, Prefix::Unary(UnOp::BitNot)),
        Token::Tilde => (rung, Prefix::Unary(UnOp::BitNot)),
        Token::TsMatch => (rung, Prefix::Call("center")),
        Token::At => (rung, Prefix::Call("abs")),
        Token::Hash => (rung, Prefix::Call("npoints")),
        Token::AtMinusAt => (rung, Prefix::Call("length")),
        Token::SquareRoot => (rung, Prefix::FloatCall("sqrt")),
        Token::CubeRoot => (rung, Prefix::FloatCall("cbrt")),
        Token::JsonKeysAny => (rung, Prefix::Call("isvertical")),
        Token::GeomHoriz => (rung, Prefix::Call("ishorizontal")),
        Token::DoubleBang => (rung, Prefix::Call("tsquery_not")),
        _ => return None,
    })
}

impl Prefix {
    fn build(self, e: Expr) -> Expr {
        let call = |name: &str, arg| Expr::FunctionCall {
            syntax: CallSyntax::Written,
            name: String::from(name),
            args: alloc::vec![arg],
        };
        match self {
            Self::Unary(op) => Expr::Unary {
                op,
                expr: Box::new(e),
            },
            Self::Call(name) => call(name, e),
            Self::FloatCall(name) => call(
                name,
                Expr::Cast {
                    expr: Box::new(e),
                    target: CastTarget::Float,
                },
            ),
        }
    }
}

/// The label MySQL gives a number written inside parentheses or after unary
/// pluses: the number as written (`+1.50` is `1.50`, `( 2 )` is `2`); `src`
/// itself for any other item, a negative or hexadecimal one included.
pub(super) fn label_without_plus<'a>(expr: &Expr, src: &'a str) -> &'a str {
    let number = matches!(
        expr,
        Expr::Literal(
            Literal::Integer(_)
                | Literal::Numeric { .. }
                | Literal::Float(_)
                | Literal::NumericBig(_)
        )
    );
    let bare = src
        .trim_start_matches(|c: char| c == '+' || c == '(' || c.is_whitespace())
        .trim_end_matches(|c: char| c == ')' || c.is_whitespace());
    let plain = bare.starts_with(|c: char| c.is_ascii_digit() || c == '.');
    if number && plain { bare } else { src }
}

impl Parser {
    /// A bare built-in prefix operator and its operand.
    ///
    /// `#[inline(never)]`, and one function for every such operator:
    /// `parse_unary` sits on the frame chain `MAX_NEST_DEPTH` is tuned
    /// against, and a debug build gives every arm's locals a slot in that
    /// frame, whichever arm runs.
    #[inline(never)]
    pub(super) fn parse_prefix_builtin(&mut self) -> Result<Expr, ParseError> {
        let Some((rung, shape)) = prefix_operator(self.peek(), self.mysql_dialect) else {
            return self.parse_atom();
        };
        self.advance();
        let e = self.parse_expr(rung)?;
        // MySQL drops a unary plus as it parses: `+ti` is the column `ti`
        if self.mysql_dialect && matches!(shape, Prefix::Unary(UnOp::Plus)) {
            return Ok(e);
        }
        Ok(shape.build(e))
    }

    /// `OPERATOR([schema.]op) operand`. PostgreSQL binds the operand at the
    /// generic-operator rung whichever operator is named, so
    /// `OPERATOR(pg_catalog.-) 2 + 3` is -5 where `- 2 + 3` is 1. A name
    /// with no built-in prefix form is left to the operator lookup, which
    /// reports it missing with the operand's type.
    #[inline(never)]
    pub(super) fn parse_explicit_prefix(&mut self) -> Result<Expr, ParseError> {
        let Some((name, end, builtin)) = self.peek_operator_name() else {
            return self.parse_atom();
        };
        let shape = if builtin {
            prefix_operator(&self.tokens[end - 2], self.mysql_dialect)
        } else {
            None
        };
        let token = crate::ast::SrcToken::at(self.pos);
        self.pos = end;
        let e = self.parse_expr(OP_RUNG + 1)?;
        Ok(match shape {
            Some((_, shape)) => shape.build(e),
            None => Expr::UserOperator {
                name,
                left: None,
                right: Box::new(e),
                token,
            },
        })
    }
}
