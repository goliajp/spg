//! `upper`, `lower`, `initcap` and `casefold` under a collation whose
//! provider maps case by Unicode's full rules, as PostgreSQL 18.6 does for
//! an ICU collation and for `pg_unicode_fast`: one character may become
//! several (`ß` is `SS` upper, `ss` folded), a final sigma is `ς`, a word
//! starts in titlecase (`ǅ`, not `Ǆ`), and Turkish and Azerbaijani map the
//! dotted and dotless i in pairs. An ICU collation also finds words as
//! Unicode's word boundaries do (`o'neil` is one word); `pg_unicode_fast`
//! starts one after every character that is not a letter or digit.
//! Under `C`, `POSIX`, `ucs_basic` and a builtin or libc collation whose
//! character class is `C`, and where no collation is given in a database
//! created under `C` or `POSIX`, only ASCII letters change case, in these
//! functions, in `ILIKE`, in `~*` and in the regular-expression functions'
//! `i` flag and `(?i)`.
//! Other collations keep the one-for-one mapping.

use alloc::borrow::Cow;
use alloc::string::String;

use spg_sql::ast::Expr;
use spg_storage::Row;

use super::{EvalContext, EvalError, Value};
use crate::collate_derive::Derived;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Full {
    icu_words: bool,
    turkic: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rules {
    Ascii,
    Full(Full),
}

/// A case function, whose answer the collation of its argument decides.
pub(crate) fn call(
    name: &str,
    args: &[Expr],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Option<Result<Value<'static>, EvalError>> {
    if ctx.mysql_dialect {
        return None;
    }
    if let [arg] = args
        && let Some(op) = ["upper", "lower", "initcap", "casefold"]
            .into_iter()
            .find(|n| name.eq_ignore_ascii_case(n))
    {
        let rules = match of(arg, ctx, op) {
            Ok(r) => r?,
            Err(e) => return Some(Err(e)),
        };
        let v = match super::eval_expr(arg, row, ctx) {
            Ok(v) => v,
            Err(e) => return Some(Err(e)),
        };
        return Some(match apply(op, &v, rules) {
            // answered here rather than by the built-in, so refused here too
            Some(mapped) => {
                crate::acl::builtin_functions::refuse_call(name, &[v], ctx).map(|()| mapped)
            }
            None => super::apply_function(name, &[v], ctx)
                .map_err(|e| super::name_the_call_pg_s_way(e, name, args, ctx)),
        });
    }
    None
}

/// The PostgreSQL calls that match a regular expression, folding case
/// under the `i` flag or `(?i)`.
const REGEX_CALLS: [&str; 11] = [
    "__regexp_split_to_table",
    "regexp_like",
    "regexp_match",
    "regexp_matches",
    "regexp_replace",
    "regexp_split_to_array",
    "regexp_split_to_table",
    "regexp_count",
    "regexp_instr",
    "regexp_substr",
    "substring",
];

/// Whether `name(args)` matches a regular expression under a collation
/// that changes the case of ASCII letters alone.
pub(crate) fn regex_folds_ascii(name: &str, args: &[Expr], ctx: &EvalContext<'_>) -> bool {
    REGEX_CALLS.iter().any(|n| name.eq_ignore_ascii_case(n))
        && (args.len() == 2 || !name.eq_ignore_ascii_case("substring"))
        && ascii_only(&args.iter().collect::<alloc::vec::Vec<_>>(), ctx)
}

/// The context `name(args)` is applied in, its regular expressions folding
/// case as `regex_folds_ascii` says.
pub(crate) fn for_call<'c, 'a>(
    name: &str,
    args: &[Expr],
    ctx: &'c EvalContext<'a>,
) -> Cow<'c, EvalContext<'a>> {
    if regex_folds_ascii(name, args, ctx) {
        Cow::Owned(EvalContext {
            ascii_case: true,
            ..ctx.clone()
        })
    } else {
        Cow::Borrowed(ctx)
    }
}

/// Whether the collation of a case function's argument changes its answer
/// from the one-for-one mapping, or refuses the call, or a regular
/// expression call folds ASCII letters alone.
pub(crate) fn decides(name: &str, args: &[Expr], ctx: &EvalContext<'_>) -> bool {
    let [arg] = args else {
        return regex_folds_ascii(name, args, ctx);
    };
    !ctx.mysql_dialect
        && ["upper", "lower", "initcap", "casefold"]
            .iter()
            .any(|n| name.eq_ignore_ascii_case(n))
        && !matches!(of(arg, ctx, name), Ok(None))
}

/// A literal regex pattern compiled for a compiled predicate, folding case
/// as the collation of `operands` calls for.
pub(crate) fn compile_re(
    pat: &str,
    flags: &str,
    operands: &[&Expr],
    ctx: &EvalContext<'_>,
) -> Result<super::CompiledRe, EvalError> {
    super::regexp::flags::compile_like_re(pat, flags, ascii_only(operands, ctx))
}

/// How an ILIKE operand is lowercased by its effective collation.
#[derive(Clone, Copy)]
pub(crate) enum IlikeCase {
    Ascii,
    Simple,
    Unicode(Full),
}

impl IlikeCase {
    pub(crate) fn lower(self, text: &str) -> String {
        match self {
            Self::Ascii => text.to_ascii_lowercase(),
            Self::Simple => super::functions::text_case::lower(text),
            Self::Unicode(rules) => lower(text, rules),
        }
    }
}

pub(crate) fn ilike_case(operands: &[&Expr], ctx: &EvalContext<'_>) -> IlikeCase {
    match operand_rules(operands, ctx) {
        Some(Rules::Ascii) => IlikeCase::Ascii,
        Some(Rules::Full(rules)) => IlikeCase::Unicode(rules),
        None => IlikeCase::Simple,
    }
}

/// Whether the collation `operands` derive together changes the case of
/// ASCII letters alone.
pub(crate) fn ascii_only(operands: &[&Expr], ctx: &EvalContext<'_>) -> bool {
    operand_rules(operands, ctx) == Some(Rules::Ascii)
}

fn operand_rules(operands: &[&Expr], ctx: &EvalContext<'_>) -> Option<Rules> {
    if ctx.mysql_dialect {
        return None;
    }
    let derived = operands.iter().fold(Derived::None, |acc, e| {
        acc.combine_pub(crate::collate_derive::derive(e, &|c| named(c, ctx)))
    });
    rules_of(&derived, ctx)
}

/// The rules the collation `arg` derives calls for; `None` for one-for-one.
/// An argument nothing lends a collation is refused, as `op()` needs one.
pub(crate) fn of(arg: &Expr, ctx: &EvalContext<'_>, op: &str) -> Result<Option<Rules>, EvalError> {
    let own = |c: &spg_sql::ast::ColumnName| {
        crate::collate::column_implicit_collation(ctx.columns.get(super::find_column_pos(c, ctx)?)?)
    };
    if crate::collate_derive::derive(arg, &own).is_absent() {
        return Err(super::collation_use::refused(&alloc::format!(
            "{op}() function"
        )));
    }
    let derived = crate::collate_derive::derive(arg, &|c| named(c, ctx));
    Ok(rules_of(&derived, ctx))
}

/// A column's collation by the name it was made under, or its implicit one.
fn named(c: &spg_sql::ast::ColumnName, ctx: &EvalContext<'_>) -> Option<String> {
    let engine = ctx.engine?;
    let col = ctx.columns.get(super::find_column_pos(c, ctx)?)?;
    let user = col.collation_oid.and_then(|oid| {
        let key = engine
            .active_catalog()
            .object_for_oid(spg_storage::OidClass::Collation, oid)?;
        Some(String::from(key))
    });
    user.or_else(|| crate::collate::column_implicit_collation(col))
}

/// The collation the database was created with, which a value no
/// collation reaches is under.
fn database_collation<'a>(ctx: &EvalContext<'a>) -> Option<&'a str> {
    ctx.db_collation
        .or_else(|| ctx.catalog.map(spg_storage::Catalog::db_collation))
        .or_else(|| ctx.engine.map(crate::Engine::database_collation))
}

fn rules_of(derived: &Derived, ctx: &EvalContext<'_>) -> Option<Rules> {
    let name = match derived {
        Derived::Explicit(n) | Derived::Implicit(n) if n.trim_matches('"') != "default" => {
            n.trim_matches('"')
        }
        // no collation, or `default`: the database's own
        Derived::Explicit(_) | Derived::Implicit(_) | Derived::None => database_collation(ctx)?,
        _ => return None,
    };
    // built in, so known where no engine is at hand (a function in FROM)
    if matches!(name, "C" | "POSIX" | "ucs_basic") {
        return Some(Rules::Ascii);
    }
    let engine = ctx.engine?;
    let is_c = |l: Option<&str>| l.is_some_and(|l| l == "C" || l == "POSIX");
    let (provider, locale) = match engine.collation_named(name).ok()? {
        crate::ddl::collations::Found::Builtin(_, n) => match n {
            "C" | "POSIX" | "ucs_basic" => return Some(Rules::Ascii),
            "pg_unicode_fast" => (b'b', String::from("PG_UNICODE_FAST")),
            "unicode" => (b'i', String::from("und")),
            n => (b'i', String::from(n.strip_suffix("-x-icu")?)),
        },
        crate::ddl::collations::Found::User(key) => {
            let def = engine.active_catalog().collation(&key)?;
            match def.provider {
                b'c' if is_c(def.ctype.as_deref()) => return Some(Rules::Ascii),
                b'b' if is_c(def.locale.as_deref()) => return Some(Rules::Ascii),
                _ => {}
            }
            (def.provider, def.locale.clone().unwrap_or_default())
        }
    };
    let language = locale.split(['-', '_']).next().unwrap_or("");
    match provider {
        b'i' => Some(Rules::Full(Full {
            icu_words: true,
            turkic: matches!(language.to_ascii_lowercase().as_str(), "tr" | "az"),
        })),
        b'b' if locale.eq_ignore_ascii_case("PG_UNICODE_FAST") => Some(Rules::Full(Full {
            icu_words: false,
            turkic: false,
        })),
        _ => None,
    }
}

/// `name(arg)` under `rules`, or `None` when the value is not text.
pub(crate) fn apply(name: &str, v: &Value<'_>, rules: Rules) -> Option<Value<'static>> {
    let Value::Text(s) = v else {
        return None;
    };
    let out = match (rules, name) {
        (Rules::Ascii, "upper") => s.to_ascii_uppercase(),
        (Rules::Ascii, "lower" | "casefold") => s.to_ascii_lowercase(),
        (Rules::Ascii, _) => ascii_initcap(s),
        (Rules::Full(r), "upper") => upper(s, r),
        (Rules::Full(r), "lower") => lower(s, r),
        (Rules::Full(r), "casefold") => fold(s, r),
        (Rules::Full(r), _) => initcap(s, r),
    };
    Some(Value::text(out))
}

/// `initcap` where only ASCII letters and digits make up a word.
fn ascii_initcap(s: &str) -> String {
    let mut starts = true;
    s.chars()
        .map(|c| {
            let at_start = core::mem::replace(&mut starts, !c.is_ascii_alphanumeric());
            if !at_start {
                c.to_ascii_lowercase()
            } else {
                c.to_ascii_uppercase()
            }
        })
        .collect()
}

fn upper(s: &str, r: Full) -> String {
    if r.turkic {
        return s
            .chars()
            .map(|c| match c {
                'i' => String::from('İ'),
                c => c.to_uppercase().collect(),
            })
            .collect();
    }
    s.to_uppercase()
}

fn lower(s: &str, r: Full) -> String {
    if !r.turkic {
        return s.to_lowercase();
    }
    let mut paired = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            // an I with a combining dot above is a dotted i
            'I' if chars.peek() == Some(&'\u{307}') => {
                chars.next();
                paired.push('i');
            }
            'I' => paired.push('ı'),
            'İ' => paired.push('i'),
            c => paired.push(c),
        }
    }
    paired.to_lowercase()
}

fn fold(s: &str, r: Full) -> String {
    s.chars()
        .map(|c| match c {
            'I' if r.turkic => String::from('ı'),
            'İ' if r.turkic => String::from('i'),
            // folding is the same in every position: no final sigma
            c => c
                .to_uppercase()
                .flat_map(char::to_lowercase)
                .collect::<String>(),
        })
        .collect()
}

fn initcap(s: &str, r: Full) -> String {
    let chars: alloc::vec::Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        let mut cs = word.chars();
        if let Some(first) = cs.next() {
            out.push_str(&title(first, r));
            out.push_str(&lower(cs.as_str(), r));
        }
        word.clear();
    };
    for (i, &c) in chars.iter().enumerate() {
        let joins = if r.icu_words {
            in_icu_word(&chars, i)
        } else {
            c.is_alphanumeric()
        };
        if joins {
            word.push(c);
        } else {
            flush(&mut word, &mut out);
            out.push(c);
        }
    }
    flush(&mut word, &mut out);
    out
}

/// Whether `chars[i]` belongs to a word, as Unicode's word boundaries find
/// one: letters, digits, marks and connector punctuation run together, and
/// a mid-word mark joins two letters or two digits (`o'neil`, `a.b`, `3.5`).
fn in_icu_word(chars: &[char], i: usize) -> bool {
    let c = chars[i];
    if c.is_alphanumeric() || c == '_' || is_mark(c) {
        return true;
    }
    let (Some(&before), Some(&after)) = (
        i.checked_sub(1).and_then(|p| chars.get(p)),
        chars.get(i + 1),
    ) else {
        return false;
    };
    let letters = before.is_alphabetic() && after.is_alphabetic();
    let digits = before.is_numeric() && after.is_numeric();
    match c {
        '.' | '\'' | '\u{2018}' | '\u{2019}' | '\u{2024}' | '\u{FE52}' | '\u{FF07}'
        | '\u{FF0E}' => letters || digits,
        '\u{B7}' | '\u{387}' | '\u{5F4}' | '\u{2027}' => letters,
        ',' | ';' | '\u{37E}' | '\u{589}' | '\u{60C}' | '\u{60D}' | '\u{66C}' | '\u{7F8}'
        | '\u{2044}' | '\u{FE10}' | '\u{FE14}' | '\u{FE50}' | '\u{FE54}' | '\u{FF0C}'
        | '\u{FF1B}' => digits,
        _ => false,
    }
}

fn is_mark(c: char) -> bool {
    matches!(c as u32, 0x300..=0x36F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F)
}

/// A character's titlecase, which differs from its uppercase for the
/// digraphs, the ligatures, `ß` and the Greek letters with a subscript iota.
fn title(c: char, r: Full) -> String {
    let one = match c {
        'i' if r.turkic => 'İ',
        'Ǆ' | 'ǅ' | 'ǆ' => 'ǅ',
        'Ǉ' | 'ǈ' | 'ǉ' => 'ǈ',
        'Ǌ' | 'ǋ' | 'ǌ' => 'ǋ',
        'Ǳ' | 'ǲ' | 'ǳ' => 'ǲ',
        '\u{1F80}'..='\u{1F87}' | '\u{1F90}'..='\u{1F97}' | '\u{1FA0}'..='\u{1FA7}' => {
            char::from_u32(c as u32 + 8).unwrap_or(c)
        }
        '\u{1F88}'..='\u{1F8F}' | '\u{1F98}'..='\u{1F9F}' | '\u{1FA8}'..='\u{1FAF}' => c,
        'ᾳ' | 'ᾼ' => 'ᾼ',
        'ῃ' | 'ῌ' => 'ῌ',
        'ῳ' | 'ῼ' => 'ῼ',
        _ => {
            let multi = match c {
                'ß' => "Ss",
                'ﬀ' => "Ff",
                'ﬁ' => "Fi",
                'ﬂ' => "Fl",
                'ﬃ' => "Ffi",
                'ﬄ' => "Ffl",
                'ﬅ' | 'ﬆ' => "St",
                'և' => "Եւ",
                _ => return c.to_uppercase().collect(),
            };
            return String::from(multi);
        }
    };
    String::from(one)
}
