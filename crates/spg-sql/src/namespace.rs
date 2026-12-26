//! A relation's schema, and the key it is stored under.
//!
//! A relation belongs to a schema, and the two travel together as
//! one string — the KEY — so every map that is keyed by a relation name
//! (the catalog itself, the dirty set, the sequence / view / index /
//! comment / owner / ACL registries, a foreign key's target, the WAL and
//! the audit log) carries the schema for free.
//!
//! The separator is NUL, which cannot occur in an identifier: PostgreSQL
//! rejects it because its identifiers are C strings, and [the lexer]
//! rejects it here for the same reason. So a key is unambiguous, and a
//! key that reaches a client because some reader forgot to split it
//! arrives visibly broken rather than plausibly wrong.
//!
//! `public` keeps the bare name. A database that never names another
//! schema is keyed exactly as it was before this, which is what lets an
//! existing catalog file load unchanged.
//!
//! [the lexer]: crate::lexer

use alloc::string::{String, ToString};

/// The byte between a schema and a relation name inside a key.
pub const SEP: char = '\0';

/// The schema a relation belongs to when nothing says otherwise.
pub const PUBLIC: &str = "public";

/// The schemas whose qualifier is not part of a relation's identity:
/// `public` is the default one, and the two catalog schemas are answered
/// by the synthesised relations, which have one name each.
#[must_use]
pub fn qualifier_is_implicit(schema: &str) -> bool {
    schema.eq_ignore_ascii_case(PUBLIC)
        || schema.eq_ignore_ascii_case("pg_catalog")
        || schema.eq_ignore_ascii_case("information_schema")
}

/// The key a relation named `name` in `schema` is stored under.
#[must_use]
pub fn qualified_key(schema: &str, name: &str) -> String {
    if qualifier_is_implicit(schema) {
        return name.to_string();
    }
    let mut out = String::with_capacity(schema.len() + 1 + name.len());
    out.push_str(schema);
    out.push(SEP);
    out.push_str(name);
    out
}

/// 9.0.0 (C8) — the key for a relation in a database of its own, one
/// level above the schema. A database made by `CREATE DATABASE` owns its
/// relations; the datadir's own database keeps the shorter key, so
/// nothing that exists today is re-keyed.
#[must_use]
pub fn database_key(database: &str, schema: &str, name: &str) -> String {
    // a user relation in information_schema stays there, as in the datadir's own
    let implicit = schema.eq_ignore_ascii_case(PUBLIC) || schema.eq_ignore_ascii_case("pg_catalog");
    let schema = if implicit { PUBLIC } else { schema };
    let mut out = String::with_capacity(database.len() + schema.len() + name.len() + 2);
    out.push_str(database);
    out.push(SEP);
    out.push_str(schema);
    out.push(SEP);
    out.push_str(name);
    out
}

/// The key of `name` beside the object keyed `key`: its database and schema.
#[must_use]
pub fn sibling_key(key: &str, name: &str) -> String {
    match database_of(key) {
        Some(db) => database_key(db, schema_of(key), name),
        None => qualified_key(schema_of(key), name),
    }
}

/// The database a key belongs to, or `None` for the datadir's own.
#[must_use]
pub fn database_of(key: &str) -> Option<&str> {
    let (first, rest) = key.split_once(SEP)?;
    rest.contains(SEP).then_some(first)
}

/// The schema and the bare name inside a key. An unqualified key belongs
/// to [`PUBLIC`]; a three-part key names its database first.
#[must_use]
pub fn split_key(key: &str) -> (&str, &str) {
    match key.split_once(SEP) {
        Some((first, rest)) => match rest.split_once(SEP) {
            // database, schema, name
            Some((schema, name)) => (schema, name),
            None => (first, rest),
        },
        None => (PUBLIC, key),
    }
}

/// The schema part of a key.
#[must_use]
pub fn schema_of(key: &str) -> &str {
    split_key(key).0
}

/// The key a name stands for when no object answers to it: itself when
/// it carries a schema, else `\0name`, which nothing is stored under and
/// which shows as the bare name. A bare name the path does not reach must
/// not fall back to `public`'s object, whose key is that bare name.
#[must_use]
pub fn unreached_key(name: &str) -> String {
    if is_qualified(name) {
        return name.to_string();
    }
    alloc::format!("{SEP}{name}")
}

/// The bare name inside a key — what a client is shown, and what
/// `pg_class.relname` answers.
#[must_use]
pub fn bare_of(key: &str) -> &str {
    split_key(key).1
}

/// A type an extension brings, which this engine has built in: written
/// with a schema it is the schema the extension was installed in, so the
/// name still means the built-in type.
#[must_use]
pub fn is_extension_type(name: &str) -> bool {
    [
        "citext",
        "hstore",
        "ltree",
        "vector",
        "halfvec",
        "sparsevec",
        "geometry",
        "geography",
        "cube",
        "lo",
    ]
    .iter()
    .any(|p| p.eq_ignore_ascii_case(name))
}

/// True when the key names a relation outside `public`.
#[must_use]
pub fn is_qualified(key: &str) -> bool {
    key.contains(SEP)
}

/// A relation's own name (`relname`), without its schema, whether `name` is a
/// key (`s\0t`) or written out (`s.t`): PostgreSQL's messages about a
/// relation's columns, constraints and rows name it so.
#[must_use]
pub fn relname(name: &str) -> &str {
    let bare = bare_of(name);
    bare.rsplit_once('.').map_or(bare, |(_, n)| n)
}

/// What the name of a table a statement makes for its own run starts with.
/// No relation is given a name that does.
const STATEMENT: &str = "__spg_\u{1}";

/// The name of a table a statement makes for its own run: what it is for
/// (`kind`) and the name it is read by.
#[must_use]
pub fn statement_name(kind: &str, name: &str) -> String {
    alloc::format!("{STATEMENT}{kind}\u{1}{name}")
}

/// Whether `name` is a [`statement_name`], or could be taken for one.
#[must_use]
pub fn is_statement_name(name: &str) -> bool {
    name.starts_with(STATEMENT)
}

/// The name a statement's table is read by, any other name as it is.
#[must_use]
pub fn read_by(name: &str) -> &str {
    (name.strip_prefix(STATEMENT))
        .and_then(|rest| rest.split_once('\u{1}'))
        .map_or(name, |(_, n)| n)
}

/// How a key is written in a sentence a client reads: `sa.t` for a
/// relation in another schema, `t` for one in `public`. PostgreSQL
/// writes the qualifier the same way (`relation "sa.t" does not exist`).
#[must_use]
pub fn display_key(key: &str) -> String {
    let (schema, name) = split_key(key);
    // `\0t` is a bare name the search path does not reach; a created database's
    // key always spells `public`
    let created = database_of(key).is_some_and(|d| !d.is_empty());
    if schema.is_empty() || (schema == PUBLIC && (created || !key.contains(SEP))) {
        return name.to_string();
    }
    alloc::format!("{schema}.{name}")
}

/// A message with relation keys in it, each shown with the dot it was
/// written with.
#[must_use]
pub fn shown_keys(msg: String) -> String {
    if msg.contains(SEP) {
        return msg.replace(SEP, ".");
    }
    msg
}

/// A key as a name the client wrote with its schema: `schema\0name`
/// for `public`'s objects too, whose key is the bare name.
#[must_use]
pub fn written_key(key: &str) -> String {
    let (schema, name) = split_key(key);
    let mut out = String::with_capacity(schema.len() + 1 + name.len());
    out.push_str(schema);
    out.push(SEP);
    out.push_str(name);
    out
}

/// A relation key as SQL a parser reads back to the same relation, the
/// way the client wrote it: with its schema when one was written (so
/// `public.t` stays `public`'s table whatever the search path says), bare
/// when none was (so it resolves along the path, as the original did).
/// Quoted where the name needs it, so `"MixedCase"` keeps its case.
#[must_use]
pub fn written_sql(key: &str, written_qualified: bool) -> String {
    if written_qualified && !is_qualified(key) {
        return alloc::format!("{PUBLIC}.{}", crate::ast::quote_ident(key));
    }
    crate::ast::quote_ident(key)
}

/// The key a relation name written in a string resolves to, the inverse
/// of [`display_key`]: `nextval('sa.s')`, `'sa.t'::regclass`.
#[must_use]
pub fn key_from_text(text: &str) -> String {
    let trimmed = text.trim();
    match trimmed.rsplit_once('.') {
        Some((schema, name)) => qualified_key(schema.trim_matches('"'), name.trim_matches('"')),
        None => trimmed.trim_matches('"').to_string(),
    }
}

/// Do two keys name the same object, a written `public` aside?
#[must_use]
pub fn same_key(a: &str, b: &str) -> bool {
    let stored = |k: &str| qualified_key(schema_of(k), bare_of(k));
    stored(a) == stored(b)
}

/// The key a relation written as `schema.name` is handed over under: a
/// written `public`, `pg_catalog` or `information_schema` stays written
/// (`pg_catalog\0t`), a key nothing is stored under, so the engine binds
/// it to that schema exactly and can tell a system relation from a user one.
#[must_use]
pub fn written_relation_key(schema: &str, name: &str) -> String {
    if !matches!(schema, PUBLIC | "pg_catalog" | "information_schema") {
        return qualified_key(schema, name);
    }
    let mut out = String::with_capacity(schema.len() + 1 + name.len());
    out.push_str(schema);
    out.push(SEP);
    out.push_str(name);
    out
}

/// [`key_from_text`] keeping a written `public.`, for a lookup that must
/// not go along the search path.
#[must_use]
pub fn written_key_from_text(text: &str) -> String {
    match text.trim().rsplit_once('.') {
        Some((schema, name)) if schema.trim_matches('"') == PUBLIC => {
            written_key(name.trim_matches('"'))
        }
        _ => key_from_text(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_statement_name_shows_what_it_is_read_by() {
        for read in ["b", "x.b", "x\u{1}b", ""] {
            let name = statement_name("with_1", read);
            assert!(is_statement_name(&name));
            assert_eq!(read_by(&name), read);
            // it stands in SQL text as any quoted name
            let text = alloc::format!("SELECT i FROM {}", crate::ast::quote_ident(&name));
            let parsed = crate::parser::parse_statement(&text).unwrap();
            assert_eq!(alloc::format!("{parsed}"), text);
        }
        for other in ["__spg_stmt", "b", "\u{1}b", "x__spg_\u{1}with\u{1}b"] {
            assert!(!is_statement_name(other), "{other:?}");
            assert_eq!(read_by(other), other);
        }
    }

    #[test]
    fn public_keeps_the_bare_name() {
        assert_eq!(qualified_key("public", "t"), "t");
        assert_eq!(qualified_key("PUBLIC", "t"), "t");
        assert_eq!(qualified_key("pg_catalog", "pg_class"), "pg_class");
    }

    #[test]
    fn another_schema_travels_with_the_name() {
        let k = qualified_key("sa", "t");
        assert_eq!(split_key(&k), ("sa", "t"));
        assert_eq!(display_key(&k), "sa.t");
        assert!(is_qualified(&k));
    }

    #[test]
    fn a_database_key_carries_three_parts() {
        let k = database_key("c8a", "public", "t");
        assert_eq!(database_of(&k), Some("c8a"));
        assert_eq!(split_key(&k), ("public", "t"));
        // public's objects are written bare, as in the datadir's own database
        assert_eq!(display_key(&k), "t");
        let s = database_key("c8a", "sa", "t");
        assert_eq!(database_of(&s), Some("c8a"));
        assert_eq!(split_key(&s), ("sa", "t"));
        // A two-part key is a schema, not a database.
        let two = qualified_key("sa", "t");
        assert_eq!(database_of(&two), None);
    }

    #[test]
    fn a_name_with_a_dot_in_it_is_not_a_qualified_key() {
        // `CREATE TABLE "a.b"` is one relation named `a.b` in the search
        // path, which is why the separator is not a dot.
        let k = qualified_key("public", "a.b");
        assert_eq!(split_key(&k), ("public", "a.b"));
        assert!(!is_qualified(&k));
    }

    #[test]
    fn a_written_name_round_trips_through_its_key() {
        assert_eq!(key_from_text("t"), "t");
        assert_eq!(key_from_text("public.t"), "t");
        assert_eq!(key_from_text("pg_catalog.pg_class"), "pg_class");
        assert_eq!(key_from_text("sa.s"), qualified_key("sa", "s"));
        assert_eq!(key_from_text("\"sa\".\"s\""), qualified_key("sa", "s"));
        assert_eq!(display_key(&key_from_text("sa.s")), "sa.s");
    }
}
