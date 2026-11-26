//! A tsvector's text form, read as PostgreSQL 18.6 reads it: words apart
//! by white space, a word quoted (`''` a quote inside) or bare, a backslash
//! taking the next character as it is, and after a `:` the word's
//! positions, each 1 to 16383 (a larger one is 16383) with at most one
//! weight letter, of either case (`*` is `A`), digits after it ignored.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{TsLexeme, TsPos};

use crate::eval::EvalError;

/// PG keeps no word this many bytes long or longer, and this many positions of one.
const MAX_WORD: usize = 2047;
const MAX_POSITIONS: usize = 256;

/// White space as C's `isspace` has it.
fn space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r')
}

/// A refusal of the text, its SQLSTATE 42601 given by its message.
fn refused(detail: String) -> EvalError {
    EvalError::TypeMismatch { detail }
}

/// Whether `msg` is such a refusal.
pub(crate) fn refused_text(msg: &str) -> bool {
    [
        "syntax error in tsvector",
        "wrong position info in tsvector",
        "there is no escaped character",
    ]
    .iter()
    .any(|m| msg.contains(m))
}

struct Reader<'a> {
    text: &'a str,
    chars: core::iter::Peekable<core::str::Chars<'a>>,
}

impl Reader<'_> {
    fn syntax(&self) -> EvalError {
        refused(alloc::format!(
            "syntax error in tsvector: \"{}\"",
            self.text
        ))
    }

    /// The character after a backslash.
    fn escaped(&mut self) -> Result<char, EvalError> {
        self.chars.next().ok_or_else(|| {
            refused(alloc::format!(
                "there is no escaped character: \"{}\"",
                self.text
            ))
        })
    }

    /// The next word, or `None` at the end of the text.
    fn word(&mut self) -> Result<Option<(String, bool)>, EvalError> {
        while self.chars.next_if(|&c| space(c)).is_some() {}
        let Some(first) = self.chars.next() else {
            return Ok(None);
        };
        let mut word = String::new();
        if first == '\'' {
            loop {
                match self.chars.next() {
                    None => return Err(self.syntax()),
                    Some('\'') if self.chars.next_if_eq(&'\'').is_some() => word.push('\''),
                    Some('\'') => break,
                    Some('\\') => word.push(self.escaped()?),
                    Some(c) => word.push(c),
                }
            }
            if word.is_empty() {
                return Err(self.syntax());
            }
            return Ok(Some((word, self.chars.next_if_eq(&':').is_some())));
        }
        // a bare word's first character is its own, a `:` too
        word.push(if first == '\\' {
            self.escaped()?
        } else {
            first
        });
        let mut next = self.chars.next();
        loop {
            match next {
                None => break,
                Some(c) if space(c) => break,
                Some(':') => return Ok(Some((word, true))),
                Some('\\') => word.push(self.escaped()?),
                Some(c) => word.push(c),
            }
            next = self.chars.next();
        }
        Ok(Some((word, false)))
    }

    /// The positions after a word's `:`.
    fn positions(&mut self) -> Result<Vec<TsPos>, EvalError> {
        let mut out = Vec::new();
        loop {
            let mut digits = 0u32;
            while let Some(d) = self.chars.next_if(char::is_ascii_digit) {
                digits += 1;
                let d = d.to_digit(10).expect("a digit");
                if digits == 1 {
                    out.push(TsPos { pos: 0, weight: 0 });
                }
                let p: &mut TsPos = out.last_mut().expect("pushed");
                p.pos = (u32::from(p.pos) * 10 + d).min(16383) as u16;
            }
            if digits == 0 {
                return Err(self.syntax());
            }
            let p = out.last_mut().expect("pushed");
            if p.pos == 0 {
                return Err(refused(alloc::format!(
                    "wrong position info in tsvector: \"{}\"",
                    self.text
                )));
            }
            loop {
                match self.chars.peek().copied() {
                    Some(',') => {
                        self.chars.next();
                        break;
                    }
                    None => return Ok(out),
                    Some(c) if space(c) => return Ok(out),
                    Some(c) if c.is_ascii_digit() => {
                        self.chars.next();
                    }
                    Some(c) => {
                        let weight = match c.to_ascii_uppercase() {
                            'A' | '*' => 3,
                            'B' => 2,
                            'C' => 1,
                            'D' => 0,
                            _ => return Err(self.syntax()),
                        };
                        // a weight once set is not set again
                        if p.weight != 0 {
                            return Err(self.syntax());
                        }
                        p.weight = weight;
                        self.chars.next();
                    }
                }
            }
        }
    }
}

/// The lexemes `text` writes, sorted by word, a repeated one's positions
/// merged and the lowest 256 of them kept.
pub(crate) fn read(text: &str) -> Result<Vec<TsLexeme>, EvalError> {
    let mut reader = Reader {
        text,
        chars: text.chars().peekable(),
    };
    let mut out: Vec<TsLexeme> = Vec::new();
    while let Some((word, positioned)) = reader.word()? {
        if word.len() >= MAX_WORD {
            return Err(EvalError::Raised {
                sqlstate: "54000".into(),
                message: alloc::format!(
                    "word is too long ({} bytes, max {} bytes)",
                    word.len(),
                    MAX_WORD - 1
                ),
            });
        }
        let positions = if positioned {
            reader.positions()?
        } else {
            Vec::new()
        };
        match out.binary_search_by(|l| l.word.as_str().cmp(&word)) {
            Ok(i) => out[i].positions.extend(positions),
            Err(i) => out.insert(i, TsLexeme { word, positions }),
        }
    }
    for l in &mut out {
        crate::fts::tidy_positions(&mut l.positions);
        l.positions.truncate(MAX_POSITIONS);
    }
    Ok(out)
}
