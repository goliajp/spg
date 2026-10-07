//! Why a text is not JSON, in PostgreSQL's words: the primary message, a
//! DETAIL naming what was wrong and a CONTEXT showing the input up to that
//! point. Run only once a parse has failed, over the same text.

use alloc::format;
use alloc::string::String;

mod lexer;
use lexer::{Fault, Lexer, Tok, fault};

struct Parser<'a> {
    lex: Lexer<'a>,
}

impl Parser<'_> {
    /// A token the grammar did not want here: the input ended, or a token
    /// that is not what `want` names.
    fn unexpected(&self, t: &Tok, start: usize, end: usize, want: &str) -> Fault {
        match t {
            Tok::End => fault(String::from("The input string ended unexpectedly."), end),
            _ => {
                let found = &self.lex.s[start..end];
                fault(format!("Expected {want}, but found \"{found}\"."), end)
            }
        }
    }

    fn value(&mut self) -> Result<(), Fault> {
        let (t, start, end) = self.lex.next()?;
        self.value_from(t, start, end)
    }

    fn value_from(&mut self, t: Tok, start: usize, end: usize) -> Result<(), Fault> {
        match t {
            Tok::Str | Tok::Scalar => Ok(()),
            Tok::Punct(b'{') => self.object(),
            Tok::Punct(b'[') => self.array(),
            t => Err(self.unexpected(&t, start, end, "JSON value")),
        }
    }

    fn object(&mut self) -> Result<(), Fault> {
        let (mut t, mut start, mut end) = self.lex.next()?;
        if matches!(t, Tok::Punct(b'}')) {
            return Ok(());
        }
        let mut want_key = "string or \"}\"";
        loop {
            if !matches!(t, Tok::Str) {
                return Err(self.unexpected(&t, start, end, want_key));
            }
            let (c, cs, ce) = self.lex.next()?;
            if !matches!(c, Tok::Punct(b':')) {
                return Err(self.unexpected(&c, cs, ce, "\":\""));
            }
            self.value()?;
            let (n, ns, ne) = self.lex.next()?;
            match n {
                Tok::Punct(b'}') => return Ok(()),
                Tok::Punct(b',') => {}
                n => return Err(self.unexpected(&n, ns, ne, "\",\" or \"}\"")),
            }
            want_key = "string";
            (t, start, end) = self.lex.next()?;
        }
    }

    fn array(&mut self) -> Result<(), Fault> {
        let (t, start, end) = self.lex.next()?;
        if matches!(t, Tok::Punct(b']')) {
            return Ok(());
        }
        self.value_from(t, start, end)?;
        loop {
            let (n, ns, ne) = self.lex.next()?;
            match n {
                Tok::Punct(b']') => return Ok(()),
                Tok::Punct(b',') => self.value()?,
                n => return Err(self.unexpected(&n, ns, ne, "\",\" or \"]\"")),
            }
        }
    }
}

/// The CONTEXT line: the input's line holding byte `end`, up to it, cut to
/// its last 49 bytes when longer than 52, with `...` where text goes on.
fn context(s: &str, end: usize) -> String {
    let line = 1 + s[..end].matches('\n').count();
    let mut from = s[..end].rfind('\n').map_or(0, |n| n + 1);
    let mut head = "";
    if end - from > 52 {
        from = end - 49;
        while !s.is_char_boundary(from) {
            from += 1;
        }
        head = "...";
    }
    let tail = if s.as_bytes().get(end).is_some_and(|&b| b != b'\n') {
        "..."
    } else {
        ""
    };
    format!("JSON data, line {line}: {head}{}{tail}", &s[from..end])
}

/// The full message for `s`, which a JSON parse refused: primary text,
/// DETAIL and CONTEXT, as PostgreSQL words them. `jsonb` also refuses
/// `\u0000`. None when this reading finds nothing wrong.
pub fn explain(s: &str, jsonb: bool) -> Option<String> {
    let mut p = Parser {
        lex: Lexer { s, pos: 0, jsonb },
    };
    let found = p.value().and_then(|()| match p.lex.next()? {
        (Tok::End, ..) => Ok(()),
        (t, start, end) => Err(p.unexpected(&t, start, end, "end of input")),
    });
    let f = found.err()?;
    let primary = if f.nul {
        "unsupported Unicode escape sequence"
    } else {
        "invalid input syntax for type json"
    };
    Some(format!(
        "{primary}\nDETAIL:  {}\nCONTEXT:  {}",
        f.detail,
        context(s, f.end)
    ))
}
