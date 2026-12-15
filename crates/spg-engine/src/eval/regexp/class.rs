//! Bracket expressions `[...]`.

use alloc::string::String;
use alloc::vec::Vec;

use super::{ClassMember, EvalError, Opts, ReNode, posix_class_members, shortcut_members};

/// v7.37.16 regex slice — parse a bracket expression `[...]` beginning
/// at `chars[*p] == '['`. Extends the original member/range parser with
/// the PG-ARE bracket features SQL apps rely on, all captured against
/// live PG18:
///
///   * POSIX classes `[[:alpha:]]`, `[[:digit:]]`, … (unknown name or
///     the `[:^name:]` negated form → "invalid character class", exactly
///     as PG rejects them);
///   * shortcut escapes inside the class — `[\d]`, `[\w]`, `[\s]` expand
///     inline; the complements `[\D]`, `[\W]`, `[\S]` become a
///     `NotInSet` member; char escapes `[\t]`, `[\n]`, `[\\]`, `[\]]`, …
///     fold to a literal;
///   * a `]` in the first member position is a literal `]` (`[]a]`,
///     `[^]a]`), matching POSIX/PG.
///
/// A leading `]` is the only member-position special case; `-` range and
/// trailing/leading-`-` handling is unchanged from the original parser.
pub(super) fn re_parse_class(chars: &[char], p: &mut usize, o: Opts) -> Result<ReNode, EvalError> {
    debug_assert_eq!(chars.get(*p), Some(&'['));
    *p += 1;
    let mut negated = false;
    if *p < chars.len() && chars[*p] == '^' {
        negated = true;
        *p += 1;
    }
    let mut members: Vec<ClassMember> = Vec::new();
    let mut first = true;
    while *p < chars.len() {
        let c = chars[*p];
        // `]` closes the class — except in the first member position,
        // where POSIX/PG treat it as a literal `]`.
        if c == ']' && !first {
            *p += 1; // consume closing ]
            // under `n` / `p` a negated bracket never matches a newline;
            // the `\D` `\W` `\S` shortcuts still do
            if negated && o.nl_stop {
                members.push(ClassMember::Single('\n'));
            }
            return Ok(ReNode::Class { members, negated });
        }
        first = false;

        // POSIX class `[:name:]` — requires a literal `[` (inside the
        // outer bracket) immediately followed by `:`.
        if c == '[' && chars.get(*p + 1) == Some(&':') {
            let mut q = *p + 2;
            let name_start = q;
            while q < chars.len() && chars[q] != ':' {
                q += 1;
            }
            // Must close with `:]`. A missing `:]`, or a `[:^name:]`
            // (which scans a name of "^name" → unknown), is rejected as
            // an invalid character class — the same error PG raises.
            if q + 1 >= chars.len() || chars[q + 1] != ']' {
                return Err(EvalError::TypeMismatch {
                    detail: "invalid regular expression: invalid character class".into(),
                });
            }
            let name: String = chars[name_start..q].iter().collect();
            members.extend(posix_class_members(&name)?);
            *p = q + 2; // consume through `:]`
            continue;
        }

        // Escape inside the class: positive shortcuts expand inline, the
        // complements become a NotInSet member, char escapes fold to a
        // literal.
        if c == '\\' && *p + 1 < chars.len() {
            let esc = chars[*p + 1];
            *p += 2;
            match esc {
                'd' | 'w' | 's' => members.extend(shortcut_members(esc)),
                'D' => members.push(ClassMember::NotInSet(shortcut_members('d'))),
                'W' => members.push(ClassMember::NotInSet(shortcut_members('w'))),
                'S' => members.push(ClassMember::NotInSet(shortcut_members('s'))),
                't' => members.push(ClassMember::Single('\t')),
                'n' => members.push(ClassMember::Single('\n')),
                'r' => members.push(ClassMember::Single('\r')),
                'f' => members.push(ClassMember::Single('\u{0c}')),
                'v' => members.push(ClassMember::Single('\u{0b}')),
                'b' => members.push(ClassMember::Single('\u{08}')), // backspace
                other => members.push(ClassMember::Single(other)),
            }
            continue;
        }

        // Ordinary char, possibly the start of a range `a-z`. A trailing
        // `-` (next char is the closing `]`) is a literal `-`.
        let start = c;
        *p += 1;
        if *p + 1 < chars.len() && chars[*p] == '-' && chars[*p + 1] != ']' {
            let end = chars[*p + 1];
            *p += 2;
            // v7.39 (round 772, F31 J2) — a REVERSED range (`[z-a]`)
            // is PG's "invalid regular expression: invalid character
            // range" (measured); the old parser recorded it and
            // matched nothing, silently.
            if end < start {
                return Err(EvalError::TypeMismatch {
                    detail: "invalid regular expression: invalid character range".into(),
                });
            }
            members.push(ClassMember::Range(start, end));
        } else {
            members.push(ClassMember::Single(start));
        }
    }
    // Fell off the end of the pattern without a closing `]`.
    Err(EvalError::TypeMismatch {
        detail: "invalid regular expression: brackets [] not balanced".into(),
    })
}
