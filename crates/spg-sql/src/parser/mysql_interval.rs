use alloc::string::String;

use super::Parser;
use crate::ast::{BinOp, CallSyntax, Expr, Literal};
use crate::lexer::Token;
use crate::mysql_interval::{CompoundUnit, ExplicitBaseCast};

pub(super) fn mysql_interval_unit(tok: &Token) -> Option<&'static str> {
    let Token::Ident(s) = tok else { return None };
    Some(match () {
        () if s.eq_ignore_ascii_case("microsecond") => "microsecond",
        () if s.eq_ignore_ascii_case("second") => "second",
        () if s.eq_ignore_ascii_case("minute") => "minute",
        () if s.eq_ignore_ascii_case("hour") => "hour",
        () if s.eq_ignore_ascii_case("day") => "day",
        () if s.eq_ignore_ascii_case("week") => "week",
        () if s.eq_ignore_ascii_case("month") => "month",
        () if s.eq_ignore_ascii_case("quarter") => "quarter",
        () if s.eq_ignore_ascii_case("year") => "year",
        () => CompoundUnit::find(s)?.name(),
    })
}

/// v7.39 (round 422) — lower `INTERVAL <expr> <unit>` onto the existing
/// `make_interval(years, months, weeks, days, hours, mins, secs)` builtin,
/// which constructs the value at run time. Only the slot the unit names
/// carries the quantity. QUARTER scales into months. MICROSECOND goes
/// through the exact interval constructor to preserve small quantities.
pub(super) fn make_interval_call(qty: Expr, unit: &str) -> Expr {
    if CompoundUnit::find(unit).is_some() {
        let quantity_parameter = matches!(qty, Expr::Placeholder(_));
        return Expr::FunctionCall {
            syntax: CallSyntax::MysqlCompoundInterval {
                base_cast: None,
                quantity_parameter,
            },
            name: String::from(crate::mysql_interval::CONSTRUCTOR),
            args: alloc::vec![qty, Expr::Literal(Literal::String(String::from(unit)))],
        };
    }
    let zero = || Expr::Literal(Literal::Integer(0));
    let scaled = |op: crate::ast::BinOp, by: Expr| Expr::Binary {
        lhs: alloc::boxed::Box::new(qty.clone()),
        op,
        rhs: alloc::boxed::Box::new(by),
    };
    // (years, months, weeks, days, hours, mins, secs)
    let mut args = alloc::vec![zero(), zero(), zero(), zero(), zero(), zero(), zero()];
    match unit {
        "year" => args[0] = qty,
        "quarter" => {
            args[1] = scaled(crate::ast::BinOp::Mul, Expr::Literal(Literal::Integer(3)));
        }
        "month" => args[1] = qty,
        "week" => args[2] = qty,
        "day" => args[3] = qty,
        "hour" => args[4] = qty,
        "minute" => args[5] = qty,
        "second" => args[6] = qty,
        _ => args[3] = qty,
    }
    Expr::FunctionCall {
        syntax: CallSyntax::Written,
        name: alloc::string::String::from("make_interval"),
        args,
    }
}

impl Parser {
    // advance() consumes token slots, so only look ahead at written casts.
    #[inline(never)]
    pub(super) fn peek_interval_base_cast(&self) -> Option<(ExplicitBaseCast, usize)> {
        let tokens = &self.tokens[self.pos..];
        let groups = tokens
            .iter()
            .take_while(|t| matches!(t, Token::LParen))
            .count();
        let [Token::Ident(cast), Token::LParen, body @ ..] = &tokens[groups..] else {
            return None;
        };
        if !cast.eq_ignore_ascii_case("cast") {
            return None;
        }
        let mut depth = 1;
        for (index, token) in body.iter().enumerate() {
            match token {
                Token::LParen => depth += 1,
                Token::RParen => depth -= 1,
                Token::As if depth == 1 => {
                    let [Token::Ident(ty), rest @ ..] = &body[index + 1..] else {
                        return None;
                    };
                    let cast = if ty.eq_ignore_ascii_case("date") {
                        ExplicitBaseCast::Date
                    } else if ty.eq_ignore_ascii_case("datetime") {
                        ExplicitBaseCast::Datetime
                    } else {
                        return None;
                    };
                    let closing = rest.get(..groups + 1)?;
                    return closing
                        .iter()
                        .all(|t| matches!(t, Token::RParen))
                        .then_some((cast, self.pos + groups + 2 + index + 2 + closing.len()));
                }
                _ => {}
            }
            if depth == 0 {
                break;
            }
        }
        None
    }

    pub(super) fn note_interval_base(
        lhs: &mut Expr,
        lhs_cast: Option<ExplicitBaseCast>,
        rhs: &mut Expr,
        rhs_cast: Option<ExplicitBaseCast>,
    ) {
        if let (Expr::Cast { .. }, Some(cast)) = (&*lhs, lhs_cast) {
            note_base_cast(rhs, cast);
        }
        if let (Expr::Cast { .. }, Some(cast)) = (&*rhs, rhs_cast) {
            note_base_cast(lhs, cast);
        }
    }
}

fn note_base_cast(interval: &mut Expr, cast: ExplicitBaseCast) {
    if let Expr::FunctionCall {
        syntax: CallSyntax::MysqlCompoundInterval { base_cast, .. },
        ..
    } = interval
    {
        *base_cast = Some(cast);
    }
}
