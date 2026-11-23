//! PL/pgSQL's cursors: their declaration, OPEN, FETCH, MOVE, CLOSE and the
//! FOR loop over one.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::plpgsql_cursor::{CursorDecl, CursorSource, CursorStep, CursorStmt};
use crate::ast::{
    CursorDirection, Expr, FunctionArgType, PlPgSqlBlock, PlPgSqlDeclare, PlPgSqlStmt,
    PlPgSqlStmtKind, Statement,
};
use crate::lexer::Token;

/// What a declared variable is to a cursor statement.
#[derive(Debug, Clone)]
pub(super) enum CursorVar {
    Bound(Box<CursorDecl>),
    Refcursor,
    Other,
}

fn is_word(t: Option<&Token>, w: &str) -> bool {
    matches!(t, Some(Token::Ident(s)) if s.eq_ignore_ascii_case(w))
}

impl Parser {
    fn word(&self, w: &str) -> bool {
        is_word(self.tokens.get(self.pos), w)
    }

    /// Whether a declaration's type is a CURSOR.
    pub(super) fn at_cursor_decl(&self) -> bool {
        let next = |n| self.tokens.get(self.pos + n);
        let after = |n| is_word(next(n), "cursor");
        // a type named cursor is none: `CURSOR` is followed by FOR, IS or its arguments
        let opens = |n| matches!(next(n), Some(Token::For | Token::Is | Token::LParen));
        (after(0) && opens(1))
            || (is_word(next(0), "scroll") && after(1))
            || (is_word(next(0), "no") && is_word(next(1), "scroll") && after(2))
    }

    fn parse_scroll(&mut self) -> Option<bool> {
        let no = self.word("no") && is_word(self.tokens.get(self.pos + 1), "scroll");
        if no {
            self.advance();
        }
        if !self.word("scroll") {
            return None;
        }
        self.advance();
        Some(!no)
    }

    pub(super) fn parse_cursor_decl(&mut self) -> Result<CursorDecl, ParseError> {
        let scroll = self.parse_scroll();
        self.advance(); // CURSOR
        let mut params = Vec::new();
        if matches!(self.peek(), Token::LParen) {
            self.advance();
            loop {
                let name = self.expect_ident_like()?;
                let from = self.pos;
                let mut depth = 0i32;
                loop {
                    match self.peek() {
                        Token::LParen => depth += 1,
                        Token::RParen if depth > 0 => depth -= 1,
                        Token::RParen | Token::Comma if depth == 0 => break,
                        Token::Eof | Token::Semicolon => {
                            return Err(self.err(format!("expected ), got {:?}", self.peek())));
                        }
                        _ => {}
                    }
                    self.advance();
                }
                let ty = self.body_span(from, self.pos).unwrap_or_default();
                params.push((name, ty));
                let done = matches!(self.peek(), Token::RParen);
                self.advance();
                if done {
                    break;
                }
            }
        }
        if !matches!(self.peek(), Token::For | Token::Is) {
            return Err(self.err(format!("expected FOR, got {:?}", self.peek())));
        }
        self.advance();
        match self.parse_one_statement()? {
            Statement::Select(query) => Ok(CursorDecl {
                params,
                scroll,
                query,
            }),
            other => Err(self.err(format!("expected a query, got {other:?}"))),
        }
    }

    /// The innermost declaration of `name` in scope.
    fn cursor_var(&self, name: &str) -> Option<&CursorVar> {
        let mine = |v: &&(String, CursorVar)| v.0.eq_ignore_ascii_case(name);
        self.plpgsql_vars.iter().rev().find(mine).map(|v| &v.1)
    }

    /// The variable a cursor statement names; `$n` names an argument.
    fn parse_cursor_name(&mut self) -> Result<String, ParseError> {
        let at = self.pos;
        let name = match self.peek() {
            Token::Placeholder(n) => {
                let name = format!("${n}");
                self.advance();
                name
            }
            _ => self.expect_ident_like()?,
        };
        if matches!(self.cursor_var(&name), Some(CursorVar::Other)) {
            let msg = format!("variable \"{name}\" must be of type cursor or refcursor");
            return Err(self.err_at(at, msg));
        }
        Ok(name)
    }

    /// The arguments of a bound cursor, in its order.
    fn parse_cursor_args(
        &mut self,
        name: &str,
        decl: &CursorDecl,
    ) -> Result<Vec<Expr>, ParseError> {
        if !matches!(self.peek(), Token::LParen) {
            if decl.params.is_empty() {
                return Ok(Vec::new());
            }
            return Err(self.err(format!("cursor \"{name}\" has arguments")));
        }
        if decl.params.is_empty() {
            return Err(self.err(format!("cursor \"{name}\" has no arguments")));
        }
        self.advance();
        let mut args: Vec<Option<Expr>> = alloc::vec![None; decl.params.len()];
        let mut n = 0;
        loop {
            let named = matches!(
                self.tokens.get(self.pos + 1),
                Some(Token::ColonEq | Token::FatArrow)
            );
            let at = if named {
                let arg = self.expect_ident_like()?;
                let is = |p: &(String, String)| p.0.eq_ignore_ascii_case(&arg);
                let Some(i) = decl.params.iter().position(is) else {
                    let msg = format!("cursor \"{name}\" has no argument named \"{arg}\"");
                    return Err(self.err_at(self.pos - 1, msg));
                };
                self.advance();
                i
            } else {
                n
            };
            if n >= decl.params.len() {
                return Err(self.err(format!("too many arguments for cursor \"{name}\"")));
            }
            let value = self.parse_expr(0)?;
            if args[at].replace(value).is_some() {
                let msg = format!(
                    "value for parameter \"{}\" of cursor \"{name}\" specified more than once",
                    decl.params[at].0
                );
                return Err(self.err(msg));
            }
            n += 1;
            if !matches!(self.peek(), Token::Comma) {
                break;
            }
            if n >= decl.params.len() {
                return Err(self.err(format!("too many arguments for cursor \"{name}\"")));
            }
            self.advance();
        }
        if n < decl.params.len() {
            return Err(self.err(format!("not enough arguments for cursor \"{name}\"")));
        }
        if !matches!(self.peek(), Token::RParen) {
            return Err(self.err(format!("expected ), got {:?}", self.peek())));
        }
        self.advance();
        Ok(args.into_iter().flatten().collect())
    }

    /// OPEN, FETCH, MOVE or CLOSE, when the statement is one.
    pub(super) fn try_parse_cursor_stmt(&mut self) -> Result<Option<PlPgSqlStmtKind>, ParseError> {
        let names = matches!(
            self.tokens.get(self.pos + 1),
            Some(Token::Ident(_) | Token::QuotedIdent(_) | Token::Placeholder(_))
        );
        // a count or ALL may stand before the cursor of these
        let moves = self.word("fetch") || self.word("move");
        let stmt = if moves && !self.assigns() {
            let (start, fetch) = (self.pos, self.word("fetch"));
            self.advance();
            self.parse_cursor_motion(start, fetch)?
        } else if names && self.word("open") {
            self.advance();
            self.parse_open()?
        } else if names && self.word("close") {
            self.advance();
            let cursor = self.parse_cursor_name()?;
            CursorStmt::Close { cursor }
        } else {
            return Ok(None);
        };
        Ok(Some(PlPgSqlStmtKind::Cursor(Box::new(stmt))))
    }

    /// Whether the statement assigns to a variable of the word it starts with.
    fn assigns(&self) -> bool {
        matches!(
            self.tokens.get(self.pos + 1),
            Some(Token::ColonEq | Token::Eq | Token::Dot | Token::LBracket)
        )
    }

    fn parse_open(&mut self) -> Result<CursorStmt, ParseError> {
        let cursor = self.parse_cursor_name()?;
        if let Some(CursorVar::Bound(decl)) = self.cursor_var(&cursor).cloned() {
            let args = self.parse_cursor_args(&cursor, &decl)?;
            let source = Box::new(CursorSource::Bound { decl: *decl, args });
            return Ok(CursorStmt::Open { cursor, source });
        }
        // of a name no block declares, a routine's argument has a FOR
        let unknown = matches!(self.peek(), Token::Semicolon) && self.cursor_var(&cursor).is_none();
        if unknown {
            let msg = format!("\"{cursor}\" is not a known variable");
            return Err(self.err_at(self.pos - 1, msg));
        }
        let scroll = self.parse_scroll();
        if !matches!(self.peek(), Token::For) {
            return Err(self.err(format!("expected FOR, got {:?}", self.peek())));
        }
        self.advance();
        if !self.word("execute") {
            let query = self.parse_one_statement()?;
            let source = Box::new(CursorSource::Query { scroll, query });
            return Ok(CursorStmt::Open { cursor, source });
        }
        self.advance();
        let sql = self.parse_expr(0)?;
        let mut using = Vec::new();
        if self.word("using") {
            self.advance();
            using.push(self.parse_expr(0)?);
            while matches!(self.peek(), Token::Comma) {
                self.advance();
                using.push(self.parse_expr(0)?);
            }
        }
        let source = Box::new(CursorSource::Execute { scroll, sql, using });
        Ok(CursorStmt::Open { cursor, source })
    }

    /// `[direction [FROM | IN]] cursor [INTO target]`.
    fn parse_cursor_motion(&mut self, start: usize, fetch: bool) -> Result<CursorStmt, ParseError> {
        let step = self.parse_cursor_step()?;
        if matches!(self.peek(), Token::From | Token::In) {
            self.advance();
        }
        let cursor = self.parse_cursor_name()?;
        if !fetch {
            return Ok(CursorStmt::Move { cursor, step });
        }
        if !matches!(self.peek(), Token::Into) {
            return Err(self.err(format!("expected INTO, got {:?}", self.peek())));
        }
        if matches!(
            step,
            CursorStep::Forward(_)
                | CursorStep::Backward(_)
                | CursorStep::Fixed(CursorDirection::All | CursorDirection::BackwardAll)
        ) {
            let msg = String::from("FETCH statement cannot return multiple rows");
            return Err(self.err_at(start, msg));
        }
        let (into, _, after) = self.targets_after_into(self.pos + 1)?;
        self.pos = after;
        Ok(CursorStmt::Fetch { cursor, step, into })
    }

    fn parse_cursor_step(&mut self) -> Result<CursorStep, ParseError> {
        use CursorDirection as D;
        // a variable of a direction's name is the cursor
        let last = matches!(
            self.tokens.get(self.pos + 1),
            Some(Token::Into | Token::Semicolon | Token::Eof)
        );
        if last {
            return Ok(CursorStep::Fixed(D::Next));
        }
        let all = |t: &Token| matches!(t, Token::All) || is_word(Some(t), "all");
        for (w, d) in [
            ("next", D::Next),
            ("prior", D::Prior),
            ("first", D::First),
            ("last", D::Last),
        ] {
            if self.word(w) {
                self.advance();
                return Ok(CursorStep::Fixed(d));
            }
        }
        if all(self.peek()) {
            self.advance();
            return Ok(CursorStep::Fixed(D::All));
        }
        for (w, step) in [
            ("absolute", CursorStep::Absolute as fn(Expr) -> CursorStep),
            ("relative", CursorStep::Relative),
        ] {
            if self.word(w) {
                self.advance();
                return Ok(step(self.parse_step_count()?));
            }
        }
        for (w, one, every, step) in [
            (
                "forward",
                D::Next,
                D::All,
                CursorStep::Forward as fn(Expr) -> CursorStep,
            ),
            ("backward", D::Prior, D::BackwardAll, CursorStep::Backward),
        ] {
            if !self.word(w) {
                continue;
            }
            self.advance();
            if all(self.peek()) {
                self.advance();
                return Ok(CursorStep::Fixed(every));
            }
            let bare = matches!(self.peek(), Token::From | Token::In)
                || matches!(
                    self.tokens.get(self.pos + 1),
                    Some(Token::Into | Token::Semicolon)
                );
            if bare {
                return Ok(CursorStep::Fixed(one));
            }
            return Ok(step(self.parse_step_count()?));
        }
        match self.peek() {
            Token::From | Token::In => Ok(CursorStep::Fixed(D::Next)),
            _ => Ok(CursorStep::Forward(self.parse_step_count()?)),
        }
    }

    fn parse_step_count(&mut self) -> Result<Expr, ParseError> {
        let was = core::mem::replace(&mut self.suppress_in_tail, true);
        let e = self.parse_expr(0);
        self.suppress_in_tail = was;
        e
    }

    /// `FOR r IN c [(args)] LOOP`, when `c` is a cursor variable.
    pub(super) fn try_parse_for_cursor(
        &mut self,
        label: Option<&str>,
    ) -> Result<Option<PlPgSqlStmtKind>, ParseError> {
        let (Some(Token::Ident(cursor) | Token::QuotedIdent(cursor)), true) = (
            self.tokens.get(self.pos + 3).cloned(),
            matches!(self.peek(), Token::For)
                && matches!(self.tokens.get(self.pos + 2), Some(Token::In)),
        ) else {
            return Ok(None);
        };
        if !matches!(self.tokens.get(self.pos + 4), Some(Token::LParen))
            && !is_word(self.tokens.get(self.pos + 4), "loop")
        {
            return Ok(None);
        }
        let decl = match self.cursor_var(&cursor) {
            Some(CursorVar::Bound(decl)) => decl.clone(),
            Some(CursorVar::Refcursor) => {
                let msg = String::from("cursor FOR loop must use a bound cursor variable");
                return Err(self.err_at(self.pos + 3, msg));
            }
            _ => return Ok(None),
        };
        let (line, start) = (self.line_of_token(self.pos), self.pos);
        self.advance(); // FOR
        let var = self.expect_ident_like()?;
        self.advance(); // IN
        self.advance(); // the cursor
        let args = self.parse_cursor_args(&cursor, &decl)?;
        if !self.word("loop") {
            return Err(self.err(format!("expected LOOP, got {:?}", self.peek())));
        }
        self.advance();
        let body = self.parse_plpgsql_stmt_list_until_end()?;
        self.expect_end_loop(label, "FOR IN cursor")?;
        // the loop variable is a record of the loop's own
        let record = PlPgSqlDeclare {
            name: var.clone(),
            ty: FunctionArgType::Raw("record".into()),
            default: None,
            constant: false,
            not_null: false,
            collation: None,
            line,
            default_text: None,
        };
        let kind = PlPgSqlStmtKind::ForCursor {
            var,
            cursor,
            decl,
            args,
            body,
            label: label.map(String::from),
        };
        let text = self.body_span(start, self.pos);
        Ok(Some(PlPgSqlStmtKind::Block(Box::new(PlPgSqlBlock {
            label: None,
            declarations: alloc::vec![record],
            statements: alloc::vec![PlPgSqlStmt { line, kind, text }],
            exception_handlers: Vec::new(),
        }))))
    }
}
