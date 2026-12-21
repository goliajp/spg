//! `TYPE 'literal'`: `DATE '2003-01-02'`, `TIME '10:30'`, `TIMESTAMP '…'` is
//! the string cast to the type, so the runtime text paths read it.

use alloc::format;
use alloc::string::String;

use super::Parser;
use crate::ast::{CastTarget, Expr, Literal};
use crate::lexer::Token;

impl Parser {
    /// The string after a type name the guard has seen. In MySQL a TIME or
    /// DATETIME literal is of the precision its fraction is written with
    /// (`TIME '05:06:07.50'` is a TIME(2)), so it keeps its digits until a
    /// column of fewer digits stores it, as MySQL 9.7 does.
    pub(super) fn typed_literal(&mut self, ident: &str) -> Expr {
        let lower = ident.to_ascii_lowercase();
        let target = cast_target(&lower, self.mysql_dialect).expect("guard checked");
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

    /// The string after `TIME|TIMESTAMP WITH|WITHOUT TIME ZONE`.
    #[inline(never)]
    pub(super) fn zoned_literal(&mut self, base: &str, with_tz: bool) -> Expr {
        let Token::String(lit) = self.advance() else {
            unreachable!("guard checked a string token");
        };
        let target = match (base.eq_ignore_ascii_case("time"), with_tz) {
            (true, true) => named(String::from("timetz")),
            (true, false) => named(String::from("time")),
            (false, true) => CastTarget::Timestamptz,
            (false, false) => CastTarget::Timestamp,
        };
        Expr::Cast {
            expr: alloc::boxed::Box::new(Expr::Literal(Literal::String(lit))),
            target,
        }
    }
}

/// v7.37 — map a scalar type keyword to its [`CastTarget`] for the PG
/// `TYPE 'literal'` typed-literal syntax (`time '10:30'` == `'10:30'::time`).
/// `interval` is intentionally absent (handled by its own parser arm).
/// Returns `None` for names that aren't sensible as a bare typed literal, so
/// the caller falls back to treating the ident as a column reference.
pub(super) fn cast_target(ident: &str, mysql: bool) -> Option<CastTarget> {
    Some(match ident {
        "date" => CastTarget::Date,
        "timestamp" | "datetime" => CastTarget::Timestamp,
        "timestamptz" => CastTarget::Timestamptz,
        "bool" | "boolean" => CastTarget::Bool,
        "int" | "integer" | "int4" => CastTarget::Int,
        "bigint" | "int8" => CastTarget::BigInt,
        "float8" | "double precision" => CastTarget::Float,
        "uuid" => CastTarget::Uuid,
        "bytea" => CastTarget::Bytea,
        "json" => CastTarget::Json,
        "jsonb" => CastTarget::Jsonb,
        "tsvector" if !mysql => CastTarget::TsVector,
        // Types without a dedicated CastTarget variant flow through the
        // generic Named path (engine resolves via column_type_to_data_type).
        "time" | "timetz" | "smallint" | "int2" | "numeric" | "decimal"
        | "real" | "float4" | "inet" | "cidr" | "macaddr" | "macaddr8"
        | "money" | "bit" | "varbit"
        // Geometric types accept the `TYPE 'literal'` prefix spelling too.
        | "point" | "line" | "lseg" | "box" | "path" | "polygon" | "circle"
        // Range / multirange types likewise.
        | "int4range" | "int8range" | "numrange" | "daterange" | "tsrange"
        | "tstzrange" | "int4multirange" | "int8multirange" | "nummultirange"
        | "datemultirange" | "tsmultirange" | "tstzmultirange"
        // v7.39 (read01 round 18) — oid / name / jsonpath literal prefixes.
        | "oid" | "name" | "jsonpath" | "pg_lsn" | "varchar" | "text" | "xid" | "xid8" => {
            CastTarget::Named(alloc::string::String::from(ident))
        }
        _ => return None,
    })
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
