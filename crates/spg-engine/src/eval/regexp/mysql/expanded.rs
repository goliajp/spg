//! The `x` option of a MySQL pattern: from a `(?x)` to the end of its
//! group, white space and what a `#` starts up to the end of the line stand
//! for nothing, inside bracket expressions too.

use alloc::string::String;
use alloc::vec::Vec;

use super::escape;

/// A pattern without what `x` leaves out, and for each of its characters
/// the index it has in the pattern as written.
pub(super) struct Stripped {
    pub(super) pattern: String,
    pub(super) at: Vec<usize>,
}

struct Reader<'a> {
    chars: &'a [char],
    i: usize,
    expanded: bool,
    /// the option as it was before each group still open
    outer: Vec<bool>,
    out: Stripped,
}

/// `None` when the pattern sets no options.
pub(super) fn strip(pattern: &str) -> Option<Stripped> {
    if !pattern.contains("(?") {
        return None;
    }
    let chars: Vec<char> = pattern.chars().collect();
    let mut r = Reader {
        chars: &chars,
        i: 0,
        expanded: false,
        outer: Vec::new(),
        out: Stripped {
            pattern: String::with_capacity(pattern.len()),
            at: Vec::with_capacity(chars.len()),
        },
    };
    while let Some(c) = r.next() {
        match c {
            '\\' => r.escape(),
            '[' => r.brackets(),
            '(' => r.open_paren(),
            ')' => r.expanded = r.outer.pop().unwrap_or(r.expanded),
            _ => {}
        }
    }
    r.out.at.push(chars.len());
    Some(r.out)
}

impl Reader<'_> {
    fn push(&mut self, c: char, at: usize) {
        self.out.pattern.push(c);
        self.out.at.push(at);
    }

    /// Copy the character at `i`, whatever it is.
    fn copy(&mut self) {
        if let Some(&c) = self.chars.get(self.i) {
            self.push(c, self.i);
            self.i += 1;
        }
    }

    /// The next character that stands for something, not yet copied.
    fn peek(&mut self) -> Option<char> {
        while self.expanded
            && let Some(&c) = self.chars.get(self.i)
        {
            if c == '#' {
                let rest = &self.chars[self.i..];
                self.i += rest
                    .iter()
                    .position(|c| super::LINE_TERMINATORS.contains(c))
                    .unwrap_or(rest.len());
            } else if white_space(c) {
                self.i += 1;
            } else {
                break;
            }
        }
        self.chars.get(self.i).copied()
    }

    fn next(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.copy();
        Some(c)
    }

    /// Copy what a `\` applies to. A numbered character is written as
    /// itself: the digits after the white space that ends its number are
    /// not part of it.
    fn escape(&mut self) {
        let slash = self.i - 1;
        let Some(&c) = self.chars.get(self.i) else {
            return;
        };
        if self.expanded && matches!(c, 'x' | 'u' | 'U' | '0') {
            let mut end = self.i;
            if let Some(named) = escape::read(self.chars, &mut end)
                .ok()
                .and_then(char::from_u32)
            {
                if named.is_alphanumeric() {
                    self.out.pattern.pop();
                    self.out.at.pop();
                }
                self.push(named, slash);
                self.i = end;
                return;
            }
        }
        self.copy();
        if matches!(c, 'c' | 'x' | 'u' | 'U' | '0') {
            self.copy();
        }
    }

    /// Copy a bracket expression to its `]`, the `[` already taken.
    fn brackets(&mut self) {
        let mut depth = 1;
        let mut first = true;
        while depth > 0
            && let Some(c) = self.next()
        {
            match c {
                '^' if first && self.out.pattern.ends_with("[^") => continue,
                ']' if !first => depth -= 1,
                '[' => {
                    depth += 1;
                    first = true;
                    continue;
                }
                '\\' => self.escape(),
                _ => {}
            }
            first = false;
        }
    }

    /// After a `(`: a comment, options, or a group.
    fn open_paren(&mut self) {
        let outer = self.expanded;
        if self.peek() != Some('?') {
            self.outer.push(outer);
            return;
        }
        self.copy();
        // `(?#` is a comment of its own, which ends at its `)`
        if self.chars.get(self.i) == Some(&'#') {
            while let Some(&c) = self.chars.get(self.i) {
                self.copy();
                if c == ')' {
                    return;
                }
            }
            return;
        }
        let (mut on, mut expanded) = (true, outer);
        while let Some(c) = self.peek().filter(|c| super::options::LETTERS.contains(c)) {
            match c {
                '-' => on = false,
                'x' => expanded = on,
                _ => {}
            }
            self.copy();
        }
        if self.peek() == Some(')') {
            self.copy();
        } else {
            self.outer.push(outer);
        }
        self.expanded = expanded;
    }
}

/// Unicode's Pattern_White_Space.
fn white_space(c: char) -> bool {
    matches!(
        c,
        '\t'..='\r' | ' ' | '\u{85}' | '\u{200E}' | '\u{200F}' | '\u{2028}' | '\u{2029}'
    )
}
