//! The sequence a name in text means. PostgreSQL keeps a `regclass`
//! constant of a default or a view as an OID, so it means the sequence it
//! was made for whatever the search path is and whatever is made later.
//! Here the constant is text: it is stored with its schema, read back by
//! that, and shown as the session's path needs it.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, Expr, Literal};
use spg_sql::keywords::quote;
use spg_sql::lexer::{Dialect, Token, tokenize_with_offsets};
use spg_sql::namespace::{
    SEP, bare_of, database_key, database_of, is_qualified, key_from_text, qualified_key, schema_of,
    sibling_key,
};
use spg_storage::Catalog;

use super::implicit_sequences;

/// The name in `key`, a temporary relation's without the session's prefix.
pub(crate) fn logical_name(key: &str) -> &str {
    let bare = bare_of(key);
    (bare.strip_prefix(Catalog::TEMP_NAME_MARKER))
        .and_then(|rest| rest.split_once("__"))
        .map_or(bare, |(_, name)| name)
}

/// The prefix of the session whose temporary relation `key` is.
pub(crate) fn temp_prefix(key: &str) -> Option<&str> {
    let bare = bare_of(key);
    (bare.starts_with(Catalog::TEMP_NAME_MARKER))
        .then(|| &bare[..bare.len() - logical_name(key).len()])
}

/// `key` as stored text names it: with its schema, a session's temporary
/// sequence alone bare.
pub(crate) fn bound_name(key: &str) -> String {
    if temp_prefix(key).is_some() {
        return quote(logical_name(key));
    }
    alloc::format!("{}.{}", quote(schema_of(key)), quote(bare_of(key)))
}

/// `nextval('…'::regclass)` on the sequence keyed `key`, as a default holds it.
pub(crate) fn nextval_default(key: &str) -> String {
    let name = bound_name(key).replace('\'', "''");
    alloc::format!("nextval('{name}'::regclass)")
}

/// The keys `text` can be read as and whether each carries a schema: as SQL
/// reads a name, an unquoted one in lower case, then as it stands, which is
/// how a release before 9.2 wrote one.
fn readings(text: &str) -> Vec<(String, bool)> {
    let plain = || (key_from_text(text), text.contains('.'));
    let simple = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_';
    if text.bytes().all(simple) {
        return alloc::vec![plain()];
    }
    if text.contains(SEP) {
        return alloc::vec![(String::from(text), false)];
    }
    let mut out: Vec<(String, bool)> = (crate::eval::relation_name::key(text).ok())
        .into_iter()
        .collect();
    if !text.contains('"') || out.is_empty() {
        out.push(plain());
        out.dedup();
    }
    out
}

/// The key a name written in a string stands for, and whether it carries a schema.
pub(crate) fn key_in_text(text: &str) -> (String, bool) {
    readings(text).swap_remove(0)
}

const EXACT: &str = "\0public\0";

/// `key` as a look-up by name finds that very sequence: `public`'s key is
/// the bare name, which finds the session's temporary sequence of that name
/// first.
pub(crate) fn exact<'k>(cat: &Catalog, key: &'k str) -> Cow<'k, str> {
    let hidden = !is_qualified(key)
        && (cat.temp_name_for(key)).is_some_and(|t| cat.sequences_all().contains_key(&t));
    if hidden {
        Cow::Owned(alloc::format!("{EXACT}{key}"))
    } else {
        Cow::Borrowed(key)
    }
}

/// The key of the sequence `nextval('…')` names: a written schema is final
/// (`public.q` is `public`'s even behind another schema's `q`), a bare name
/// goes along the search path.
pub(crate) fn sequence_written_in(cat: &Catalog, text: &str) -> String {
    let read = readings(text);
    if let Some(key) = read.iter().find_map(|(k, q)| written(cat, k, *q)) {
        return exact(cat, &key).into_owned();
    }
    let (key, qualified) = &read[0];
    if *qualified {
        // in this database, a created one's keys carrying it
        return cat.in_this_database(key).into_owned();
    }
    cat.sequence_key_on_path(key)
}

fn written(cat: &Catalog, key: &str, qualified: bool) -> Option<String> {
    let found = if qualified {
        cat.in_this_database(key).into_owned()
    } else {
        cat.sequence_key_on_path(key)
    };
    if cat.sequences_all().contains_key(&found) {
        return Some(found);
    }
    // a serial column's sequence is made at its first draw; until then it
    // is found among the columns' sequences
    let implicit = implicit_sequences(cat);
    let implied = |k: &String| implicit.iter().any(|d| d.name == *k);
    if qualified {
        return implied(&found).then_some(found);
    }
    cat.effective_search_path()
        .iter()
        .map(|schema| qualified_key(schema, key))
        .find(implied)
}

/// The sequence `text` means in what is stored for relation `at`, of
/// database `db`. Text a release before 9.2 stored without a schema does
/// not say which one it meant: `public`'s is taken, as that release took
/// it, then the one beside the relation, then what the path reaches.
pub(crate) fn sequence_stored_in(
    cat: &Catalog,
    text: &str,
    at: &str,
    db: Option<&str>,
) -> Option<String> {
    let here = |key: &str| match db {
        Some(db) => database_key(db, schema_of(key), bare_of(key)),
        None => String::from(key),
    };
    let mut read = readings(text);
    // what such a release wrote for `"Q"`
    if !text.contains('"') {
        read.reverse();
    }
    let mut places = Vec::new();
    for (key, qualified) in &read {
        if *qualified {
            places.push(here(key));
        } else if let Some(prefix) = temp_prefix(at) {
            places.push(alloc::format!("{prefix}{key}"));
        } else {
            places.push(here(key));
            places.push(sibling_key(at, key));
            places.push(cat.sequence_key_on_path(key));
        }
    }
    let made = (places.iter()).position(|k| cat.sequences_all().contains_key(k));
    let found = made.or_else(|| {
        let implicit = implicit_sequences(cat);
        (places.iter()).position(|k| implicit.iter().any(|d| d.name == *k))
    })?;
    Some(places.swap_remove(found))
}

/// The database whose sequences the text of relation `at` names.
fn database_at(cat: &Catalog, at: &str) -> Option<String> {
    if temp_prefix(at).is_some() {
        return cat.effective_database();
    }
    database_of(at).map(String::from)
}

/// The sequence a `nextval` default names, and whether as text, looked up
/// at each use (`nextval('s'::text)`).
pub(crate) fn nextval_name(default_text: &str) -> Option<(Cow<'_, str>, bool)> {
    let stored = (default_text.strip_prefix("nextval('"))
        .and_then(|t| t.strip_suffix("'::regclass)"))
        .filter(|t| !t.contains('\''));
    if let Some(name) = stored {
        return Some((Cow::Borrowed(name), false));
    }
    let Ok(Expr::FunctionCall { name, mut args, .. }) =
        spg_sql::parser::parse_expression(default_text)
    else {
        return None;
    };
    if !name.eq_ignore_ascii_case("nextval") || args.is_empty() {
        return None;
    }
    let mut arg = args.swap_remove(0);
    let mut as_text = false;
    loop {
        match arg {
            Expr::Literal(Literal::String(s)) => return Some((Cow::Owned(s), as_text)),
            Expr::Cast { expr, target } => {
                as_text |= !matches!(target, CastTarget::RegClass);
                arg = *expr;
            }
            _ => return None,
        }
    }
}

/// The key of the sequence a default, `text` as the session is shown it, names.
pub(crate) fn shown_in_default(cat: &Catalog, text: &str) -> Option<String> {
    let (name, as_text) = nextval_name(text)?;
    (!as_text).then(|| sequence_written_in(cat, &name))
}

/// The key of the sequence the default `text` of a column of relation `at`
/// always draws from; a name given as text means none in particular.
pub(crate) fn default_sequence(cat: &Catalog, text: &str, at: &str) -> Option<String> {
    let (name, as_text) = nextval_name(text)?;
    if as_text {
        return None;
    }
    sequence_stored_in(cat, &name, at, database_at(cat, at).as_deref())
}

fn is_accessor(function: &str) -> bool {
    ["nextval", "currval", "setval"]
        .iter()
        .any(|n| function.eq_ignore_ascii_case(n))
}

/// The name `e` gives as a `regclass` constant that can be a sequence's.
fn constant(e: &mut Expr) -> Option<&mut String> {
    let arg = match e {
        Expr::FunctionCall { name, args, .. } if is_accessor(name) => args.first_mut()?,
        Expr::Cast {
            expr,
            target: CastTarget::RegClass,
        } => &mut **expr,
        _ => return None,
    };
    match arg {
        Expr::Literal(Literal::String(s)) => Some(s),
        _ => None,
    }
}

/// `name` with the schema of the sequence it reaches now.
pub(crate) fn bound(cat: &Catalog, name: &str) -> Option<String> {
    let key = sequence_written_in(cat, name);
    let key = key.strip_prefix(EXACT).unwrap_or(&key);
    let made = cat.sequences_all().contains_key(key);
    (made || implicit_sequences(cat).iter().any(|d| d.name == key)).then(|| bound_name(key))
}

/// Bind `e`, part of an expression being stored, when it names a sequence.
pub(crate) fn bind_node(e: &mut Expr, cat: &Catalog) {
    if let Some(name) = constant(e)
        && let Some(now) = bound(cat, name)
    {
        *name = now;
    }
}

/// The sequence keyed `key` as PostgreSQL shows it: bare when the path
/// reaches it by that name.
fn shown_name(cat: &Catalog, key: &str) -> String {
    let bare = bare_of(key);
    if temp_prefix(key).is_none() && cat.path_key(bare).as_deref() == Some(key) {
        return quote(bare);
    }
    bound_name(key)
}

/// The default of a serial column that counts in the sequence keyed `key`,
/// as PostgreSQL shows it.
pub(crate) fn shown_default(cat: &Catalog, key: &str) -> String {
    let name = shown_name(cat, key).replace('\'', "''");
    alloc::format!("nextval('{name}'::regclass)")
}

/// Write the sequence `e` names as `cat`'s path needs it.
pub(crate) fn write_node(e: &mut Expr, cat: &Catalog) {
    if let Some(name) = constant(e) {
        let key = sequence_written_in(cat, name);
        let key = key.strip_prefix(EXACT).unwrap_or(&key);
        if cat.sequences_all().contains_key(key) {
            *name = shown_name(cat, key);
        }
    }
    if let Expr::FunctionCall { name, args, .. } = e
        && is_accessor(name)
        && let Some(arg) = args.first_mut()
        && matches!(
            arg,
            Expr::Cast {
                target: CastTarget::Text,
                ..
            }
        )
    {
        // the cast PostgreSQL puts over a name given as text
        let text = core::mem::replace(arg, Expr::Literal(Literal::Null));
        *arg = Expr::Cast {
            expr: alloc::boxed::Box::new(text),
            target: CastTarget::RegClass,
        };
    }
}

/// `text`, an expression or a statement, with the sequences it names bound.
pub(crate) fn bind_text(cat: &Catalog, text: String) -> String {
    renamed_in(&text, &|name| bound(cat, name)).unwrap_or(text)
}

/// `text`, an expression or a statement, with each `regclass` constant that
/// `now` gives a name for written so; `None` when none is. A name given as
/// text (`nextval('s'::text)`) is looked up when it is used, as on
/// PostgreSQL, and stays.
pub(crate) fn renamed_in(text: &str, now: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    if !(lower.contains("val(") || lower.contains("regclass")) {
        return None;
    }
    let (tokens, offsets) = tokenize_with_offsets(text, Dialect::PG).ok()?;
    let word = |i: usize, w: &[&str]| matches!(tokens.get(i), Some(Token::Ident(t)) if w.contains(&t.as_str()));
    let mut out = String::new();
    let mut copied = 0;
    for (i, token) in tokens.iter().enumerate() {
        let Token::String(written) = token else {
            continue;
        };
        let cast = tokens.get(i + 1) == Some(&Token::DoubleColon);
        let argument = i >= 2
            && tokens[i - 1] == Token::LParen
            && word(i - 2, &["nextval", "currval", "setval"])
            && !cast;
        if !(argument || (cast && word(i + 2, &["regclass"]))) {
            continue;
        }
        let start = offsets[i];
        let (Some(name), Some(len)) = (now(written), quoted_len(&text[start..])) else {
            continue;
        };
        out.push_str(&text[copied..start]);
        out.push_str(&alloc::format!("'{}'", name.replace('\'', "''")));
        copied = start + len;
    }
    if copied == 0 {
        return None;
    }
    out.push_str(&text[copied..]);
    Some(out)
}

/// The length of the quoted string `text` begins with.
fn quoted_len(text: &str) -> Option<usize> {
    let mut rest = text.strip_prefix('\'')?.char_indices().peekable();
    while let Some((i, c)) = rest.next() {
        if c == '\'' && rest.next_if(|(_, n)| *n == '\'').is_none() {
            return Some(i + 2);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_regclass_constant_is_written_again_and_a_text_is_not() {
        let name = |t: &str| {
            let named = ["s", "public.s"].contains(&t);
            named.then(|| String::from("public.\"It's \"\"me\"\"\""))
        };
        let now = |t: &str| renamed_in(t, &name);
        assert_eq!(
            now("('s'::text || nextval('s'::regclass))").as_deref(),
            Some("('s'::text || nextval('public.\"It''s \"\"me\"\"\"'::regclass))")
        );
        assert_eq!(
            now("setval('public.s', 4) + currval('other')").as_deref(),
            Some("setval('public.\"It''s \"\"me\"\"\"', 4) + currval('other')")
        );
        assert_eq!(now("nextval(('s'::text)::regclass)"), None);
        assert_eq!(now("nextval('s'::text)"), None);
        assert_eq!(now("nextval('sc.s'::regclass)"), None);
    }

    #[test]
    fn a_default_names_its_sequence_as_a_constant_or_as_text() {
        let read = |t: &'static str| nextval_name(t).map(|(n, x)| (n.into_owned(), x));
        let named = |n: &str, x: bool| Some((String::from(n), x));
        assert_eq!(read("nextval('a.s'::regclass)"), named("a.s", false));
        assert_eq!(read("nextval('it''s'::regclass)"), named("it's", false));
        assert_eq!(read("NEXTVAL('s')"), named("s", false));
        assert_eq!(read("nextval('s'::text)"), named("s", true));
        assert_eq!(read("nextval(('s'::text)::regclass)"), named("s", true));
        assert_eq!(read("(1 + nextval('s'::regclass))"), None);
    }
}
