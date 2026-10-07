//! The tokens of a JSON text, and what is wrong with one that is not.

use alloc::format;
use alloc::string::String;

/// What went wrong, and the byte the CONTEXT shows the input up to.
pub(super) struct Fault {
    pub(super) detail: String,
    pub(super) end: usize,
    /// `\u0000` in jsonb, which has its own SQLSTATE and message.
    pub(super) nul: bool,
}

pub(super) enum Tok {
    Punct(u8),
    Str,
    Scalar,
    End,
}

pub(super) struct Lexer<'a> {
    pub(super) s: &'a str,
    pub(super) pos: usize,
    pub(super) jsonb: bool,
}

fn word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

pub(super) fn fault(detail: String, end: usize) -> Fault {
    Fault {
        detail,
        end,
        nul: false,
    }
}

impl<'a> Lexer<'a> {
    fn bytes(&self) -> &'a [u8] {
        self.s.as_bytes()
    }

    /// The next token and the byte it ends at.
    pub(super) fn next(&mut self) -> Result<(Tok, usize, usize), Fault> {
        let b = self.bytes();
        while self.pos < b.len() && matches!(b[self.pos], b' ' | b'\t' | b'\n' | b'\r') {
            self.pos += 1;
        }
        let start = self.pos;
        let Some(&c) = b.get(start) else {
            return Ok((Tok::End, start, start));
        };
        if matches!(c, b'{' | b'}' | b'[' | b']' | b',' | b':') {
            self.pos += 1;
            return Ok((Tok::Punct(c), start, self.pos));
        }
        if c == b'"' {
            return self.string(start);
        }
        let end = if c == b'-' || c.is_ascii_digit() {
            let (end, ok) = self.number(start);
            let run = self.word_end(end);
            if ok && run == end {
                self.pos = end;
                return Ok((Tok::Scalar, start, end));
            }
            run
        } else if word_byte(c) {
            let end = self.word_end(start);
            if matches!(&self.s[start..end], "true" | "false" | "null") {
                self.pos = end;
                return Ok((Tok::Scalar, start, end));
            }
            end
        } else {
            start + self.s[start..].chars().next().map_or(1, char::len_utf8)
        };
        Err(fault(
            format!("Token \"{}\" is invalid.", &self.s[start..end]),
            end,
        ))
    }

    fn word_end(&self, mut at: usize) -> usize {
        while self.bytes().get(at).is_some_and(|&b| word_byte(b)) {
            at += 1;
        }
        at
    }

    /// Where a number starting at `start` ends, and whether it is one.
    fn number(&self, start: usize) -> (usize, bool) {
        let b = self.bytes();
        let digits = |mut at: usize| {
            let from = at;
            while b.get(at).is_some_and(u8::is_ascii_digit) {
                at += 1;
            }
            (at, at > from)
        };
        let mut at = start + usize::from(b[start] == b'-');
        match b.get(at) {
            Some(b'0') => at += 1,
            Some(d) if d.is_ascii_digit() => at = digits(at).0,
            _ => return (at, false),
        }
        if b.get(at) == Some(&b'.') {
            let (next, any) = digits(at + 1);
            if !any {
                return (next, false);
            }
            at = next;
        }
        if matches!(b.get(at), Some(b'e' | b'E')) {
            at += 1;
            if matches!(b.get(at), Some(b'+' | b'-')) {
                at += 1;
            }
            let (next, any) = digits(at);
            if !any {
                return (next, false);
            }
            at = next;
        }
        (at, true)
    }

    fn string(&mut self, start: usize) -> Result<(Tok, usize, usize), Fault> {
        let b = self.bytes();
        let mut at = start + 1;
        let mut high = false;
        let low_needed = |end| {
            fault(
                String::from("Unicode low surrogate must follow a high surrogate."),
                end,
            )
        };
        loop {
            let Some(&c) = b.get(at) else {
                let text = &self.s[start..];
                return Err(fault(format!("Token \"{text}\" is invalid."), b.len()));
            };
            match c {
                b'"' if high && self.jsonb => return Err(low_needed(at + 1)),
                b'"' => {
                    self.pos = at + 1;
                    return Ok((Tok::Str, start, at + 1));
                }
                c if c < 0x20 => {
                    return Err(fault(
                        format!("Character with value 0x{c:02x} must be escaped."),
                        at,
                    ));
                }
                b'\\' => {
                    let Some(&e) = b.get(at + 1) else {
                        let text = &self.s[start..];
                        return Err(fault(format!("Token \"{text}\" is invalid."), b.len()));
                    };
                    if e == b'u' {
                        let mut code = 0u32;
                        for k in 0..4 {
                            let Some(h) =
                                b.get(at + 2 + k).and_then(|&h| char::from(h).to_digit(16))
                            else {
                                let bad = (at + 3 + k).min(b.len());
                                return Err(fault(
                                    String::from(
                                        "\"\\u\" must be followed by four hexadecimal digits.",
                                    ),
                                    bad,
                                ));
                            };
                            code = code * 16 + h;
                        }
                        at += 6;
                        // only jsonb converts the text, and checks it
                        if !self.jsonb {
                            continue;
                        }
                        match code {
                            0xD800..=0xDBFF if high => {
                                return Err(fault(
                                    String::from(
                                        "Unicode high surrogate must not follow a high surrogate.",
                                    ),
                                    at,
                                ));
                            }
                            0xD800..=0xDBFF => high = true,
                            0xDC00..=0xDFFF if high => high = false,
                            _ if high => return Err(low_needed(at)),
                            0xDC00..=0xDFFF => return Err(low_needed(at)),
                            0 if self.jsonb => {
                                return Err(Fault {
                                    detail: String::from("\\u0000 cannot be converted to text."),
                                    end: at,
                                    nul: true,
                                });
                            }
                            _ => {}
                        }
                        continue;
                    }
                    if high && self.jsonb {
                        return Err(low_needed(at + 1));
                    }
                    let esc_end =
                        at + 1 + self.s[at + 1..].chars().next().map_or(1, char::len_utf8);
                    if !matches!(e, b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') {
                        return Err(fault(
                            format!("Escape sequence \"{}\" is invalid.", &self.s[at..esc_end]),
                            esc_end,
                        ));
                    }
                    at = esc_end;
                }
                _ if high && self.jsonb => return Err(low_needed(at + 1)),
                _ => at += 1,
            }
        }
    }
}
