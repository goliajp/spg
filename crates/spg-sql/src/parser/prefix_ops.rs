//! The built-in prefix operators, written bare or as `OPERATOR(pg_catalog.op)`.

use alloc::boxed::Box;
use alloc::string::String;

use super::user_ops::OP_RUNG;
use super::{ParseError, Parser};
use crate::ast::{CallSyntax, CastTarget, Expr, UnOp};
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
fn prefix_operator(tok: &Token) -> Option<(u8, Prefix)> {
    Some(match tok {
        Token::Minus => (10, Prefix::Unary(UnOp::Neg)),
        Token::Plus => (10, Prefix::Unary(UnOp::Plus)),
        // bitwise NOT stays looser than `^`: `~2 ^ 2` is `~(2 ^ 2)`
        Token::Tilde => (9, Prefix::Unary(UnOp::BitNot)),
        Token::TsMatch => (9, Prefix::Call("center")),
        Token::At => (9, Prefix::Call("abs")),
        Token::Hash => (9, Prefix::Call("npoints")),
        Token::AtMinusAt => (9, Prefix::Call("length")),
        // below `+` and `*`, as PG binds every prefix operator outside the
        // arithmetic ones
        Token::SquareRoot => (7, Prefix::FloatCall("sqrt")),
        Token::CubeRoot => (7, Prefix::FloatCall("cbrt")),
        Token::JsonKeysAny => (9, Prefix::Call("isvertical")),
        Token::GeomHoriz => (9, Prefix::Call("ishorizontal")),
        Token::DoubleBang => (9, Prefix::Call("tsquery_not")),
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

impl Parser {
    /// A bare built-in prefix operator and its operand.
    ///
    /// `#[inline(never)]`, and one function for every such operator:
    /// `parse_unary` sits on the frame chain `MAX_NEST_DEPTH` is tuned
    /// against, and a debug build gives every arm's locals a slot in that
    /// frame, whichever arm runs.
    #[inline(never)]
    pub(super) fn parse_prefix_builtin(&mut self) -> Result<Expr, ParseError> {
        let Some((rung, shape)) = prefix_operator(self.peek()) else {
            return self.parse_atom();
        };
        self.advance();
        let e = self.parse_expr(rung)?;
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
            prefix_operator(&self.tokens[end - 2])
        } else {
            None
        };
        self.pos = end;
        let e = self.parse_expr(OP_RUNG + 1)?;
        Ok(match shape {
            Some((_, shape)) => shape.build(e),
            None => Expr::UserOperator {
                name,
                left: None,
                right: Box::new(e),
            },
        })
    }
}
