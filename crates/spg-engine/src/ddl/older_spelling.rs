//! The text of a view or routine body, or an index key, a release before
//! 9.2.0 stored, as the catalog shows it to pg_dump: each collation name
//! that release resolved under a spelling pg_collation does not list
//! (`c`, `de_DE.utf8`) is written as the row it performs (`"C"`,
//! `"de-DE-x-icu"`), so a restore, which resolves names exactly as
//! PostgreSQL 18.6 does, gets the same collations.

use alloc::borrow::Cow;
use alloc::string::String;

use spg_sql::lexer::Token;
use spg_storage::{Catalog, FunctionDef, ViewDef};

use super::collations::builtin;
use crate::collation_catalog::PG_COLLATIONS;

/// The body of `v` as pg_dump reads it.
pub(crate) fn view_body<'a>(cat: &Catalog, v: &'a ViewDef) -> Cow<'a, str> {
    if v.older_release {
        respelled(cat, &v.body)
    } else {
        Cow::Borrowed(&v.body)
    }
}

/// The body of `f` as pg_dump reads it.
pub(crate) fn routine_body(cat: &Catalog, f: &FunctionDef) -> String {
    let lexed = ["sql", "plpgsql"]
        .iter()
        .any(|l| f.language.eq_ignore_ascii_case(l));
    if f.older_release && lexed {
        respelled(cat, &f.body).into_owned()
    } else {
        f.body.clone()
    }
}

/// The ` COLLATE "…"` of an index key keyed under `c`, as pg_dump reads
/// it: only a release before 9.2.0 keyed one under a name pg_collation
/// does not list.
pub(crate) fn collate_clause(cat: &Catalog, c: &str) -> String {
    let made = crate::collate_identity::made_oid(c)
        .and_then(|oid| cat.object_for_oid(spg_storage::OidClass::Collation, oid));
    if let Some(key) = made {
        return alloc::format!(" COLLATE {}", made_name(cat, key));
    }
    alloc::format!(" COLLATE \"{}\"", row_for(cat, c, false).unwrap_or(c))
}

/// A collation `CREATE COLLATION` made, keyed `key`, as PostgreSQL 18.6
/// names it: by its bare name where the search path reaches it first, else
/// with its schema.
fn made_name(cat: &Catalog, key: &str) -> String {
    use spg_sql::namespace::{bare_of, schema_of};
    let quote = crate::eval::strings::pg_quote_ident;
    let bare = bare_of(key);
    let named_in = |s: &String| {
        cat.collations()
            .any(|c| bare_of(&c.key) == bare && cat.in_schema_here(&c.key, s))
    };
    let path = cat.effective_search_path();
    let reached = builtin(bare).is_none()
        && path
            .iter()
            .find(|s| named_in(s))
            .is_some_and(|s| cat.in_schema_here(key, s));
    if reached {
        quote(bare)
    } else {
        alloc::format!("{}.{}", quote(schema_of(key)), quote(bare))
    }
}

/// A text SPG keeps with no mark of the release that stored it (a
/// materialized view's body, a stored expression), as pg_dump reads it:
/// text this release stored passed exact resolution, which leaves every
/// name in it as [`row_for`] finds it, so only an older release's changes.
pub(crate) fn stored_text<'a>(cat: &Catalog, text: &'a str) -> Cow<'a, str> {
    respelled(cat, text)
}

/// `text` with the name after each `COLLATE` written as [`row_for`] finds
/// it; a text that does not lex is left as it is.
fn respelled<'a>(cat: &Catalog, text: &'a str) -> Cow<'a, str> {
    let collate = |w: &[u8]| w.eq_ignore_ascii_case(b"collate");
    if !text.as_bytes().windows(7).any(collate) {
        return Cow::Borrowed(text);
    }
    let Ok((tokens, offsets)) = spg_sql::lexer::tokenize_stored_with_offsets(text) else {
        return Cow::Borrowed(text);
    };
    let mut out = String::new();
    let mut copied = 0;
    for (i, t) in tokens.iter().enumerate() {
        if !matches!(t, Token::Ident(w) if w == "collate") {
            continue;
        }
        let (in_catalog, at) = match (tokens.get(i + 1), tokens.get(i + 2)) {
            (Some(Token::Ident(s) | Token::QuotedIdent(s)), Some(Token::Dot)) => {
                if s != "pg_catalog" {
                    continue;
                }
                (true, i + 3)
            }
            _ => (false, i + 1),
        };
        let name = match tokens.get(at) {
            Some(Token::Ident(s) | Token::QuotedIdent(s)) => s,
            _ => continue,
        };
        if [i + 1, at].into_iter().any(|i| {
            text.as_bytes()[offsets[i]..]
                .get(..3)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"u&\""))
        }) {
            continue;
        }
        let Some(row) = row_for(cat, name, in_catalog) else {
            continue;
        };
        let start = offsets[at];
        out.push_str(&text[copied..start]);
        out.push_str(&spg_sql::keywords::quote(row));
        copied = start + name_len(&text[start..]);
    }
    if copied == 0 {
        return Cow::Borrowed(text);
    }
    out.push_str(&text[copied..]);
    Cow::Owned(out)
}

/// The bytes the identifier at the start of `rest` spans, quoted or not.
fn name_len(rest: &str) -> usize {
    let Some(quoted) = rest.strip_prefix('"') else {
        return rest
            .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
            .unwrap_or(rest.len());
    };
    let mut i = 0;
    loop {
        match quoted[i..].find('"') {
            Some(j) if quoted[i + j + 1..].starts_with('"') => i += j + 2,
            Some(j) => return i + j + 2,
            None => return rest.len(),
        }
    }
}

/// The pg_collation row `name` names as releases before 9.2.0 resolved
/// it, when it does not name it exactly: a row differing in case (`c`), a
/// libc locale's other UTF-8 spelling (`en_US.UTF-8`), or an ICU locale
/// spelled the POSIX way (`de_DE.utf8`). A collation a user made, and
/// MySQL's and SPG's spellings, are kept.
fn row_for(cat: &Catalog, name: &str, in_catalog: bool) -> Option<&'static str> {
    let made = || {
        cat.collations()
            .any(|c| spg_sql::namespace::bare_of(&c.key) == name)
    };
    if builtin(name).is_some() || (!in_catalog && made()) {
        return None;
    }
    let lc = name.to_ascii_lowercase();
    let foreign = spg_sql::charset::is_mysql_collation(&lc)
        || matches!(lc.as_str(), "binary" | "case_insensitive" | "nocase");
    if foreign || !crate::collate::is_builtin(name) {
        return None;
    }
    let base = |s: &str| String::from(s.split(['.', '@']).next().unwrap_or(s));
    let tag = base(name).replace('_', "-");
    let lang = tag.split('-').next().unwrap_or(&tag);
    let rows = || (PG_COLLATIONS.iter().map(|r| r.1)).filter(|r| builtin(r).is_some());
    let icu = |t: &str| {
        rows().find(|r| (r.strip_suffix("-x-icu")).is_some_and(|b| b.eq_ignore_ascii_case(t)))
    };
    rows()
        .find(|r| r.eq_ignore_ascii_case(name))
        .or_else(|| rows().find(|r| crate::collate::names::same_utf8_locale(r, name)))
        .or_else(|| rows().find(|r| base(r).eq_ignore_ascii_case(&base(name))))
        .or_else(|| icu(&tag))
        .or_else(|| icu(lang))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_spelling_is_written_as_its_row_and_a_unicode_name_is_left() {
        let cat = Catalog::new();
        let older = "SELECT a COLLATE c, b COLLATE pg_catalog.\"de_DE.utf8\" FROM t";
        assert_eq!(
            stored_text(&cat, older),
            "SELECT a COLLATE \"C\", b COLLATE pg_catalog.\"de-DE-x-icu\" FROM t"
        );
        // keep Unicode-escaped names as written in old definitions
        for text in [
            "SELECT a COLLATE U&\"c\" FROM t",
            "SELECT a COLLATE u&\"\\0063\" FROM t",
            r#"SELECT a COLLATE U&"!0063" UESCAPE '!' FROM t"#,
            r#"SELECT a COLLATE U&"pg_catalog".c FROM t"#,
            "SELECT a COLLATE \"C\" FROM t",
        ] {
            assert!(
                matches!(stored_text(&cat, text), Cow::Borrowed(_)),
                "{text}"
            );
        }
    }
}
