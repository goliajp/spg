//! MySQL's bracket expressions, as 9.7.4 reads them. A `[` opens a set
//! joined to the enclosing one: `[a[bc]]` is `[abc]`, `[[^ab]x]`
//! everything but `a` and `b`. `&&` and `--` intersect with and take away
//! the members up to the next such operator, left to right:
//! `[a-z&&[aeiou]--e]` is `[aiou]`. Between two sets a single `&` or `-`
//! does the same and binds tighter: `[[a-c]-[b]b]` is `[abc]`.

use alloc::string::String;
use alloc::vec::Vec;
use core::cmp::Ordering;

use super::super::flags::Groups;
use super::super::{ClassMember, EvalError, ReNode, posix_class_members, shortcut_members};
use super::{LINE_TERMINATORS, escape, quantifier_without_operand};

/// Groups and bracket expressions nested deeper than this are refused.
pub(in crate::eval::regexp) const NESTING_LIMIT: u32 = 99;

/// How a set joins the result of those before it.
#[derive(Debug, Clone, Copy, Default)]
pub(in crate::eval::regexp) enum Op {
    #[default]
    Or,
    And,
    Minus,
}

/// Sets and the operators joining them, applied in order to the empty set.
pub(in crate::eval::regexp) type Steps = Vec<(Op, Vec<ClassMember>)>;

/// What a bracket expression has read so far.
#[derive(Default)]
struct Reader {
    /// the operands before the last `&&` or `--`
    operands: Steps,
    /// that operator
    op: Op,
    /// the sets a single `&` or `-` joins in the operand being read
    steps: Steps,
    /// the members since
    members: Vec<ClassMember>,
    /// a single `&` or `-` was just read before a set
    join: Option<Op>,
    /// the last member is a set
    after_set: bool,
    /// a sign now belongs to the last set of `steps`: `[[a-c]-[b]-]` takes
    /// away `b` and `-`
    sign_joins: bool,
}

impl Reader {
    fn add(&mut self, member: ClassMember) {
        self.members.push(member);
        self.after_set = false;
        self.sign_joins = false;
    }

    fn add_set(&mut self, set: ClassMember) {
        self.sign_joins = self.join.is_some();
        self.after_set = true;
        let Some(op) = self.join.take() else {
            self.members.push(set);
            return;
        };
        self.flush();
        self.steps.push((op, alloc::vec![set]));
    }

    /// A `&` or `-` that is no operator, or the range a `&` starts.
    fn add_sign(&mut self, member: ClassMember) {
        self.after_set = false;
        match self.steps.last_mut() {
            Some((_, set)) if self.sign_joins => set.push(member),
            _ => self.members.push(member),
        }
    }

    fn flush(&mut self) {
        if !self.members.is_empty() {
            self.steps
                .push((Op::Or, core::mem::take(&mut self.members)));
        }
    }

    fn operand_is_empty(&self) -> bool {
        self.members.is_empty() && self.steps.is_empty()
    }

    /// End the operand being read; an empty one is a syntax error after
    /// `prefix`.
    fn end_operand(&mut self, prefix: &[char]) -> Result<Vec<ClassMember>, EvalError> {
        if self.operand_is_empty() {
            return Err(quantifier_without_operand(prefix));
        }
        if self.steps.is_empty() {
            return Ok(core::mem::take(&mut self.members));
        }
        self.flush();
        Ok(alloc::vec![ClassMember::Steps(core::mem::take(
            &mut self.steps
        ))])
    }

    fn operator(&mut self, op: Op, prefix: &[char]) -> Result<(), EvalError> {
        let operand = self.end_operand(prefix)?;
        self.operands.push((self.op, operand));
        self.op = op;
        self.after_set = false;
        self.sign_joins = false;
        Ok(())
    }

    fn close(mut self, prefix: &[char]) -> Result<Vec<ClassMember>, EvalError> {
        if self.operands.is_empty() {
            return self.end_operand(prefix);
        }
        self.operator(Op::Or, prefix)?;
        Ok(alloc::vec![ClassMember::Steps(self.operands)])
    }
}

/// Parse the bracket expression at `chars[*p]`; `depth` counts the groups
/// and sets it stands in, itself included.
pub(in crate::eval::regexp) fn parse(
    chars: &[char],
    p: &mut usize,
    depth: u32,
    groups: &mut Groups,
) -> Result<ReNode, EvalError> {
    if depth > NESTING_LIMIT {
        return Err(invalid("regular expression is too complex"));
    }
    *p += 1;
    let negated = chars.get(*p) == Some(&'^');
    if negated {
        *p += 1;
    }
    let mut read = Reader::default();
    // a `]` in the first place is a member
    if chars.get(*p) == Some(&']') {
        literal(chars, p, &mut read, groups)?;
    }
    while let Some(&c) = chars.get(*p) {
        let next = chars.get(*p + 1).copied();
        let op = if c == '&' { Op::And } else { Op::Minus };
        match (c, next) {
            (']', _) => {
                let members = read.close(&chars[..*p])?;
                *p += 1;
                return Ok(ReNode::Class { members, negated });
            }
            ('[', _) => read.add_set(set(chars, p, depth, groups)?),
            // right after an operator its signs are members
            ('&', Some('&')) | ('-', Some('-'))
                if !read.operand_is_empty() || read.operands.is_empty() =>
            {
                read.operator(op, &chars[..=*p])?;
                *p += 2;
            }
            ('&' | '-', Some('[')) if read.after_set => {
                read.join = Some(op);
                *p += 1;
            }
            // and `--b` a range
            ('-', Some('-')) => literal(chars, p, &mut read, groups)?,
            ('&' | '-', _) => {
                read.add_sign(ClassMember::Single(c));
                *p += 1;
                // `&-z` is the sign and a range from the last literal of
                // any bracket expression before it
                if c == '&'
                    && let Some(end) = range_end(chars, p)?
                {
                    let start = groups
                        .set_literal
                        .ok_or_else(|| invalid("invalid character range"))?;
                    read.add_sign(range(start, end)?);
                }
            }
            ('\\', Some(esc @ ('d' | 'w' | 's'))) => {
                read.add(ClassMember::InSet(shortcut_members(esc)));
                *p += 2;
            }
            ('\\', Some('v')) => {
                let vertical = LINE_TERMINATORS.iter().copied();
                read.add(ClassMember::InSet(
                    vertical.map(ClassMember::Single).collect(),
                ));
                *p += 2;
            }
            ('\\', Some(esc @ ('D' | 'W' | 'S'))) => {
                read.add(ClassMember::NotInSet(shortcut_members(esc)));
                *p += 2;
            }
            _ => literal(chars, p, &mut read, groups)?,
        }
    }
    Err(invalid("brackets [] not balanced"))
}

/// The set at `chars[*p]` inside another: `[:name:]`, `[:^name:]`, or a
/// bracket expression.
fn set(
    chars: &[char],
    p: &mut usize,
    depth: u32,
    groups: &mut Groups,
) -> Result<ClassMember, EvalError> {
    let (members, negated) = if let Some((name, negated)) = class_name(&chars[*p + 1..]) {
        *p += name.len() + usize::from(negated) + 4;
        // case, spaces, `-` and `_` do not tell names apart
        let name: String = name
            .iter()
            .filter(|c| !matches!(c, ' ' | '-' | '_'))
            .map(char::to_ascii_lowercase)
            .collect();
        (posix_class_members(&name)?, negated)
    } else {
        let ReNode::Class { members, negated } = parse(chars, p, depth + 1, groups)? else {
            unreachable!("a bracket expression parses to a class")
        };
        (members, negated)
    };
    Ok(if negated {
        ClassMember::NotInSet(members)
    } else {
        ClassMember::InSet(members)
    })
}

/// The name, and whether its complement is meant, when `rest`, what
/// follows a `[`, is `:name:]` or `:^name:]`; `[:a]`, `[::]` and `[:^:]`
/// are sets.
fn class_name(rest: &[char]) -> Option<(&[char], bool)> {
    let name = rest.strip_prefix(&[':'])?;
    let (name, negated) = match name.strip_prefix(&['^']) {
        Some(name) => (name, true),
        None => (name, false),
    };
    let len = name.iter().position(|&c| c == ':')?;
    (len > 0 && name.get(len + 1) == Some(&']')).then(|| (&name[..len], negated))
}

/// A character, or the range it starts.
fn literal(
    chars: &[char],
    p: &mut usize,
    read: &mut Reader,
    groups: &mut Groups,
) -> Result<(), EvalError> {
    let sign = chars[*p] == '-';
    let start = character(chars, p)?;
    if !sign {
        groups.set_literal = Some(start);
    }
    read.add(match range_end(chars, p)? {
        Some(end) => range(start, end)?,
        None => range(start, start)?,
    });
    Ok(())
}

/// The character at `*p`, which may be escaped.
fn character(chars: &[char], p: &mut usize) -> Result<u32, EvalError> {
    let c = chars[*p];
    *p += 1;
    if c == '\\' && *p < chars.len() {
        return escape::read(chars, p);
    }
    Ok(u32::from(c))
}

/// Read the `-` at `*p` and the end of its range; before a `]`, an
/// operator or a set the `-` starts none, and `\d` cannot end one.
fn range_end(chars: &[char], p: &mut usize) -> Result<Option<u32>, EvalError> {
    if chars.get(*p) != Some(&'-') || matches!(chars.get(*p + 1), None | Some(']' | '-' | '[')) {
        return Ok(None);
    }
    *p += 1;
    if chars[*p] == '\\' && matches!(chars.get(*p + 1), Some('d' | 'w' | 's' | 'D' | 'W' | 'S')) {
        return Err(quantifier_without_operand(&chars[..=*p]));
    }
    character(chars, p).map(Some)
}

/// The characters from `start` to `end`, which leave out the surrogates.
fn range(start: u32, end: u32) -> Result<ClassMember, EvalError> {
    if end < start {
        return Err(invalid("invalid character range"));
    }
    let from = char::from_u32(start).unwrap_or('\u{E000}');
    let to = char::from_u32(end).unwrap_or('\u{D7FF}');
    Ok(match from.cmp(&to) {
        Ordering::Less => ClassMember::Range(from, to),
        Ordering::Equal => ClassMember::Single(from),
        Ordering::Greater => ClassMember::InSet(Vec::new()),
    })
}

fn invalid(what: &str) -> EvalError {
    EvalError::TypeMismatch {
        detail: alloc::format!("invalid regular expression: {what}"),
    }
}
