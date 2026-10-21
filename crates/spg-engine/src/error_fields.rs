//! The object fields PostgreSQL attaches to an error: the schema, table,
//! column, constraint and data type it concerns. A client reads them off
//! the wire, and a PL/pgSQL handler through GET STACKED DIAGNOSTICS; both
//! take them from here.

use alloc::string::String;

/// What an error concerns, each field empty where PostgreSQL 18.6 sends
/// none for it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ErrorFields {
    pub schema: Option<String>,
    pub table: Option<String>,
    pub column: Option<String>,
    pub constraint: Option<String>,
    pub datatype: Option<String>,
}

fn quoted_after<'m>(main: &'m str, marker: &str) -> Option<&'m str> {
    let rest = &main[main.find(marker)? + marker.len()..];
    rest.strip_prefix('"')?.split('"').next()
}

/// The fields of an error with `sqlstate` and primary message `main`;
/// `table` is the table key the engine reported it on, when it did.
#[must_use]
pub fn error_fields(sqlstate: &str, main: &str, table: Option<&str>) -> ErrorFields {
    let mut f = ErrorFields::default();
    let q = |m: &str| quoted_after(main, m).map(String::from);
    f.constraint = q("violates unique constraint ")
        .or_else(|| q("violates foreign key constraint "))
        .or_else(|| q("violates check constraint "))
        .or_else(|| q("violates exclusion constraint "))
        // the DDL-time wordings, tried last so the forms above keep their
        // longer match
        .or_else(|| q("check constraint "))
        .or_else(|| q("could not create unique index "));
    f.column = q("null value in column ").or_else(|| {
        main.contains("contains null values")
            .then(|| q("column "))
            .flatten()
    });
    // only a constraint violation (class 23) names its table or domain
    if !sqlstate.starts_with("23") {
        return f;
    }
    // a domain's own constraint names the domain, not a table
    let domain = main
        .strip_prefix("value for domain ")
        .and_then(|r| r.split(" violates ").next())
        .or_else(|| {
            main.strip_prefix("domain ")?
                .strip_suffix(" does not allow null values")
        });
    if let Some(d) = domain {
        let (schema, name) = qualified_parts(d);
        f.schema = Some(schema);
        f.datatype = Some(name);
        return f;
    }
    let named = table.map(|k| {
        let schema = spg_sql::namespace::schema_of(k);
        let schema = if schema.is_empty() { "public" } else { schema };
        (
            String::from(spg_sql::namespace::relname(k)),
            String::from(schema),
        )
    });
    let parsed = || {
        q("on table ")
            .or_else(|| q("of relation "))
            .or_else(|| q("for relation "))
            .map(|t| (t, String::from("public")))
    };
    if let Some((t, schema)) = named.or_else(parsed) {
        f.table = Some(t);
        f.schema = Some(schema);
    }
    f
}

/// Fields a statement named itself (`RAISE … USING TABLE = …`) ride after
/// the message text, each as a unit separator (U+001F), its wire code
/// (`s t c d n`) and the value. NUL would be safer from user text but
/// already separates schema from name in relation keys, which messages
/// show with a dot.
pub const NAMED: char = '\u{1f}';

pub fn write_named(msg: &mut String, code: u8, value: &str) {
    msg.push(NAMED);
    msg.push(char::from(code));
    msg.push_str(value);
}

/// `main` without the fields [`write_named`] put there, and those fields.
#[must_use]
pub fn take_named(main: &str) -> (&str, ErrorFields) {
    let mut f = ErrorFields::default();
    let Some((text, rest)) = main.split_once(NAMED) else {
        return (main, f);
    };
    for part in rest.split(NAMED) {
        let mut chars = part.chars();
        let slot = match chars.next() {
            Some('s') => &mut f.schema,
            Some('t') => &mut f.table,
            Some('c') => &mut f.column,
            Some('d') => &mut f.datatype,
            Some('n') => &mut f.constraint,
            _ => continue,
        };
        *slot = Some(String::from(chars.as_str()));
    }
    (text, f)
}

/// A type's name as a message writes it, `schema.name` or a bare name in
/// `public`, each part maybe double-quoted: its schema and name.
pub(crate) fn qualified_parts(written: &str) -> (String, String) {
    let mut quoted = false;
    let dot = written.char_indices().find(|&(_, c)| {
        quoted ^= c == '"';
        c == '.' && !quoted
    });
    let unquote = |p: &str| {
        p.strip_prefix('"')
            .and_then(|p| p.strip_suffix('"'))
            .map_or_else(|| String::from(p), |p| p.replace("\"\"", "\""))
    };
    match dot {
        Some((i, _)) => (unquote(&written[..i]), unquote(&written[i + 1..])),
        None => (String::from(spg_sql::namespace::PUBLIC), unquote(written)),
    }
}

impl ErrorFields {
    /// These fields, each one missing taken from `other`.
    #[must_use]
    pub fn or(self, other: Self) -> Self {
        Self {
            schema: self.schema.or(other.schema),
            table: self.table.or(other.table),
            column: self.column.or(other.column),
            constraint: self.constraint.or(other.constraint),
            datatype: self.datatype.or(other.datatype),
        }
    }
}

/// An error inside a PL/pgSQL routine that PostgreSQL raises while parsing
/// one of its queries carries that query and the position in it, after
/// the message, its DETAIL and HINT: `\nQUERY:  <position>` [`NAMED`]
/// `<query>`.
pub const QUERY: &str = "\nQUERY:  ";

/// `msg` without the query [`QUERY`] put there, and that query's position
/// and text.
#[must_use]
pub fn take_internal_query(msg: &str) -> (&str, Option<(&str, &str)>) {
    match msg.split_once(QUERY) {
        Some((m, rest)) => (m, rest.split_once(NAMED)),
        None => (msg, None),
    }
}
