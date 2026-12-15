//! MySQL's regular-expression functions, with 1-based positions, ICU-style
//! replacement groups, and match options that override the input collation.

mod anchors;
mod binary;
pub(crate) mod cache;
mod case_fold;
mod declared;
mod escape;
mod expanded;
mod fixed;
mod options;
mod replacement;
pub(super) mod set;
mod shaped;
use anchors::Anchors;
use anchors::LINE_TERMINATORS;
pub(super) use anchors::{End, line_start};
pub use binary::latin1_text;
pub(crate) use declared::{check_select, expressions};
use expanded::Stripped;
pub(super) use options::{Modes, end_run, of_group as group_options, open_paren};
pub(super) use replacement::named_group;

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use spg_storage::Value;

use spg_sql::ast::{Expr, Literal};

use super::flags::compile_named;
use super::{CompiledRe, Opts, ReNode, max_group, re_find, re_find_caps, text_arg};
use crate::eval::{EvalContext, EvalError, mysql_number_of, value_to_f64};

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
        &[],
        ctx,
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
    expressions: &[Expr],
    ctx: &EvalContext<'_>,
) -> Option<Result<Value<'static>, EvalError>> {
    if crate::replay_mode::older_release() {
        return None;
    }
    let (name, least, most) = signature(name)?;
    if args.len() < least || args.len() > most {
        return None;
    }
    let args = match shaped::call(name, args, fold, expressions, ctx) {
        Ok(answer) => return Some(answer),
        Err(others) => others,
    };
    let args = &*args;
    if args.iter().any(Value::is_null) {
        return Some(
            binary::check_declared(name, expressions, ctx)
                .and_then(|()| check_beside_null(name, args, fold))
                .map(|()| Value::Null),
        );
    }
    if args.iter().any(|arg| matches!(arg, Value::Bytes(_)))
        && let Some(value) = binary::call(name, args, expressions, ctx)
    {
        return Some(value);
    }
    Some(Call::new(name, args, fold, ctx).and_then(|c| match name {
        "regexp_like" => like(&c),
        "regexp_instr" => instr(&c, args),
        "regexp_substr" => substr(&c),
        _ => replace(&c, args),
    }))
}

fn signature(name: &str) -> Option<(&'static str, usize, usize)> {
    [
        ("regexp_like", 2, 3),
        ("regexp_instr", 2, 6),
        ("regexp_substr", 2, 5),
        ("regexp_replace", 3, 6),
    ]
    .into_iter()
    .find(|(builtin, _, _)| name.eq_ignore_ascii_case(builtin))
}

/// A compiled pattern and the names `(?<name>…)` gave its groups, each
/// with the group's number.
struct Built {
    node: ReNode,
    names: Vec<(String, usize)>,
}

struct Call<'a> {
    name: &'a str,
    subject: Vec<char>,
    re: Arc<Built>,
    /// the position as given, counted from 1
    pos: i64,
    occurrence: i64,
}

/// The index of the position argument and of the match type.
fn layout(name: &str) -> (usize, usize) {
    match name {
        // regexp_like takes no position; its third argument is the match type
        "regexp_like" => (3, 2),
        "regexp_substr" => (2, 4),
        "regexp_instr" => (2, 5),
        _ => (3, 5),
    }
}

/// A NULL argument makes the answer NULL, but a bad match type or an empty
/// pattern is still an error, unless the NULL is the match type itself.
fn check_beside_null(name: &str, args: &[Value<'_>], fold: bool) -> Result<(), EvalError> {
    let flags = args.get(layout(name).1);
    if flags.is_some_and(Value::is_null) {
        return Ok(());
    }
    match_type(name, flags.map(text).transpose()?.as_deref(), fold)?;
    match &args[1] {
        Value::Text(t) if t.is_empty() => Err(empty_pattern()),
        Value::Bytes(b) if b.is_empty() => Err(empty_pattern()),
        _ => Ok(()),
    }
}

impl<'a> Call<'a> {
    fn new(
        name: &'a str,
        args: &[Value<'_>],
        fold: bool,
        ctx: &EvalContext<'_>,
    ) -> Result<Self, EvalError> {
        let (first, flags_at) = layout(name);
        let flags = args.get(flags_at).map(text).transpose()?;
        let mode = match_type(name, flags.as_deref(), fold)?;
        Ok(Self {
            name,
            re: cache::compiled(&text(&args[1])?, mode, ctx)?,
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
            let Some((s, e)) = re_find(&self.re.node, &self.subject, at)? else {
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
fn match_type(name: &str, flags: Option<&str>, fold: bool) -> Result<cache::Mode, EvalError> {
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

fn build(pattern: &str, (ci, lines, dot_all, unix_lines): cache::Mode) -> Result<Built, EvalError> {
    crate::bump_counter!(crate::cost_counters::MYSQL_REGEX_COMPILES);
    if pattern.is_empty() {
        return Err(empty_pattern());
    }
    let modes = Modes {
        ignore_case: ci,
        dot_all,
        anchors: Anchors {
            multiline: lines,
            unix_lines,
        },
    };
    let stripped = expanded::strip(pattern);
    let (node, names) = compile_named(
        stripped.as_ref().map_or(pattern, |s| &s.pattern),
        Opts {
            mysql: Some(modes),
            ..Opts::DEFAULT
        },
    )
    .map_err(|e| pattern_error(e, pattern, stripped.as_ref()))?;
    Ok(Built { node, names })
}

/// What the message of a syntax error starts with until the index after it
/// is made a line and a character.
const SYNTAX_ERROR_AT: &str = "mysql syntax error at ";

/// A syntax error at the character after `prefix`.
pub(super) fn quantifier_without_operand(prefix: &[char]) -> EvalError {
    EvalError::TypeMismatch {
        detail: alloc::format!("{SYNTAX_ERROR_AT}{}", prefix.len()),
    }
}

/// The syntax error at character `at` of the compiled pattern, placed in
/// `pattern` as written.
fn syntax_error(at: usize, pattern: &str, stripped: Option<&Stripped>) -> EvalError {
    let at = stripped.map_or(at, |s| s.at[at]);
    let prefix: Vec<char> = pattern.chars().take(at).collect();
    let line = 1 + prefix.iter().filter(|&&c| c == '\n').count();
    let character = 1 + prefix.iter().rev().take_while(|&&c| c != '\n').count();
    raised(
        "HY000",
        alloc::format!("Syntax error in regular expression on line {line}, character {character}."),
    )
}

fn pattern_error(error: EvalError, pattern: &str, stripped: Option<&Stripped>) -> EvalError {
    let EvalError::TypeMismatch { detail } = &error else {
        return error;
    };
    if let Some(at) = detail
        .strip_prefix(SYNTAX_ERROR_AT)
        .and_then(|at| at.parse().ok())
    {
        return syntax_error(at, pattern, stripped);
    }
    let message = match detail.as_str() {
        "invalid regular expression: parentheses () not balanced" => {
            "Mismatched parenthesis in regular expression."
        }
        "invalid regular expression: {m,n} quantifier with n < m" => {
            "The maximum is less than the minumum in a {min,max} interval."
        }
        "invalid regular expression: brackets [] not balanced" => {
            "The regular expression contains an unclosed bracket expression."
        }
        "invalid regular expression: invalid character range" => {
            "The regular expression contains an [x-y] character range where x comes after y."
        }
        "invalid regular expression: invalid character class" => {
            "Illegal argument to a regular expression."
        }
        "invalid regular expression: regular expression is too complex" => {
            "Internal error in the regular expression library."
        }
        _ => return error,
    };
    raised("HY000", message.into())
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
        || binary::check_declared("regexp_like", args, ctx).is_err()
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
    let node = build(pattern, match_type(name, flags, fold).ok()?)
        .ok()?
        .node;
    let matchall = super::matchall_length_bounds(&node);
    Some(CompiledRe { node, matchall })
}

fn like(c: &Call<'_>) -> Result<Value<'static>, EvalError> {
    Ok(Value::Bool(re_find(&c.re.node, &c.subject, 0)?.is_some()))
}

fn instr(c: &Call<'_>, args: &[Value<'_>]) -> Result<Value<'static>, EvalError> {
    let end = args.get(4).map_or(0, int);
    if end != 0 && end != 1 {
        return Err(bad_return_option());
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
    let groups = max_group(&c.re.node);
    let s = &c.subject;
    let mut out: String = s[..start].iter().collect();
    let mut at = start;
    let mut seen = 0;
    while at <= s.len() {
        let Some(((a, b), caps)) = re_find_caps(&c.re.node, s, at, groups)? else {
            break;
        };
        seen += 1;
        out.extend(&s[at..a]);
        at = b;
        if target == 0 || seen == target {
            replacement::expand(&with, s, (a, b), (&caps, groups, &c.re.names), &mut out)?;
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

fn bad_return_option() -> EvalError {
    raised(
        "HY000",
        "Incorrect arguments to regexp_instr: return_option must be 1 or 0.".into(),
    )
}

fn empty_pattern() -> EvalError {
    raised("HY000", "Illegal argument to a regular expression.".into())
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
