//! The value of `SET name = …`, in `SET` and in `ALTER ROLE | DATABASE …
//! SET`, folded into one string as PostgreSQL flattens it. A list
//! parameter quotes each element as an identifier, so the one string still
//! tells its elements apart: `SET search_path = 'a, b'` is one schema,
//! shown `"a, b"`, where `a, b` is two.

use alloc::format;
use alloc::string::String;

use super::{ParseError, Parser};
use crate::ast::SetValue;
use crate::lexer::Token;

/// The parameters whose value is a list of names.
pub const LISTS: [&str; 5] = [
    "local_preload_libraries",
    "search_path",
    "session_preload_libraries",
    "shared_preload_libraries",
    "temp_tablespaces",
];

impl Parser {
    pub(super) fn parse_set_list(&mut self, name: &str) -> Result<SetValue, ParseError> {
        let list = LISTS.contains(&name.to_ascii_lowercase().as_str());
        let element = |v: SetValue| match v {
            SetValue::String(s) | SetValue::Ident(s) if list => {
                SetValue::String(crate::keywords::quote(&s))
            }
            v => v,
        };
        let mut value = element(self.parse_set_value()?);
        // `, name =` / `, name TO` continues a MySQL multi-assign; any
        // other comma continues the list
        while matches!(self.peek(), Token::Comma) {
            let name = self.pos + 1 + usize::from(self.mysql_scope_at(self.pos + 1));
            let is_assign = matches!(
                self.tokens.get(name),
                Some(Token::Ident(_) | Token::QuotedIdent(_) | Token::SessionVar(_))
            ) && matches!(self.tokens.get(name + 1), Some(Token::Eq | Token::To));
            if is_assign {
                break;
            }
            self.advance();
            let next = element(self.parse_set_value()?);
            value = SetValue::String(format!("{}, {}", text(&value), text(&next)));
        }
        Ok(value)
    }

    /// The name one assignment of a `SET` sets. In MySQL each may have its
    /// own scope: `SET SESSION a = 1, SESSION b = 2`.
    pub(super) fn parse_assigned_name(&mut self) -> Result<String, ParseError> {
        if self.mysql_scope_at(self.pos) {
            self.advance();
        }
        self.parse_set_param_name()
    }

    fn mysql_scope_at(&self, at: usize) -> bool {
        let scope = |s: &str| {
            ["session", "local", "global"]
                .iter()
                .any(|w| s.eq_ignore_ascii_case(w))
        };
        self.mysql_dialect
            && matches!(self.tokens.get(at), Some(Token::Ident(s)) if scope(s))
            && matches!(
                self.tokens.get(at + 1),
                Some(Token::Ident(_) | Token::QuotedIdent(_))
            )
    }
}

pub(super) fn text(v: &SetValue) -> String {
    match v {
        SetValue::String(s) | SetValue::Ident(s) | SetValue::Number(s) => s.clone(),
        SetValue::Default => "DEFAULT".into(),
        SetValue::Null => "NULL".into(),
    }
}
