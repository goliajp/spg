//! `upper`, `lower`, `initcap` and `casefold` under a collation whose
//! provider maps case by Unicode's full rules, as PostgreSQL 18.6 does for
//! an ICU collation and for `pg_unicode_fast`: one character may become
//! several (`ß` is `SS` upper, `ss` folded), a final sigma is `ς`, a word
//! starts in titlecase (`ǅ`, not `Ǆ`), and Turkish and Azerbaijani map the
//! dotted and dotless i in pairs. An ICU collation also finds words as
//! Unicode's word boundaries do (`o'neil` is one word); `pg_unicode_fast`
//! starts one after every character that is not a letter or digit.
//! Other collations keep the one-for-one mapping.

use alloc::string::String;

use spg_sql::ast::Expr;

use super::{EvalContext, EvalError, Value};
use crate::collate_derive::Derived;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Full {
    icu_words: bool,
    turkic: bool,
}

/// The rules the collation `arg` derives calls for; `None` for one-for-one.
/// An argument nothing lends a collation is refused, as `op()` needs one.
pub(crate) fn of(arg: &Expr, ctx: &EvalContext<'_>, op: &str) -> Result<Option<Full>, EvalError> {
    let own = |c: &spg_sql::ast::ColumnName| {
        crate::collate::column_implicit_collation(ctx.columns.get(super::find_column_pos(c, ctx)?)?)
    };
    if crate::collate_derive::derive(arg, &own).is_absent() {
        return Err(super::collation_use::refused(&alloc::format!(
            "{op}() function"
        )));
    }
    Ok(rules(arg, ctx))
}

fn rules(arg: &Expr, ctx: &EvalContext<'_>) -> Option<Full> {
    let engine = ctx.engine?;
    let named = |c: &spg_sql::ast::ColumnName| -> Option<String> {
        let col = ctx.columns.get(super::find_column_pos(c, ctx)?)?;
        let user = col.collation_oid.and_then(|oid| {
            let key = engine
                .active_catalog()
                .object_for_oid(spg_storage::OidClass::Collation, oid)?;
            Some(String::from(key))
        });
        user.or_else(|| crate::collate::column_implicit_collation(col))
    };
    let name = match crate::collate_derive::derive(arg, &named) {
        Derived::Explicit(n) | Derived::Implicit(n) => n,
        _ => return None,
    };
    let name = name.trim_matches('"');
    let (provider, locale) = match engine.collation_named(name).ok()? {
        crate::ddl::collations::Found::Builtin(_, n) => match n {
            "pg_unicode_fast" => (b'b', String::from("PG_UNICODE_FAST")),
            "unicode" => (b'i', String::from("und")),
            n => (b'i', String::from(n.strip_suffix("-x-icu")?)),
        },
        crate::ddl::collations::Found::User(key) => {
            let def = engine.active_catalog().collation(&key)?;
            (def.provider, def.locale.clone().unwrap_or_default())
        }
    };
    let language = locale.split(['-', '_']).next().unwrap_or("");
    match provider {
        b'i' => Some(Full {
            icu_words: true,
            turkic: matches!(language.to_ascii_lowercase().as_str(), "tr" | "az"),
        }),
        b'b' if locale.eq_ignore_ascii_case("PG_UNICODE_FAST") => Some(Full {
            icu_words: false,
            turkic: false,
        }),
        _ => None,
    }
}

/// `name(arg)` under `rules`, or `None` when the value is not text.
pub(crate) fn apply(name: &str, v: &Value<'_>, rules: Full) -> Option<Value<'static>> {
    let Value::Text(s) = v else {
        return None;
    };
    let out = match name {
        "upper" => upper(s, rules),
        "lower" => lower(s, rules),
        "casefold" => fold(s, rules),
        _ => initcap(s, rules),
    };
    Some(Value::text(out))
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
