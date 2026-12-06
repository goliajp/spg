//! Match boundaries used by MySQL regular expressions.

use super::ReNode;

#[derive(Clone, Copy, Debug)]
pub(in crate::eval::regexp) struct Anchors {
    pub(super) multiline: bool,
    pub(super) unix_lines: bool,
}

impl Anchors {
    pub(in crate::eval::regexp) fn start(self) -> ReNode {
        if self.multiline {
            ReNode::MysqlLineStart {
                unix_lines: self.unix_lines,
            }
        } else {
            ReNode::Start
        }
    }

    pub(in crate::eval::regexp) fn end(self) -> ReNode {
        match (self.multiline, self.unix_lines) {
            (true, true) => ReNode::LineEnd,
            (true, false) => ReNode::MysqlEnd(End::Multiline),
            (false, unix_lines) => ReNode::MysqlEnd(End::FinalLine { unix_lines }),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(in crate::eval::regexp) enum End {
    Multiline,
    FinalLine { unix_lines: bool },
}

impl End {
    pub(in crate::eval::regexp) fn matches(self, s: &[char], pos: usize) -> bool {
        match self {
            Self::Multiline => line_end(s, pos),
            Self::FinalLine { unix_lines } => final_line_end(s, pos, unix_lines),
        }
    }
}

pub(super) const LINE_TERMINATORS: &[char] = &[
    '\n', '\u{b}', '\u{c}', '\r', '\u{85}', '\u{2028}', '\u{2029}',
];

// CRLF is one line terminator and a final terminator does not start a line
pub(in crate::eval::regexp) fn line_start(s: &[char], pos: usize, unix_lines: bool) -> bool {
    pos == 0
        || (pos < s.len()
            && (s[pos - 1] == '\n'
                || (!unix_lines
                    && LINE_TERMINATORS.contains(&s[pos - 1])
                    && !(s[pos - 1] == '\r' && s[pos] == '\n'))))
}

fn line_end(s: &[char], pos: usize) -> bool {
    pos == s.len()
        || (LINE_TERMINATORS.contains(&s[pos])
            && !(pos > 0 && s[pos - 1] == '\r' && s[pos] == '\n'))
}

fn final_line_end(s: &[char], pos: usize, unix_lines: bool) -> bool {
    match &s[pos..] {
        [] => true,
        ['\n'] if unix_lines => true,
        ['\r', '\n'] if !unix_lines => true,
        [_] if !unix_lines => line_end(s, pos),
        _ => false,
    }
}
