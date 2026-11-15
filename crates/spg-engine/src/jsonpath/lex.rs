//! Tokenizer for the SQL/JSON path language (matches PG18 lexical rules,
//! including which text a syntax error quotes).

use alloc::string::{String, ToString};

use spg_storage::bignum::BigNumeric;

pub(super) use super::token::Kw;
use super::token::{Escapes, KEYWORDS};
use super::{JpError, syntax_at};

#[derive(Debug, Clone)]
pub(super) enum Tok {
    End,
    /// an unquoted name; `kw` when it spells a keyword
    Name(String, Option<Kw>),
    Str(String),
    Var(String),
    /// numeric literal; `int` when written without a point or exponent
    Num {
        value: BigNumeric,
        int: bool,
    },
    Op(&'static str),
}

#[derive(Debug, Clone)]
pub(super) struct Token {
    pub tok: Tok,
    /// the text PG quotes in "syntax error at or near"; None means "at end"
    pub near: Option<String>,
}

const OPS: &[&str] = &[
    "==", "!=", "<>", "<=", ">=", "&&", "||", "**", "<", ">", "!", "=", "&", "|", "*", "+", "-",
    "/", "%", "(", ")", "[", "]", "{", "}", ",", ".", "?", "@", "$", "#", ":", "\\",
];

fn is_blank(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c')
}

fn is_special(c: char) -> bool {
    is_blank(c) || "?%$.[]{}()|&!=<>@#,*:-+/\\\"".contains(c)
}

fn is_other(c: char) -> bool {
    !is_special(c)
}

pub(super) struct Lexer<'a> {
    src: &'a [char],
    pos: usize,
}

impl<'a> Lexer<'a> {
    pub(super) fn new(src: &'a [char]) -> Self {
        Self { src, pos: 0 }
    }

    fn at(&self, i: usize) -> Option<char> {
        self.src.get(i).copied()
    }

    fn text(&self, a: usize, b: usize) -> String {
        self.src[a..b].iter().collect()
    }

    fn skip_blanks_and_comments(&mut self) -> Result<(), JpError> {
        loop {
            while self.at(self.pos).is_some_and(is_blank) {
                self.pos += 1;
            }
            if self.at(self.pos) == Some('/') && self.at(self.pos + 1) == Some('*') {
                let mut i = self.pos + 2;
                loop {
                    match self.at(i) {
                        None => {
                            return Err(syntax_at("unexpected end of comment", None));
                        }
                        Some('*') if self.at(i + 1) == Some('/') => break,
                        Some(_) => i += 1,
                    }
                }
                self.pos = i + 2;
                continue;
            }
            return Ok(());
        }
    }

    pub(super) fn next(&mut self) -> Result<Token, JpError> {
        self.skip_blanks_and_comments()?;
        let start = self.pos;
        let Some(c) = self.at(start) else {
            return Ok(Token {
                tok: Tok::End,
                near: None,
            });
        };
        if c == '"' {
            let s = self.quoted()?;
            return Ok(Token {
                tok: Tok::Str(s),
                near: Some("\"".into()),
            });
        }
        if c == '$' {
            return self.dollar();
        }
        if c.is_ascii_digit()
            || (c == '.' && self.at(start + 1).is_some_and(|d| d.is_ascii_digit()))
        {
            if let Some(t) = self.number()? {
                return Ok(t);
            }
        }
        if is_other(c) || c == '\\' {
            return self.name();
        }
        for op in OPS {
            let n = op.chars().count();
            if self.src[start..].iter().take(n).copied().eq(op.chars()) {
                self.pos += n;
                return Ok(Token {
                    tok: Tok::Op(op),
                    near: Some((*op).to_string()),
                });
            }
        }
        unreachable!("every character is special or other")
    }

    fn dollar(&mut self) -> Result<Token, JpError> {
        let start = self.pos;
        match self.at(start + 1) {
            Some('"') => {
                self.pos += 1;
                let s = self.quoted()?;
                Ok(Token {
                    tok: Tok::Var(s),
                    near: Some("\"".into()),
                })
            }
            Some(c) if is_other(c) || c == '\\' => {
                self.pos += 1;
                let name = self.unquoted()?;
                Ok(Token {
                    tok: Tok::Var(name),
                    near: Some(self.text(start, self.pos)),
                })
            }
            _ => {
                self.pos += 1;
                Ok(Token {
                    tok: Tok::Op("$"),
                    near: Some("$".into()),
                })
            }
        }
    }

    fn name(&mut self) -> Result<Token, JpError> {
        let name = self.unquoted()?;
        let kw = KEYWORDS.iter().find_map(|(spell, kw, lower)| {
            let hit = if *lower {
                name == *spell
            } else {
                name.eq_ignore_ascii_case(spell)
            };
            hit.then_some(*kw)
        });
        // PG quotes the blank run that ended the name, or reports "at end"
        let mut j = self.pos;
        while self.at(j).is_some_and(is_blank) {
            j += 1;
        }
        let near = (j > self.pos).then(|| self.text(self.pos, j));
        Ok(Token {
            tok: Tok::Name(name, kw),
            near,
        })
    }

    /// an unquoted name: a run of ordinary characters and backslash escapes
    fn unquoted(&mut self) -> Result<String, JpError> {
        let mut out = String::new();
        let mut esc = Escapes::default();
        loop {
            match self.at(self.pos) {
                Some('\\') => self.escape(&mut out, &mut esc)?,
                Some(c) if is_other(c) => {
                    esc.flush()?;
                    out.push(c);
                    self.pos += 1;
                }
                _ => break,
            }
        }
        esc.flush()?;
        Ok(out)
    }

    fn quoted(&mut self) -> Result<String, JpError> {
        self.pos += 1;
        let mut out = String::new();
        let mut esc = Escapes::default();
        loop {
            match self.at(self.pos) {
                None => return Err(syntax_at("unterminated quoted string", None)),
                Some('"') => {
                    esc.flush()?;
                    self.pos += 1;
                    return Ok(out);
                }
                Some('\\') => self.escape(&mut out, &mut esc)?,
                Some(c) => {
                    esc.flush()?;
                    out.push(c);
                    self.pos += 1;
                }
            }
        }
    }

    fn hex_run(&self, from: usize, max: usize) -> usize {
        let mut n = 0;
        while n < max && self.at(from + n).is_some_and(|c| c.is_ascii_hexdigit()) {
            n += 1;
        }
        n
    }

    fn hex_value(&self, from: usize, n: usize) -> u32 {
        self.src[from..from + n]
            .iter()
            .fold(0, |acc, c| acc * 16 + c.to_digit(16).unwrap_or(0))
    }

    fn escape(&mut self, out: &mut String, esc: &mut Escapes) -> Result<(), JpError> {
        let start = self.pos;
        let Some(c) = self.at(start + 1) else {
            return Err(syntax_at(
                "unexpected end after backslash",
                Some("\\".into()),
            ));
        };
        if c == 'u' {
            let (code, len) = if self.at(start + 2) == Some('{') {
                let n = self.hex_run(start + 3, 6);
                if n == 0 || self.at(start + 3 + n) != Some('}') {
                    let bad = self.text(start, start + 3 + n);
                    return Err(syntax_at("invalid Unicode escape sequence", Some(bad)));
                }
                (self.hex_value(start + 3, n), 4 + n)
            } else {
                let n = self.hex_run(start + 2, 4);
                if n < 4 {
                    let bad = self.text(start, start + 2 + n);
                    return Err(syntax_at("invalid Unicode escape sequence", Some(bad)));
                }
                (self.hex_value(start + 2, 4), 6)
            };
            self.pos += len;
            return esc.code_point(code, out);
        }
        esc.flush()?;
        if c == 'x' {
            let n = self.hex_run(start + 2, 2);
            if n < 2 {
                let bad = self.text(start, start + 2 + n);
                return Err(syntax_at(
                    "invalid hexadecimal character sequence",
                    Some(bad),
                ));
            }
            let code = self.hex_value(start + 2, 2);
            self.pos += 4;
            return esc.code_point(code, out);
        }
        out.push(match c {
            'b' => '\x08',
            'f' => '\x0c',
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'v' => '\x0b',
            other => other,
        });
        self.pos += 2;
        Ok(())
    }

    /// numeric literal at `pos`; None when the text is really a name
    fn number(&mut self) -> Result<Option<Token>, JpError> {
        let start = self.pos;
        let ident_len = {
            let mut j = start;
            while self.at(j).is_some_and(is_other) {
                j += 1;
            }
            j - start
        };
        let (len, kind) = self.scan_number(start);
        if let NumKind::RealFail = kind {
            let bad = self.text(start, start + len);
            return Err(syntax_at("invalid numeric literal", Some(bad)));
        }
        // a longer run of name characters is scanned as a name
        if ident_len > len + 1 || (ident_len > len && matches!(kind, NumKind::Radix(_))) {
            return Ok(None);
        }
        if self.at(start + len).is_some_and(is_other) {
            let bad = self.text(start, start + len + 1);
            return Err(syntax_at("trailing junk after numeric literal", Some(bad)));
        }
        let text = self.text(start, start + len);
        self.pos = start + len;
        let clean: String = text.chars().filter(|c| *c != '_').collect();
        let value = match kind {
            NumKind::Radix(r) => radix_value(&clean[2..], r),
            _ => super::num::parse_decimal(&clean).expect("scanned numeric literal"),
        };
        Ok(Some(Token {
            tok: Tok::Num {
                value,
                int: matches!(kind, NumKind::Int | NumKind::Radix(_)),
            },
            near: Some(text),
        }))
    }

    fn digits(&self, from: usize, ok: fn(char) -> bool) -> usize {
        let mut j = from;
        if !self.at(j).is_some_and(ok) {
            return 0;
        }
        j += 1;
        loop {
            if self.at(j).is_some_and(ok) {
                j += 1;
            } else if self.at(j) == Some('_') && self.at(j + 1).is_some_and(ok) {
                j += 2;
            } else {
                return j - from;
            }
        }
    }

    fn scan_number(&self, start: usize) -> (usize, NumKind) {
        let dec = |c: char| c.is_ascii_digit();
        if self.at(start) == Some('0') {
            for (letter, radix, ok) in [
                (
                    'x',
                    16,
                    (|c: char| c.is_ascii_hexdigit()) as fn(char) -> bool,
                ),
                ('o', 8, |c: char| ('0'..='7').contains(&c)),
                ('b', 2, |c: char| c == '0' || c == '1'),
            ] {
                if self
                    .at(start + 1)
                    .is_some_and(|c| c.eq_ignore_ascii_case(&letter))
                {
                    let n = self.digits(start + 2, ok);
                    if n > 0 {
                        return (2 + n, NumKind::Radix(radix));
                    }
                }
            }
        }
        // integer part: 0 alone or a nonzero-led digit run
        let int_len = if self.at(start) == Some('0') {
            1
        } else {
            self.digits(start, dec)
        };
        let mut j = start + int_len;
        let mut kind = NumKind::Int;
        if self.at(j) == Some('.') {
            // `1..a`: the first dot ends the number, the second starts an accessor
            if int_len > 0 && self.at(j + 1) == Some('.') {
                return (int_len + 1, NumKind::Decimal);
            }
            let frac = self.digits(j + 1, dec);
            if int_len == 0 && frac == 0 {
                return (0, NumKind::Int);
            }
            j += 1 + frac;
            kind = NumKind::Decimal;
        }
        if self.at(j).is_some_and(|c| c == 'e' || c == 'E') {
            let mut k = j + 1;
            let signed = matches!(self.at(k), Some('+' | '-'));
            if signed {
                k += 1;
            }
            let exp = self.digits(k, dec);
            if exp > 0 {
                return (k + exp - start, NumKind::Real);
            }
            if signed {
                return (k - start, NumKind::RealFail);
            }
        }
        (j - start, kind)
    }
}

#[derive(Clone, Copy)]
enum NumKind {
    Int,
    Decimal,
    Real,
    RealFail,
    Radix(u32),
}

fn radix_value(digits: &str, radix: u32) -> BigNumeric {
    let base = BigNumeric::from_i128(i128::from(radix), 0);
    digits.chars().fold(BigNumeric::from_i128(0, 0), |acc, c| {
        acc.mul(&base).add(&BigNumeric::from_i128(
            i128::from(c.to_digit(radix).unwrap_or(0)),
            0,
        ))
    })
}
