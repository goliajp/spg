//! Regular-expression options as PostgreSQL 18.6 reads them: the flags
//! argument of the `regexp_*` functions, the `***=` / `***:` directors and
//! the embedded `(?letters)` group that may open a pattern.
//!
//! Letters apply left to right and a later one overrides an earlier one:
//! `c`/`i` set case sensitivity, `s`/`p`/`w`/`n` (`m` = `n`) the newline
//! behaviour, `t`/`x` tight or expanded syntax, `b`/`e`/`q` the flavour
//! (basic, extended, quoted literal).

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_storage::Value;

use super::posix::{basic_to_advanced, extended_to_advanced};
use super::{ReNode, fold_case, re_parse_alt, strip_regex_extended_whitespace};
use crate::eval::EvalError;

/// A regex argument as text; NULL is None, which the caller answers as NULL.
pub(super) fn text_arg(v: &Value) -> Result<Option<String>, EvalError> {
    match v {
        Value::Text(s) => Ok(Some(s.to_string())),
        Value::Char1(c) => Ok(Some(crate::conversions::format_char1(*c))),
        Value::Null => Ok(None),
        other => Err(EvalError::TypeMismatch {
            detail: alloc::format!(
                "regex function expects TEXT arg, got {}",
                crate::conversions::pg_type_name_for_error_opt(other.data_type())
            ),
        }),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Flavor {
    Advanced,
    Extended,
    Basic,
    Quoted,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Opts {
    pub(super) flavor: Flavor,
    pub(super) icase: bool,
    /// `.` and a bracketed `[^…]` do not match a newline
    pub(super) nl_stop: bool,
    /// `^` and `$` also match right after / before a newline
    pub(super) nl_anchor: bool,
    pub(super) expanded: bool,
    /// what the match type of a MySQL call asks for
    pub(super) mysql: Option<super::mysql::Modes>,
    /// only ASCII letters have other case forms, as under a collation whose
    /// case mapping is ASCII's (`C`, `POSIX`, `ucs_basic`)
    pub(super) ascii: bool,
}

impl Opts {
    pub(super) const DEFAULT: Opts = Opts {
        flavor: Flavor::Advanced,
        icase: false,
        nl_stop: false,
        nl_anchor: false,
        expanded: false,
        mysql: None,
        ascii: false,
    };

    pub(super) fn case_insensitive() -> Opts {
        Opts {
            icase: true,
            ..Opts::DEFAULT
        }
    }

    /// Apply one option letter; false when `c` is not one. As a function
    /// flag `e` gives a basic expression, as PostgreSQL 18.6 compiles it;
    /// only the embedded `(?e)` gives an extended one.
    fn apply(&mut self, c: char, embedded: bool) -> bool {
        match c {
            'b' => self.flavor = Flavor::Basic,
            'e' if embedded => self.flavor = Flavor::Extended,
            'e' => self.flavor = Flavor::Basic,
            'q' => self.flavor = Flavor::Quoted,
            'c' => self.icase = false,
            'i' => self.icase = true,
            'm' | 'n' => (self.nl_stop, self.nl_anchor) = (true, true),
            'p' => (self.nl_stop, self.nl_anchor) = (true, false),
            'w' => (self.nl_stop, self.nl_anchor) = (false, true),
            's' => (self.nl_stop, self.nl_anchor) = (false, false),
            't' => self.expanded = false,
            'x' => self.expanded = true,
            _ => return false,
        }
        true
    }
}

/// The flags argument of `fname` at `arg` (absent = no flags). `Ok(None)`
/// when it is NULL, so the call answers NULL; `g` is an error unless the
/// function takes it, and is reported back as the bool.
pub(super) fn call_flags(
    arg: Option<&Value<'_>>,
    fname: &str,
    takes_global: bool,
) -> Result<Option<(Opts, bool)>, EvalError> {
    let letters = match arg {
        None => String::new(),
        Some(v) => match text_arg(v)? {
            Some(s) => s,
            None => return Ok(None),
        },
    };
    letter_flags(&letters, fname, takes_global).map(Some)
}

/// `call_flags` over the letters themselves
pub(super) fn letter_flags(
    letters: &str,
    fname: &str,
    takes_global: bool,
) -> Result<(Opts, bool), EvalError> {
    // releases before 9.2.0 read `i` and `g` and ignored any other letter;
    // a statement one of them logged replays to what it committed
    if crate::replay_mode::older_release() {
        let opts = Opts {
            icase: letters.contains('i'),
            ..Opts::DEFAULT
        };
        return Ok((opts, letters.contains('g')));
    }
    let mut opts = Opts::DEFAULT;
    let mut global = false;
    for c in letters.chars() {
        if c == 'g' {
            global = true;
        } else if !opts.apply(c, false) {
            return Err(EvalError::Raised {
                sqlstate: "22023".into(),
                message: alloc::format!("invalid regular expression option: \"{c}\""),
            });
        }
    }
    if global && !takes_global {
        let hint = if fname == "regexp_match" {
            "\nHINT:  Use the regexp_matches function instead."
        } else {
            ""
        };
        return Err(EvalError::Raised {
            sqlstate: "22023".into(),
            message: alloc::format!("{fname}() does not support the \"global\" option{hint}"),
        });
    }
    Ok((opts, global))
}

/// The text as characters and the compiled pattern of a call whose flags
/// argument sits at `flags_at`, with its `g`; `None` when the text, the
/// pattern or the flags are NULL. `ascii` folds case as `Opts::ascii` says.
pub(super) fn prepare(
    args: &[Value<'_>],
    flags_at: usize,
    fname: &str,
    takes_global: bool,
    ascii: bool,
) -> Result<Option<(Vec<char>, ReNode, bool)>, EvalError> {
    let (Some(text), Some(pat)) = (text_arg(&args[0])?, text_arg(&args[1])?) else {
        return Ok(None);
    };
    let Some((opts, global)) = call_flags(args.get(flags_at), fname, takes_global)? else {
        return Ok(None);
    };
    let node = compile_with(&pat, Opts { ascii, ..opts })?;
    Ok(Some((text.chars().collect(), node, global)))
}

fn invalid(what: &str) -> EvalError {
    EvalError::TypeMismatch {
        detail: alloc::format!("invalid regular expression: {what}"),
    }
}

/// The capturing groups the parser has opened: the number the next one
/// takes, and the names MySQL's `(?<name>…)` gave, each with its number;
/// the last character a MySQL bracket expression named; and the options
/// MySQL's match type and `(?i)` groups leave where the parser stands.
pub(super) struct Groups {
    pub(super) next: usize,
    pub(super) names: Vec<(String, usize)>,
    pub(super) set_literal: Option<u32>,
    pub(super) mysql: Option<super::mysql::Modes>,
}

/// Compile `pat` under `opts`: directors and the leading embedded options
/// first, then the body in the flavour they leave.
pub(super) fn compile_with(pat: &str, opts: Opts) -> Result<ReNode, EvalError> {
    compile_named(pat, opts).map(|(node, _)| node)
}

/// [`compile_with`], with the names `(?<name>…)` gave the pattern's groups.
pub(super) fn compile_named(
    pat: &str,
    mut opts: Opts,
) -> Result<(ReNode, Vec<(String, usize)>), EvalError> {
    // a quoted pattern has no newline or layout rules to apply
    if opts.flavor == Flavor::Quoted && (opts.nl_stop || opts.nl_anchor || opts.expanded) {
        return Err(invalid("invalid argument to regex function"));
    }
    let all: Vec<char> = pat.chars().collect();
    let mut start = 0;
    // MySQL has no directors, and its options can stand anywhere
    let leading = opts.mysql.is_none();
    if leading && opts.flavor != Flavor::Quoted && all.starts_with(&['*', '*', '*']) {
        match all.get(3) {
            Some('=') => (opts.flavor, start) = (Flavor::Quoted, 4),
            Some(':') => (opts.flavor, start) = (Flavor::Advanced, 4),
            _ => {}
        }
    }
    if leading
        && opts.flavor == Flavor::Advanced
        && all[start..].starts_with(&['(', '?'])
        && all.get(start + 2).is_some_and(|c| c.is_alphabetic())
    {
        let mut i = start + 2;
        while i < all.len() && all[i].is_alphabetic() {
            if !opts.apply(all[i], true) {
                return Err(invalid("invalid embedded option"));
            }
            i += 1;
        }
        if all.get(i) != Some(&')') {
            return Err(invalid("invalid embedded option"));
        }
        start = i + 1;
    }
    // capturing groups number from 1; group 0 is the whole match
    let mut groups = Groups {
        next: 1,
        names: Vec::new(),
        set_literal: None,
        mysql: opts.mysql,
    };
    let mut node = match opts.flavor {
        Flavor::Quoted => {
            ReNode::Concat(all[start..].iter().map(|&c| ReNode::Literal(c)).collect())
        }
        Flavor::Basic | Flavor::Extended | Flavor::Advanced => {
            let mut body: Vec<char> = if opts.expanded {
                strip_regex_extended_whitespace(&all[start..])
            } else {
                all[start..].to_vec()
            };
            match opts.flavor {
                Flavor::Basic => body = basic_to_advanced(&body)?,
                Flavor::Extended => body = extended_to_advanced(&body)?,
                _ => {}
            }
            let mut p = 0;
            let n = re_parse_alt(&body, &mut p, 0, &mut groups, opts)?;
            if p != body.len() {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!("regex compile: trailing chars at pos {p} in {pat:?}"),
                });
            }
            n
        }
    };
    if opts.icase {
        fold_case(&mut node, opts.ascii);
    }
    Ok((node, groups.names))
}

/// a `regexp_like` whose pattern and flags are both literals; `ascii` as
/// `Opts::ascii`
pub(crate) fn compile_like_re(
    pat: &str,
    flags: &str,
    ascii: bool,
) -> Result<super::CompiledRe, EvalError> {
    let (opts, _) = letter_flags(flags, "regexp_like", false)?;
    compile_with(pat, Opts { ascii, ..opts }).map(super::CompiledRe::of)
}
