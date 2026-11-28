//! The SQL/XML calls written in a syntax of their own: `XMLELEMENT(NAME n,
//! XMLATTRIBUTES(v AS a, …), content …)`, `XMLFOREST(v AS n, …)`,
//! `XMLPARSE(DOCUMENT|CONTENT v [PRESERVE|STRIP WHITESPACE])`,
//! `XMLSERIALIZE(DOCUMENT|CONTENT v AS type [[NO] INDENT])`,
//! `XMLPI(NAME n [, v])`, `XMLROOT(v, VERSION v|NO VALUE [, STANDALONE
//! YES|NO|NO VALUE])` and `XMLEXISTS(p PASSING [BY REF|VALUE] v)`. Each is
//! lowered onto a call marked `CallSyntax::Sql`, so it is written back in
//! its own syntax; a keyword the syntax takes is carried as a string.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{CallSyntax, Expr, Literal};
use crate::lexer::Token;

fn sql_call(name: &str, args: Vec<Expr>) -> Expr {
    Expr::FunctionCall {
        syntax: CallSyntax::Sql,
        name: String::from(name),
        args,
    }
}

fn word(s: &str) -> Expr {
    Expr::Literal(Literal::String(String::from(s)))
}

impl Parser {
    pub(super) fn peek_word(&self, w: &str) -> bool {
        matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case(w))
    }

    pub(super) fn eat_word(&mut self, w: &str) -> bool {
        let here = self.peek_word(w);
        if here {
            self.advance();
        }
        here
    }

    pub(super) fn expect_word(&mut self, w: &str, what: &str) -> Result<(), ParseError> {
        if self.eat_word(w) {
            return Ok(());
        }
        Err(self.err(format!("expected {w} in {what}, got {:?}", self.peek())))
    }

    /// An XML name: a bare one folded to lower case, a quoted one as written.
    fn xml_name(&mut self, what: &str) -> Result<String, ParseError> {
        match self.advance() {
            Token::Ident(n) => Ok(n.to_ascii_lowercase()),
            Token::QuotedIdent(n) => Ok(n),
            other => Err(self.err(format!("expected a name in {what}, got {other:?}"))),
        }
    }

    /// `v [AS name]` pairs, a column naming its own; `kind` is the
    /// element or the attribute PostgreSQL names in the refusal.
    fn xml_named_values(&mut self, kind: &str) -> Result<Vec<Expr>, ParseError> {
        let mut out = Vec::new();
        loop {
            let at = self.pos;
            let val = self.parse_expr(0)?;
            let name = if matches!(self.peek(), Token::As) {
                self.advance();
                self.xml_name("an XML name")?
            } else if let Expr::Column(c) = &val {
                c.name.clone()
            } else {
                self.pos = at;
                return Err(self.err(format!(
                    "unnamed XML {kind} value must be a column reference"
                )));
            };
            out.push(word(&name));
            out.push(val);
            if !matches!(self.peek(), Token::Comma) {
                return Ok(out);
            }
            self.advance();
        }
    }

    fn xml_mode(&mut self) -> Option<&'static str> {
        if self.eat_word("document") {
            Some("document")
        } else if self.eat_word("content") {
            Some("content")
        } else {
            None
        }
    }

    /// An SQL/XML call, its `(` read; `None` where `first` is not one or
    /// is written as an ordinary call.
    pub(super) fn parse_xml_head(&mut self, first: &str) -> Result<Option<Expr>, ParseError> {
        let lower = first.to_ascii_lowercase();
        if let Some(call) = self.parse_sqljson_head(&lower)? {
            return Ok(Some(call));
        }
        let call = match lower.as_str() {
            "xmlparse" if self.peek_word("document") || self.peek_word("content") => {
                let mode = self.xml_mode().unwrap_or("content");
                let src = self.parse_expr(0)?;
                let ws = if self.eat_word("preserve") {
                    self.expect_word("whitespace", "XMLPARSE")?;
                    "preserve"
                } else {
                    if self.eat_word("strip") {
                        self.expect_word("whitespace", "XMLPARSE")?;
                    }
                    "strip"
                };
                sql_call("__xmlparse", alloc::vec![src, word(mode), word(ws)])
            }
            "xmlelement" if self.peek_word("name") => {
                self.advance();
                let name = self.xml_name("XMLELEMENT")?;
                let mut attrs = Vec::new();
                let mut content = Vec::new();
                while matches!(self.peek(), Token::Comma) {
                    self.advance();
                    let opens = self.peek_word("xmlattributes")
                        && matches!(self.tokens.get(self.pos + 1), Some(Token::LParen));
                    if opens && attrs.is_empty() && content.is_empty() {
                        self.advance();
                        self.advance();
                        attrs = self.xml_named_values("attribute")?;
                        self.close_xml_call("XMLATTRIBUTES")?;
                    } else {
                        content.push(self.parse_expr(0)?);
                    }
                }
                let count = i64::try_from(attrs.len() / 2).unwrap_or(0);
                let mut args = alloc::vec![word(&name), Expr::Literal(Literal::Integer(count))];
                args.extend(attrs);
                args.extend(content);
                sql_call("xmlelement", args)
            }
            "xmlforest" if !matches!(self.peek(), Token::RParen) => {
                sql_call("xmlforest", self.xml_named_values("element")?)
            }
            "xmlserialize" if self.peek_word("document") || self.peek_word("content") => {
                let mode = self.xml_mode().unwrap_or("content");
                let src = self.parse_expr(0)?;
                if !matches!(self.advance(), Token::As) {
                    return Err(self.err("expected AS in XMLSERIALIZE".into()));
                }
                // the type travels as a cast of NULL, which names it the way
                // every cast does
                let target = self.parse_cast_target()?;
                let ty = Expr::Cast {
                    expr: Box::new(Expr::Literal(Literal::Null)),
                    target,
                };
                let indent = if self.eat_word("indent") {
                    "indent"
                } else {
                    if self.peek_word("no") {
                        self.advance();
                        self.expect_word("indent", "XMLSERIALIZE")?;
                    }
                    "no indent"
                };
                sql_call(
                    "__xmlserialize",
                    alloc::vec![src, word(mode), ty, word(indent)],
                )
            }
            "xmlpi" if self.peek_word("name") => {
                self.advance();
                let mut args = alloc::vec![word(&self.xml_name("XMLPI")?)];
                if matches!(self.peek(), Token::Comma) {
                    self.advance();
                    args.push(self.parse_expr(0)?);
                }
                sql_call("__xmlpi", args)
            }
            "xmlroot" => {
                let src = self.parse_expr(0)?;
                if !matches!(self.advance(), Token::Comma) {
                    return Err(self.err("expected , VERSION in XMLROOT".into()));
                }
                self.expect_word("version", "XMLROOT")?;
                let version = if self.peek_word("no") {
                    self.advance();
                    self.expect_word("value", "XMLROOT")?;
                    None
                } else {
                    Some(self.parse_expr(0)?)
                };
                let standalone = if matches!(self.peek(), Token::Comma) {
                    self.advance();
                    self.expect_word("standalone", "XMLROOT")?;
                    if self.eat_word("yes") {
                        "yes"
                    } else {
                        self.expect_word("no", "XMLROOT")?;
                        if self.eat_word("value") {
                            "no value"
                        } else {
                            "no"
                        }
                    }
                } else {
                    "omitted"
                };
                let mut args = alloc::vec![src, word(standalone)];
                args.extend(version);
                sql_call("__xmlroot", args)
            }
            "xmlconcat" if !matches!(self.peek(), Token::RParen) => {
                let mut args = alloc::vec![self.parse_expr(0)?];
                while matches!(self.peek(), Token::Comma) {
                    self.advance();
                    args.push(self.parse_expr(0)?);
                }
                sql_call("xmlconcat", args)
            }
            "xmlexists" => {
                let path = self.xml_primary()?;
                self.expect_word("passing", "XMLEXISTS")?;
                self.xml_passing_mechanism();
                let src = self.xml_primary()?;
                self.xml_passing_mechanism();
                sql_call("xmlexists", alloc::vec![path, src])
            }
            _ => return Ok(None),
        };
        self.close_xml_call(first)?;
        Ok(Some(call))
    }

    /// A primary expression, as XMLEXISTS takes its two arguments: a cast
    /// or an operator outside parentheses is refused at its token.
    pub(super) fn xml_primary(&mut self) -> Result<Expr, ParseError> {
        // read ahead: consumed tokens are not kept
        let mut depth = 0i32;
        for at in self.pos..self.tokens.len() {
            match &self.tokens[at] {
                Token::LParen | Token::LBracket => depth += 1,
                Token::RParen | Token::RBracket if depth == 0 => break,
                Token::RParen | Token::RBracket => depth -= 1,
                Token::DoubleColon if depth == 0 => {
                    return Err(
                        self.err_at(at, "expected a parenthesized cast in XMLEXISTS".into())
                    );
                }
                Token::Comma | Token::By | Token::Eof if depth == 0 => break,
                Token::Ident(w)
                    if depth == 0
                        && (w.eq_ignore_ascii_case("passing")
                            || w.eq_ignore_ascii_case("columns")) =>
                {
                    break;
                }
                _ => {}
            }
        }
        self.parse_atom()
    }

    /// `BY REF` or `BY VALUE`, which PostgreSQL accepts and ignores.
    pub(super) fn xml_passing_mechanism(&mut self) {
        if matches!(self.peek(), Token::By) || self.peek_word("by") {
            self.advance();
            if !self.eat_word("ref") {
                self.eat_word("value");
            }
        }
    }

    pub(super) fn close_xml_call(&mut self, what: &str) -> Result<(), ParseError> {
        if !matches!(self.peek(), Token::RParen) {
            return Err(self.err(format!("expected ')' to close {what}")));
        }
        self.advance();
        Ok(())
    }
}
