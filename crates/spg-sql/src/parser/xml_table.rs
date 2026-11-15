//! `XMLTABLE([XMLNAMESPACES(…),] row PASSING [BY REF|VALUE] doc [BY
//! REF|VALUE] COLUMNS …) [AS alias [(cols)]]` in FROM. The row and
//! document are primary expressions, as XMLEXISTS takes them; a PATH,
//! DEFAULT or namespace URI is an operand without boolean operators.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{SrcToken, TableRef, XmlTable, XmlTableColumn};
use crate::lexer::Token;

/// The comparison rung: what binds tighter than IS, AND and OR.
const OPERAND: u8 = 5;

impl Parser {
    /// Whether the next tokens open an XMLTABLE call, `LATERAL` or not.
    pub(super) fn at_xml_table(&self) -> bool {
        let at = self.pos + usize::from(self.peek_word("lateral"));
        matches!(self.tokens.get(at), Some(Token::Ident(w)) if w.eq_ignore_ascii_case("xmltable"))
            && matches!(self.tokens.get(at + 1), Some(Token::LParen))
    }

    /// The item, wrapped in the derived table that runs it.
    #[inline(never)]
    pub(super) fn parse_xml_table_ref(&mut self) -> Result<TableRef, ParseError> {
        let lateral = self.eat_word("lateral");
        self.advance();
        self.advance();
        let mut namespaces: Vec<(Option<String>, crate::ast::Expr)> = Vec::new();
        if self.peek_word("xmlnamespaces")
            && matches!(self.tokens.get(self.pos + 1), Some(Token::LParen))
        {
            self.advance();
            self.advance();
            loop {
                let at = self.pos;
                if matches!(self.peek(), Token::Default) {
                    self.advance();
                    if namespaces.iter().any(|(p, _)| p.is_none()) {
                        return Err(
                            self.err_at(at, String::from("only one default namespace is allowed"))
                        );
                    }
                    namespaces.push((None, self.parse_expr(OPERAND)?));
                } else {
                    let uri = self.parse_expr(OPERAND)?;
                    if !matches!(self.peek(), Token::As) {
                        return Err(self.err("expected AS in XMLNAMESPACES".into()));
                    }
                    self.advance();
                    let name = self.expect_one_ident()?;
                    if namespaces.iter().any(|(p, _)| p.as_ref() == Some(&name)) {
                        return Err(
                            self.err_at(at, format!("namespace name \"{name}\" is not unique"))
                        );
                    }
                    namespaces.push((Some(name), uri));
                }
                if !matches!(self.peek(), Token::Comma) {
                    break;
                }
                self.advance();
            }
            self.close_xml_call("XMLNAMESPACES")?;
            if !matches!(self.advance(), Token::Comma) {
                return Err(self.err("expected ',' after XMLNAMESPACES".into()));
            }
        }
        let row = self.xml_primary()?;
        self.expect_word("passing", "XMLTABLE")?;
        self.xml_passing_mechanism();
        // a parenthesized document is placed where its expression starts
        let opens = self.tokens[self.pos..]
            .iter()
            .take_while(|t| matches!(t, Token::LParen));
        let doc_at = SrcToken::at(self.pos + opens.count());
        let doc = self.xml_primary()?;
        self.xml_passing_mechanism();
        self.expect_word("columns", "XMLTABLE")?;
        let mut columns: Vec<XmlTableColumn> = Vec::new();
        let mut ordinality = false;
        loop {
            let at = self.pos;
            let name = self.expect_one_ident()?;
            if columns.iter().any(|c| c.name == name) {
                return Err(self.err_at(at, format!("column name \"{name}\" is not unique")));
            }
            let col = if matches!(self.peek(), Token::For) {
                self.advance();
                self.expect_word("ordinality", "XMLTABLE")?;
                if ordinality {
                    return Err(self.err_at(
                        at,
                        String::from("only one FOR ORDINALITY column is allowed"),
                    ));
                }
                ordinality = true;
                XmlTableColumn {
                    name,
                    ty: None,
                    path: None,
                    default: None,
                    default_at: SrcToken::NONE,
                    default_reads_columns: false,
                    not_null: false,
                }
            } else {
                self.xml_table_column(name)?
            };
            columns.push(col);
            if !matches!(self.peek(), Token::Comma) {
                break;
            }
            self.advance();
        }
        self.close_xml_call("XMLTABLE")?;
        let (alias, column_aliases) = self.parse_optional_alias_with_columns()?;
        let xml_table = XmlTable {
            namespaces,
            row,
            doc,
            doc_at,
            columns,
        };
        let tref = TableRef {
            name: alias.clone().unwrap_or_else(|| String::from("xmltable")),
            alias,
            unnest_column_aliases: column_aliases,
            lateral,
            xml_table: Some(Box::new(xml_table)),
            ..Default::default()
        };
        // always run as a derived table, which every FROM position takes
        Ok(Self::wrap_correlated_srf(tref))
    }

    /// `type` and its options, in any order, each at most once.
    fn xml_table_column(&mut self, name: String) -> Result<XmlTableColumn, ParseError> {
        let ty = Some(self.parse_cast_target()?);
        let mut col = XmlTableColumn {
            name,
            ty,
            path: None,
            default: None,
            default_at: SrcToken::NONE,
            default_reads_columns: false,
            not_null: false,
        };
        let mut nullness = false;
        loop {
            let at = self.pos;
            if self.eat_word("path") {
                if col.path.is_some() {
                    return Err(self.err_at(
                        at,
                        String::from("only one PATH value per column is allowed"),
                    ));
                }
                col.path = Some(self.parse_expr(OPERAND)?);
                continue;
            }
            if matches!(self.peek(), Token::Default) {
                self.advance();
                if col.default.is_some() {
                    return Err(self.err_at(at, String::from("only one DEFAULT value is allowed")));
                }
                col.default_at = SrcToken::at(self.pos);
                let d = self.parse_expr(OPERAND)?;
                col.default_reads_columns = Self::expr_has_any_column(&d);
                col.default = Some(d);
                continue;
            }
            let not_null = matches!(self.peek(), Token::Not)
                && matches!(self.tokens.get(self.pos + 1), Some(Token::Null));
            if !not_null && !matches!(self.peek(), Token::Null) {
                return Ok(col);
            }
            if nullness {
                return Err(self.err_at(
                    at,
                    format!(
                        "conflicting or redundant NULL / NOT NULL declarations for column \"{}\"",
                        col.name
                    ),
                ));
            }
            nullness = true;
            col.not_null = not_null;
            self.advance();
            if not_null {
                self.advance();
            }
        }
    }
}

impl TableRef {
    /// The XMLTABLE item this one runs per outer row, when this is the
    /// wrapper the parser made for it.
    #[must_use]
    pub fn wrapped_xml_table(&self) -> Option<&TableRef> {
        let inner = self.lateral_subquery.as_deref()?;
        let from = inner.from.as_ref()?;
        let one = from.joins.is_empty()
            && inner.where_.is_none()
            && matches!(inner.items.as_slice(), [crate::ast::SelectItem::Wildcard]);
        (one && from.primary.xml_table.is_some()).then_some(&from.primary)
    }
}

#[cfg(test)]
mod tests {
    use crate::ast::Statement;
    use alloc::format;
    use alloc::string::String;

    fn round(sql: &str) -> String {
        let s = match crate::parser::parse_statement(sql) {
            Ok(Statement::Select(s)) => s,
            other => panic!("{other:?}"),
        };
        format!("{s}")
    }

    #[test]
    fn stored_text_reads_back_the_same() {
        for sql in [
            "SELECT * FROM t CROSS JOIN LATERAL XMLTABLE('/r' PASSING '<r/>' COLUMNS n int) x",
            "SELECT * FROM XMLTABLE(XMLNAMESPACES('u' AS p, DEFAULT 'd'), '/p:r' PASSING BY REF \
             d BY VALUE COLUMNS a int PATH 'x' DEFAULT 1 + 2 NOT NULL, o FOR ORDINALITY, \
             b varchar(3) NULL) AS t (c, e)",
        ] {
            let once = round(sql);
            assert_eq!(round(&once), once, "{sql}");
            assert!(once.contains("XMLTABLE("), "{once}");
        }
        assert!(
            round(
                "SELECT * FROM t CROSS JOIN LATERAL XMLTABLE('/r' PASSING '<r/>' COLUMNS n int) x"
            )
            .contains("LATERAL XMLTABLE")
        );
    }
}
