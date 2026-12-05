//! MySQL's regexp_like, regexp_instr, regexp_substr and regexp_replace, as
//! MySQL 9.7.4 answers them: a NULL argument answers NULL; the position
//! counts characters from 1; an occurrence below 1 is the first, except
//! that regexp_replace's 0, its default, replaces every match; the match
//! type is any run of `c`, `i`, `m`, `n`, `u`, the last of `c` and `i`
//! winning; `.` stops at a newline unless `n` is given, and `^` and `$` see
//! lines only under `m`; a replacement names a group as `$N`. Without `c`
//! or `i` the case follows the arguments' collation, so `regexp_like('abc',
//! 'B')` is 1 under `utf8mb4_0900_ai_ci` and 0 over binary strings.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::Value;

use spg_sql::ast::{Expr, Literal};

use super::{
    Caps, ClassMember, CompiledRe, ReNode, fold_case, max_group, re_compile, re_find, re_find_caps,
};
use crate::eval::{EvalContext, EvalError, mysql_number_of, text_arg, value_to_f64};

/// [`call`] where only the values are known: the session's collation
/// decides the case, as it does for literals.
pub(crate) fn by_session(
    name: &str,
    args: &[Value<'_>],
    ctx: &EvalContext<'_>,
) -> Option<Result<Value<'static>, EvalError>> {
    let session = crate::eval::resolve::session_collation_name(ctx);
    call(
        name,
        args,
        session.as_deref().is_none_or(crate::collate::folds_case),
    )
}

/// The answer of `name` when it is one of MySQL's regexp functions, its
/// character-string arguments ignoring case when `fold`. A statement a
/// release before 9.2.0 logged gets none: those releases answered these
/// calls as PostgreSQL's functions, and its replay commits what they did.
pub(crate) fn call(
    name: &str,
    args: &[Value<'_>],
    fold: bool,
) -> Option<Result<Value<'static>, EvalError>> {
    if crate::replay_mode::older_release() {
        return None;
    }
    let (least, most) = match name {
        "regexp_like" => (2, 3),
        "regexp_instr" => (2, 6),
        "regexp_substr" => (2, 5),
        "regexp_replace" => (3, 6),
        _ => return None,
    };
    if args.len() < least || args.len() > most {
        return None;
    }
    if args.iter().any(Value::is_null) {
        return Some(Ok(Value::Null));
    }
    if name == "regexp_like" && args.iter().any(|a| matches!(a, Value::Bytes(_))) {
        return Some(
            crate::eval::functions::mysql_binary_strings::regexp_arguments(args)
                .and_then(|a| Call::new(name, &a, false))
                .and_then(|c| like(&c)),
        );
    }
    Some(Call::new(name, args, fold).and_then(|c| match name {
        "regexp_like" => like(&c),
        "regexp_instr" => instr(&c, args),
        "regexp_substr" => substr(&c),
        _ => replace(&c, args),
    }))
}

struct Call<'a> {
    name: &'a str,
    subject: Vec<char>,
    node: ReNode,
    /// the position as given, counted from 1
    pos: i64,
    occurrence: i64,
}

impl<'a> Call<'a> {
    fn new(name: &'a str, args: &[Value<'_>], fold: bool) -> Result<Self, EvalError> {
        let (first, flags_at) = match name {
            // regexp_like takes neither; its third argument is the match type
            "regexp_like" => (3, 2),
            "regexp_substr" => (2, 4),
            "regexp_instr" => (2, 5),
            _ => (3, 5),
        };
        let flags = args.get(flags_at).map(text).transpose()?;
        let mode = match_type(name, flags.as_deref(), fold)?;
        Ok(Self {
            name,
            node: build(&text(&args[1])?, mode)?,
            subject: text(&args[0])?.chars().collect(),
            pos: args.get(first).map_or(1, int),
            occurrence: args.get(first + 1).map_or(0, int),
        })
    }

    /// The character the search starts at: below 1 is error 1583, past the
    /// character after the last is 3686.
    fn start(&self) -> Result<usize, EvalError> {
        if self.pos < 1 {
            let message = alloc::format!(
                "Incorrect parameters in the call to native function '{}'",
                self.name
            );
            return Err(raised("42000", message));
        }
        let start = usize::try_from(self.pos - 1).unwrap_or(usize::MAX);
        if start > self.subject.len() {
            return Err(out_of_bounds());
        }
        Ok(start)
    }

    /// The `occurrence`th match (below 1: the first) at or after `from`.
    fn nth(&self, from: usize) -> Result<Option<(usize, usize)>, EvalError> {
        let mut at = from;
        let mut seen = 0;
        while at <= self.subject.len() {
            let Some((s, e)) = re_find(&self.node, &self.subject, at)? else {
                return Ok(None);
            };
            seen += 1;
            if seen >= self.occurrence {
                return Ok(Some((s, e)));
            }
            at = if e > s { e } else { e + 1 };
        }
        Ok(None)
    }
}

/// What a match type asks for: ignore case, `^` and `$` at lines, `.`
/// matching a newline.
fn match_type(
    name: &str,
    flags: Option<&str>,
    fold: bool,
) -> Result<(bool, bool, bool, bool), EvalError> {
    let (mut ci, mut lines, mut dot_all, mut unix_lines) = (fold, false, false, false);
    for c in flags.unwrap_or_default().chars() {
        match c {
            'c' => ci = false,
            'i' => ci = true,
            'm' => lines = true,
            'n' => dot_all = true,
            'u' => unix_lines = true,
            _ => {
                return Err(raised(
                    "HY000",
                    alloc::format!("Incorrect arguments to {name}"),
                ));
            }
        }
    }
    Ok((ci, lines, dot_all, unix_lines))
}

fn build(
    pattern: &str,
    (ci, lines, dot_all, unix_lines): (bool, bool, bool, bool),
) -> Result<ReNode, EvalError> {
    crate::bump_counter!(crate::cost_counters::MYSQL_REGEX_COMPILES);
    if pattern.is_empty() {
        return Err(raised(
            "HY000",
            "Illegal argument to a regular expression.".into(),
        ));
    }
    let mut node = re_compile(pattern)?;
    if ci {
        fold_case(&mut node, false);
    }
    icu_lines(&mut node, !dot_all, lines, unix_lines);
    Ok(node)
}

/// `regexp_like(subject, pattern[, match type])` in a MySQL session with a
/// literal pattern and match type, compiled once for the statement: the
/// collation that decides the case is the expressions', known before any
/// row. `None` for any other call, and for one whose compile fails, which
/// the call per row raises in its own words.
pub(crate) fn literal_like(name: &str, args: &[Expr], ctx: &EvalContext<'_>) -> Option<CompiledRe> {
    if !ctx.mysql_dialect
        || !name.eq_ignore_ascii_case("regexp_like")
        || crate::replay_mode::older_release()
    {
        return None;
    }
    let flags = match args {
        [_, _] => None,
        [_, _, Expr::Literal(Literal::String(f))] => Some(f.as_str()),
        _ => return None,
    };
    let Expr::Literal(Literal::String(pattern)) = &args[1] else {
        return None;
    };
    let fold = crate::eval::resolve::text_compare_of(&args[0], &args[1], ctx).fold_case;
    let node = build(pattern, match_type(name, flags, fold).ok()?).ok()?;
    let matchall = super::matchall_length_bounds(&node);
    Some(CompiledRe { node, matchall })
}

fn like(c: &Call<'_>) -> Result<Value<'static>, EvalError> {
    Ok(Value::Bool(re_find(&c.node, &c.subject, 0)?.is_some()))
}

fn instr(c: &Call<'_>, args: &[Value<'_>]) -> Result<Value<'static>, EvalError> {
    let end = args.get(4).map_or(0, int);
    if end != 0 && end != 1 {
        return Err(raised(
            "HY000",
            "Incorrect arguments to regexp_instr: return_option must be 1 or 0.".into(),
        ));
    }
    if c.pos < 1 {
        return Err(out_of_bounds());
    }
    if c.subject.is_empty() {
        return Ok(Value::BigInt(0));
    }
    // unlike its siblings, regexp_instr cannot start after the last character
    if usize::try_from(c.pos - 1).map_or(true, |s| s >= c.subject.len()) {
        return Err(out_of_bounds());
    }
    let start = c.start()?;
    Ok(Value::BigInt(match c.nth(start)? {
        Some((s, e)) => i64::try_from(if end == 1 { e } else { s }).unwrap_or(i64::MAX) + 1,
        None => 0,
    }))
}

fn substr(c: &Call<'_>) -> Result<Value<'static>, EvalError> {
    let start = c.start()?;
    Ok(match c.nth(start)? {
        Some((s, e)) => Value::text(c.subject[s..e].iter().collect::<String>()),
        None => Value::Null,
    })
}

fn replace(c: &Call<'_>, args: &[Value<'_>]) -> Result<Value<'static>, EvalError> {
    let start = c.start()?;
    let with: Vec<char> = text(&args[2])?.chars().collect();
    // 0 replaces every match; below 0 is the first
    let target = if c.occurrence < 0 { 1 } else { c.occurrence };
    let groups = max_group(&c.node);
    let s = &c.subject;
    let mut out: String = s[..start].iter().collect();
    let mut at = start;
    let mut seen = 0;
    while at <= s.len() {
        let Some(((a, b), caps)) = re_find_caps(&c.node, s, at, groups)? else {
            break;
        };
        seen += 1;
        out.extend(&s[at..a]);
        at = b;
        if target == 0 || seen == target {
            expand(&with, s, (a, b), &caps, groups, &mut out)?;
            if target != 0 {
                break;
            }
        } else {
            out.extend(&s[a..b]);
        }
        if b == a {
            out.extend(s.get(b));
            at = b + 1;
        }
    }
    if at < s.len() {
        out.extend(&s[at..]);
    }
    Ok(Value::text(out))
}

/// ICU's replacement: `$` and a digit name a group (`$0` the match), more
/// digits joining while the number stays a group, so `$10` beside one group
/// is group 1 and a `0`; a group past the last is error 3686, and `$`
/// before anything else 3887. A backslash takes the next character as it
/// is; a lone one at the end is dropped.
fn expand(
    with: &[char],
    s: &[char],
    whole: (usize, usize),
    caps: &Caps,
    groups: usize,
    out: &mut String,
) -> Result<(), EvalError> {
    let digit = |at: usize| {
        with.get(at)
            .and_then(|c| c.to_digit(10))
            .map(|d| d as usize)
    };
    let mut i = 0;
    while i < with.len() {
        match with[i] {
            '\\' => {
                out.extend(with.get(i + 1));
                i += 2;
            }
            '$' => {
                let Some(mut g) = digit(i + 1) else {
                    return Err(raised(
                        "HY000",
                        "A capture group has an invalid name.".into(),
                    ));
                };
                i += 2;
                while let Some(d) = digit(i).filter(|d| g * 10 + d <= groups) {
                    g = g * 10 + d;
                    i += 1;
                }
                if g > groups {
                    return Err(out_of_bounds());
                }
                let span = if g == 0 {
                    Some(whole)
                } else {
                    caps.get(g).copied().flatten()
                };
                if let Some((a, b)) = span {
                    out.extend(&s[a..b]);
                }
            }
            ch => {
                out.push(ch);
                i += 1;
            }
        }
    }
    Ok(())
}

/// ICU's lines: `.` stops at a newline unless `dot_stops` is off, and `^`
/// and `$` match at line breaks under `lines`; a negated class still
/// matches a newline.
fn icu_lines(node: &mut ReNode, dot_stops: bool, lines: bool, unix_lines: bool) {
    match node {
        ReNode::AnyChar if dot_stops => {
            *node = ReNode::Class {
                members: if unix_lines {
                    alloc::vec![ClassMember::Single('\n')]
                } else {
                    LINE_TERMINATORS
                        .iter()
                        .copied()
                        .map(ClassMember::Single)
                        .collect()
                },
                negated: true,
            };
        }
        ReNode::Start if lines => *node = ReNode::MysqlLineStart { unix_lines },
        ReNode::End if lines => {
            *node = if unix_lines {
                ReNode::LineEnd
            } else {
                ReNode::MysqlLineEnd
            }
        }
        ReNode::Quant { inner, .. }
        | ReNode::Lookahead { inner, .. }
        | ReNode::Group { inner, .. } => {
            icu_lines(inner, dot_stops, lines, unix_lines);
        }
        ReNode::Concat(v) | ReNode::Alt(v) => {
            v.iter_mut()
                .for_each(|n| icu_lines(n, dot_stops, lines, unix_lines));
        }
        _ => {}
    }
}

const LINE_TERMINATORS: &[char] = &[
    '\n', '\u{b}', '\u{c}', '\r', '\u{85}', '\u{2028}', '\u{2029}',
];

// CRLF is one line terminator and a final terminator does not start a line
pub(super) fn line_start(s: &[char], pos: usize, unix_lines: bool) -> bool {
    pos == 0
        || (pos < s.len()
            && (s[pos - 1] == '\n'
                || (!unix_lines
                    && LINE_TERMINATORS.contains(&s[pos - 1])
                    && !(s[pos - 1] == '\r' && s[pos] == '\n'))))
}

pub(super) fn line_end(s: &[char], pos: usize) -> bool {
    pos == s.len()
        || (LINE_TERMINATORS.contains(&s[pos])
            && !(pos > 0 && s[pos - 1] == '\r' && s[pos] == '\n'))
}

fn text(v: &Value<'_>) -> Result<String, EvalError> {
    Ok(text_arg(v)?.unwrap_or_default())
}

/// An integer argument as MySQL reads one: a fraction rounds, a string is
/// the number it starts with.
fn int(v: &Value<'_>) -> i64 {
    let n = match v {
        Value::Text(t) => value_to_f64(&mysql_number_of(t)),
        v => value_to_f64(v),
    };
    #[allow(clippy::cast_possible_truncation)] // saturates, as a position past any string should
    let n = n.unwrap_or(0.0).round() as i64;
    n
}

fn out_of_bounds() -> EvalError {
    raised(
        "HY000",
        "Index out of bounds in regular expression search.".into(),
    )
}

fn raised(sqlstate: &'static str, message: String) -> EvalError {
    EvalError::Raised {
        sqlstate: Cow::Borrowed(sqlstate),
        message,
    }
}
