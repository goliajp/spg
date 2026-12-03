//! Why the text of an array of several dimensions is no array, read left
//! to right as PostgreSQL 18.6 reads it.

use alloc::vec::Vec;

use super::array_text::{Malformed, space};

struct Reader<'a> {
    chars: core::iter::Peekable<core::str::Chars<'a>>,
    delim: char,
    /// the length of each dimension, outermost first, once one is read whole
    lens: Vec<Option<usize>>,
    /// how deep the elements stand, once one is read
    leaves: Option<usize>,
}

/// The first thing wrong with `text`, which opens a nested list.
pub(super) fn why(text: &str, delim: u8) -> Malformed {
    let mut r = Reader {
        chars: text.chars().peekable(),
        delim: char::from(delim),
        lens: Vec::new(),
        leaves: None,
    };
    r.spaces();
    r.chars.next();
    match r.list(0) {
        Err(why) => why,
        Ok(()) if r.chars.any(|c| !space(c)) => Malformed::Junk,
        Ok(()) => Malformed::Nested,
    }
}

impl Reader<'_> {
    fn spaces(&mut self) {
        while self.chars.next_if(|&c| space(c)).is_some() {}
    }

    /// The rest of a list `depth` deep, its opening brace read.
    fn list(&mut self, depth: usize) -> Result<(), Malformed> {
        if self.lens.len() == depth {
            self.lens.push(None);
        }
        let mut n = 0;
        self.spaces();
        while n > 0 || self.chars.peek() != Some(&'}') {
            self.spaces();
            match self.chars.peek() {
                None => return Err(Malformed::End),
                Some('}') => return Err(Malformed::Close),
                Some(&c) if c == self.delim => return Err(Malformed::Delimiter),
                Some('{') => {
                    if self.leaves.is_some_and(|l| l <= depth) {
                        return Err(Malformed::Nested);
                    }
                    if depth + 1 == crate::array_shape::MAX_DIMS {
                        return Err(Malformed::Deep);
                    }
                    self.chars.next();
                    self.list(depth + 1)?;
                }
                Some(_) => {
                    if *self.leaves.get_or_insert(depth) != depth {
                        return Err(Malformed::Nested);
                    }
                    self.element()?;
                }
            }
            n += 1;
            self.spaces();
            match self.chars.peek() {
                None => return Err(Malformed::End),
                Some('}') => break,
                Some('{') => return Err(Malformed::Open),
                Some(&c) if c == self.delim => {
                    self.chars.next();
                }
                Some(_) => return Err(Malformed::Quoted),
            }
        }
        self.chars.next();
        if *self.lens[depth].get_or_insert(n) != n {
            return Err(Malformed::Nested);
        }
        Ok(())
    }

    fn element(&mut self) -> Result<(), Malformed> {
        let quoted = self.chars.next_if_eq(&'"').is_some();
        loop {
            match self.chars.peek() {
                None => return Err(Malformed::End),
                Some('"') if quoted => {
                    self.chars.next();
                    return Ok(());
                }
                Some('"') => return Err(Malformed::Quoted),
                Some('{') if !quoted => return Err(Malformed::Open),
                Some(&c) if !quoted && (c == '}' || c == self.delim) => return Ok(()),
                Some('\\') => {
                    self.chars.next();
                    self.chars.next();
                }
                Some(_) => {
                    self.chars.next();
                }
            }
        }
    }
}
