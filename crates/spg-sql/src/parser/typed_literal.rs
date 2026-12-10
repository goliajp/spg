//! `TYPE 'literal'`: `DATE '2003-01-02'`, `TIME '10:30'`, `TIMESTAMP '…'` is
//! the string cast to the type, so the runtime text paths read it.

use alloc::format;
use alloc::string::String;

use super::{Parser, typed_literal_cast_target};
use crate::ast::{CastTarget, Expr, Literal};
use crate::lexer::Token;

impl Parser {
    /// The string after a type name the guard has seen. In MySQL a TIME or
    /// DATETIME literal is of the precision its fraction is written with
    /// (`TIME '05:06:07.50'` is a TIME(2)), so it keeps its digits until a
    /// column of fewer digits stores it, as MySQL 9.7 does.
    pub(super) fn typed_literal(&mut self, ident: &str) -> Expr {
        let lower = ident.to_ascii_lowercase();
        let target = typed_literal_cast_target(&lower).expect("guard checked");
        let Token::String(lit) = self.advance() else {
            unreachable!("guard checked a string token");
        };
        let target = match (self.mysql_dialect, lower.as_str()) {
            (true, "time") => written_fsp(&lit).map_or(target, |f| named(format!("time({f})"))),
            (true, "timestamp" | "datetime") => lit
                .split_once([' ', 'T'])
                .and_then(|(_, time)| written_fsp(time))
                .map_or(target, |f| named(format!("timestamp({f})"))),
            // a user type of the built-in's name the search path finds first
            _ => match self.shadowing_schema_of(&lower, false) {
                Some(schema) => named(format!("{schema}{}{lower}", crate::namespace::SEP)),
                None => target,
            },
        };
        Expr::Cast {
            expr: alloc::boxed::Box::new(Expr::Literal(Literal::String(lit))),
            target,
        }
    }
}

fn named(name: String) -> CastTarget {
    CastTarget::Named(name)
}

/// The digits written after the seconds' point, at most 6; none when there
/// are no such digits.
fn written_fsp(time: &str) -> Option<u8> {
    let (_, frac) = time.split_once('.')?;
    let n = frac.bytes().take_while(u8::is_ascii_digit).count();
    (n > 0).then(|| u8::try_from(n.min(6)).expect("at most 6"))
}

#[cfg(test)]
mod tests {
    use super::written_fsp;

    #[test]
    fn counts_the_digits_written() {
        assert_eq!(written_fsp("05:06:07"), None);
        assert_eq!(written_fsp("05:06:07."), None);
        assert_eq!(written_fsp("05:06:07.5"), Some(1));
        assert_eq!(written_fsp("05:06:07.50"), Some(2));
        assert_eq!(written_fsp("05:06:07.1234567"), Some(6));
        assert_eq!(written_fsp("05:06:07.12+05:00"), Some(2));
    }
}
