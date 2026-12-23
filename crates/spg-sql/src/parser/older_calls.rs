//! Reading text a release before 9.2.0 wrote. It took `position(a, b)`,
//! bare, in quotes or as `pg_catalog.position`, for `POSITION(a IN b)`,
//! where PostgreSQL calls the function, whose string comes first. Read by
//! this rule the call is the same node as `POSITION(a IN b)`, and the edits
//! that write the text in a form both readings agree on are noted. In FROM
//! that release called the function, so there only the name is quoted.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::ops::Range;

use super::sql_syntax_calls::sql_call;
use super::{ParseError, Parser};
use crate::ast::{BodyForm, Expr, FunctionBody};
use crate::lexer::Token;
use crate::older_text::{self, Respelled};

/// How a called name is written.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Spelling {
    Bare,
    Quoted,
    /// behind `pg_catalog.`, or in a MySQL session behind any database
    Qualified,
}

/// What reading a text by the older rule notes, by byte offsets in it.
pub(crate) struct NeedleFirst {
    text: String,
    starts: Vec<usize>,
    ends: Vec<usize>,
    /// the tokens a `… INTO …` statement is read without: the index the
    /// rebuilt vector starts at, and the range left out
    pub(super) cut: Option<(usize, Range<usize>)>,
    /// where an edit starts, where it ends, and what it writes
    edits: BTreeMap<usize, (usize, String)>,
    /// the calls of the built-in, a routine body in a literal counted with
    /// what it holds, by where each starts
    expr_calls: BTreeMap<usize, usize>,
    from_calls: BTreeMap<usize, usize>,
    /// the routine whose body in a literal could not be respelled
    pub(crate) unverified: Option<String>,
}

impl NeedleFirst {
    pub(super) fn new(text: &str, starts: &[usize], ends: Vec<usize>) -> Self {
        Self {
            text: String::from(text),
            starts: starts.to_vec(),
            ends,
            cut: None,
            edits: BTreeMap::new(),
            expr_calls: BTreeMap::new(),
            from_calls: BTreeMap::new(),
            unverified: None,
        }
    }

    /// The bytes token `i` of the parser's vector stands on.
    fn src_at(&self, i: usize) -> Range<usize> {
        let i = match &self.cut {
            Some((at, cut)) if at + i >= cut.start => at + i + cut.len(),
            Some((at, _)) => at + i,
            None => i,
        };
        self.starts[i]..self.ends[i]
    }

    fn written(&self, i: usize) -> &str {
        &self.text[self.src_at(i)]
    }

    fn edit(&mut self, i: usize, new: impl Into<String>) {
        let at = self.src_at(i);
        self.edits.insert(at.start, (at.end, new.into()));
    }

    /// Token `i` was put in front of the text's own.
    pub(super) fn spliced(&mut self, i: usize) {
        let at = self.starts[i];
        self.starts.insert(i, at);
        self.ends.insert(i, at);
    }

    /// `(calls in expressions, calls in FROM)`.
    pub(crate) fn calls(&self) -> (usize, usize) {
        (
            self.expr_calls.values().sum(),
            self.from_calls.values().sum(),
        )
    }

    /// The text with the edits made, `None` when there are none.
    pub(crate) fn respelled(&self) -> Option<String> {
        if self.edits.is_empty() {
            return None;
        }
        let mut out = String::with_capacity(self.text.len() + 16);
        let mut from = 0;
        for (&start, (end, new)) in &self.edits {
            out.push_str(&self.text[from..start]);
            // a quoted name or a literal may stand right after a word
            if out.ends_with(in_word) && new.starts_with(in_word) {
                out.push(' ');
            }
            out.push_str(new);
            from = *end;
        }
        out.push_str(&self.text[from..]);
        Some(out)
    }
}

fn in_word(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '$')
}

/// What follows the `(` of a `position` call.
#[derive(PartialEq, Eq)]
enum Shape {
    /// two plain arguments and nothing after the `)` that belongs to the call
    BuiltIn,
    /// any other list with a comma, or a clause after the `)`
    Other,
    /// no comma: `POSITION(a IN b)`, or no such call
    NoComma,
}

impl Parser {
    /// The shape of the call whose first argument is next, looked at
    /// without reading it, since reading takes the tokens.
    fn older_position_shape(&self) -> Shape {
        let word = |i: usize, w: &str| matches!(self.tokens.get(i), Some(Token::Ident(s) | Token::QuotedIdent(s)) if s.eq_ignore_ascii_case(w));
        let (mut depth, mut commas, mut plain) = (0usize, 0usize, true);
        let mut i = self.pos;
        loop {
            match self.tokens.get(i) {
                None | Some(Token::Eof) => return Shape::NoComma,
                Some(Token::RParen) if depth == 0 => break,
                Some(Token::LParen | Token::LBracket) => depth += 1,
                Some(Token::RParen | Token::RBracket) => depth = depth.saturating_sub(1),
                Some(Token::Comma) if depth == 0 => commas += 1,
                Some(Token::Order | Token::FatArrow | Token::ColonEq) if depth == 0 => {
                    plain = false;
                }
                Some(Token::Ident(s)) if depth == 0 && s.eq_ignore_ascii_case("variadic") => {
                    plain = false;
                }
                _ => {}
            }
            i += 1;
        }
        let clause = word(i + 1, "over")
            || word(i + 1, "filter")
            || word(i + 1, "within")
            || (self.null_treatment_at(i + 1) && word(i + 3, "over"));
        match commas {
            0 => Shape::NoComma,
            1 if plain && !clause => Shape::BuiltIn,
            _ => Shape::Other,
        }
    }

    /// Whether `IGNORE NULLS` or `RESPECT NULLS` stands at `i`.
    fn null_treatment_at(&self, i: usize) -> bool {
        let bare = |i: usize, w: &str| matches!(self.tokens.get(i), Some(Token::Ident(s)) if s.eq_ignore_ascii_case(w));
        (bare(i, "ignore") || bare(i, "respect")) && bare(i + 1, "nulls")
    }

    /// Whether the `position` call whose first argument is next is one an
    /// older release read as `POSITION(a IN b)`. One it read as a call of
    /// the function, which it never found, keeps its reading under a quoted
    /// name.
    #[inline(never)]
    pub(super) fn at_older_position(&mut self, spelling: Spelling) -> bool {
        let Some(open) = self.older_open_paren() else {
            return false;
        };
        let shape = self.older_position_shape();
        // `position(DISTINCT a, b)`
        let distinct = open + 1 < self.pos && !self.older_written(self.pos - 1, "all");
        let ours = shape == Shape::BuiltIn && !distinct;
        if !ours && shape != Shape::NoComma && spelling == Spelling::Bare {
            self.older_edit(open - 1, "\"position\"");
        }
        ours
    }

    /// The `(` the call's arguments stand after, past a DISTINCT or ALL.
    fn older_open_paren(&self) -> Option<usize> {
        self.needle_first.as_ref()?;
        let last = self.pos - 1;
        Some(if self.older_written(last, "(") {
            last
        } else {
            last - 1
        })
    }

    fn older_written(&self, i: usize, word: &str) -> bool {
        (self.needle_first.as_ref()).is_some_and(|n| n.written(i).eq_ignore_ascii_case(word))
    }

    fn older_edit(&mut self, i: usize, new: impl Into<String>) {
        if let Some(n) = self.needle_first.as_mut() {
            n.edit(i, new);
        }
    }

    /// The rest of a call [`Parser::at_older_position`] recognised, from its
    /// comma on, `opened` the token its first argument came after.
    #[inline(never)]
    pub(super) fn finish_older_position(
        &mut self,
        spelling: Spelling,
        opened: usize,
        needle: Expr,
    ) -> Result<Expr, ParseError> {
        let comma = self.pos;
        self.advance();
        let haystack = self.parse_expr(0)?;
        let close = self.pos;
        self.close_sql_call("POSITION")?;
        // that release dropped the words where no OVER came after them
        if self.null_treatment_at(self.pos) {
            for _ in 0..2 {
                self.older_edit(self.pos, "");
                self.advance();
            }
        }
        let open = if self.older_written(opened, "(") {
            opened
        } else {
            opened - 1
        };
        let first = if spelling == Spelling::Qualified {
            self.older_edit(open - 1, "");
            self.older_edit(open - 2, "");
            open - 3
        } else {
            open - 1
        };
        self.older_edit(first, "POSITION");
        self.older_edit(comma, ") IN (");
        self.older_edit(close, "))");
        if let Some(n) = self.needle_first.as_mut() {
            let opening = format!("{}(", n.written(opened));
            n.edit(opened, opening);
            let at = n.src_at(first).start;
            n.expr_calls.insert(at, 1);
        }
        Ok(sql_call("position", alloc::vec![haystack, needle]))
    }

    /// Whether the call that starts at token `first` was read as the built-in.
    pub(super) fn read_as_older_position(&self, first: usize) -> bool {
        (self.needle_first.as_ref())
            .is_some_and(|n| n.expr_calls.contains_key(&n.src_at(first).start))
    }

    /// Token `i` names a function called in FROM.
    pub(super) fn note_older_from_call(&mut self, i: usize, name: &str) {
        if name != "position" {
            return;
        }
        let after_dot = i.checked_sub(1).is_some_and(|d| self.older_written(d, "."));
        let bare = !after_dot && self.older_written(i, "position");
        if let Some(n) = self.needle_first.as_mut() {
            let at = n.src_at(i).start;
            n.from_calls.insert(at, 1);
            if bare {
                n.edit(i, "\"position\"");
            }
        }
    }

    /// The body of a routine as its node keeps it, a PL/pgSQL one parsed;
    /// one that parser does not take is kept as text and refused when the
    /// routine runs. `at` is the token of the literal that holds it.
    pub(super) fn routine_body(
        &mut self,
        (name, language): (&str, &str),
        (body, form): (String, BodyForm),
        at: usize,
    ) -> FunctionBody {
        let plpgsql = language.eq_ignore_ascii_case("plpgsql");
        let body = if form == BodyForm::Text && (plpgsql || language.eq_ignore_ascii_case("sql")) {
            self.older_body((name, plpgsql), body, at)
        } else {
            body
        };
        match plpgsql.then(|| self.plpgsql_body(&body)) {
            Some(Ok(block)) => FunctionBody::PlPgSql { block, src: body },
            _ => FunctionBody::Raw(body),
        }
    }

    /// `body`, the content of the literal at token `at`, as both readings
    /// agree on it, the literal rewritten to hold that.
    pub(super) fn older_body(
        &mut self,
        (name, plpgsql): (&str, bool),
        body: String,
        at: usize,
    ) -> String {
        let Some(n) = self.needle_first.as_mut() else {
            return body;
        };
        let respelled = if plpgsql {
            older_text::plpgsql_body(&body)
        } else {
            older_text::sql_body(&body)
        };
        match respelled {
            Respelled::Unparsed | Respelled::Unchanged => body,
            Respelled::Unverified { .. } => {
                n.unverified = Some(String::from(name));
                body
            }
            Respelled::Text {
                text,
                expr_calls,
                from_calls,
            } => {
                let literal = literal_of(n.written(at), &text);
                let start = n.src_at(at).start;
                n.edit(at, literal);
                n.expr_calls.insert(start, expr_calls);
                n.from_calls.insert(start, from_calls);
                text
            }
        }
    }
}

/// A literal that holds `content`, written as `was` is where one literal
/// in quotes or dollar quotes, and as one `E'…'` otherwise. It stands on as
/// many lines as `was`, so what follows it stays on its line.
fn literal_of(was: &str, content: &str) -> String {
    let mut out = if let Some(rest) = was.strip_prefix('$') {
        let tag = rest.find('$').map_or(was, |end| &was[..end + 2]);
        format!("{tag}{content}{tag}")
    } else if one_quoted(was) {
        format!("'{}'", content.replace('\'', "''"))
    } else {
        escaped(content)
    };
    let lines = |s: &str| s.matches('\n').count();
    for _ in lines(&out)..lines(was) {
        out.push('\n');
    }
    out
}

/// Whether `s` is one `'…'`, not pieces joined over a newline.
fn one_quoted(s: &str) -> bool {
    s.strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
        .is_some_and(|inside| !inside.replace("''", "").contains('\''))
}

fn escaped(content: &str) -> String {
    let mut out = String::from("E'");
    for c in content.chars() {
        match c {
            '\'' => out.push_str("''"),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if c.is_ascii_control() => out.push_str(&format!("\\{:03o}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}
