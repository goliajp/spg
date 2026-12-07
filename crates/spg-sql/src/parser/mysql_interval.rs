use alloc::string::String;

use super::Parser;
use crate::ast::{BinOp, CallSyntax, CastTarget, Expr, Literal};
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
    pub(super) fn note_interval_base(
        tokens: &[Token],
        op: BinOp,
        lhs: &mut Expr,
        rhs: &mut Expr,
        right_start: usize,
    ) {
        let (base, interval, written) = if CompoundUnit::in_expr(rhs).is_some() {
            (lhs, rhs, &tokens[..right_start - 1])
        } else if op == BinOp::Add {
            (rhs, lhs, &tokens[right_start..])
        } else {
            return;
        };
        if let Expr::FunctionCall {
            syntax: CallSyntax::MysqlCompoundInterval { base_cast, .. },
            ..
        } = interval
        {
            *base_cast = explicit_base_cast(base, written);
        }
    }
}

fn explicit_base_cast(base: &Expr, mut written: &[Token]) -> Option<ExplicitBaseCast> {
    let Expr::Cast { target, .. } = base else {
        return None;
    };
    while let [Token::LParen, middle @ .., Token::RParen] = written {
        written = middle;
    }
    let [
        Token::Ident(cast),
        Token::LParen,
        ..,
        Token::As,
        Token::Ident(ty),
        Token::RParen,
    ] = written
    else {
        return None;
    };
    if !cast.eq_ignore_ascii_case("cast") {
        return None;
    }
    match target {
        CastTarget::Date if ty.eq_ignore_ascii_case("date") => Some(ExplicitBaseCast::Date),
        CastTarget::Timestamp if ty.eq_ignore_ascii_case("datetime") => {
            Some(ExplicitBaseCast::Datetime)
        }
        _ => None,
    }
}
