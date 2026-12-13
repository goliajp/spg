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
        .or_else(|| q("violates RESTRICT setting of foreign key constraint "))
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
/// the message text, each as [`FIELD`], its wire code (`s t c d n`) and the
/// value.
pub const NAMED: char = '\u{1f}';

/// What starts each named field: NUL, which no text a client sends holds
/// (a RAISE message may hold a unit separator), then [`NAMED`].
pub(crate) const FIELD: &str = "\0\u{1f}";

/// `msg` with its relation keys shown dotted
/// ([`spg_sql::namespace::shown_keys`]), the NUL of each [`FIELD`] kept.
pub(crate) fn shown_keys(msg: String) -> String {
    if !msg.contains(FIELD) {
        return spg_sql::namespace::shown_keys(msg);
    }
    let parts: alloc::vec::Vec<String> = msg
        .split(FIELD)
        .map(|p| spg_sql::namespace::shown_keys(String::from(p)))
        .collect();
    parts.join(FIELD)
}

pub fn write_named(msg: &mut String, code: u8, value: &str) {
    msg.push_str(FIELD);
    msg.push(char::from(code));
    msg.push_str(value);
}

/// `main` without the fields [`write_named`] put there, and those fields.
#[must_use]
pub fn take_named(main: &str) -> (&str, ErrorFields) {
    let mut f = ErrorFields::default();
    let Some((text, rest)) = main.split_once(FIELD) else {
        return (main, f);
    };
    for part in rest.split(FIELD) {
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

/// An error as PostgreSQL's ErrorResponse carries it: the message, and the
/// rest in fields of their own, SPG's layer names gone. The server writes
/// these on the wire; an in-process client reads them here.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WireError {
    pub sqlstate: String,
    pub message: String,
    pub detail: Option<String>,
    pub hint: Option<String>,
    pub context: Option<String>,
    /// The query an error inside a routine was raised parsing: its position
    /// and its text.
    pub internal: Option<(String, String)>,
    pub fields: ErrorFields,
}

impl WireError {
    /// `e` as a client is told it.
    #[must_use]
    pub fn of(e: &crate::EngineError) -> Self {
        let (code, msg) = crate::sqlstate::error_to_wire(e);
        Self::from_text(&code, &msg, reported_table(e))
    }

    /// The error with `sqlstate` and the engine's text `msg`; `table` is the
    /// key of the table it was reported on, when it was.
    #[must_use]
    pub fn from_text(sqlstate: &str, msg: &str, table: Option<&str>) -> Self {
        // contexts nested one in another are lines of one field, innermost first
        let (msg, context) = match msg.split_once("\nCONTEXT:  ") {
            Some((m, c)) => (m, Some(c.replace("\nCONTEXT:  ", "\n"))),
            None => (msg, None),
        };
        let (msg, internal) = take_internal_query(msg);
        let (main, detail, hint) = crate::sqlstate::split_detail_and_hint(msg);
        let (main, named) = take_named(main);
        // `unsupported: ` says something to a client only in the generic 42000
        let shown = strip_layer_prefixes(main, sqlstate != "42000");
        Self {
            sqlstate: String::from(sqlstate),
            message: String::from(crate::sqlstate::without_table_suffix(sqlstate, shown)),
            detail: detail.map(String::from),
            hint: hint.map(String::from),
            context,
            internal: internal.map(|(p, q)| (String::from(p), String::from(q))),
            fields: named.or(error_fields(sqlstate, main, table)),
        }
    }
}

fn reported_table(e: &crate::EngineError) -> Option<&str> {
    match e {
        crate::EngineError::OnTable { table, .. } => Some(table),
        crate::EngineError::At { inner, .. }
        | crate::EngineError::Located { inner, .. }
        | crate::EngineError::Unlocated { inner } => reported_table(inner),
        _ => None,
    }
}

/// `msg` without the names of SPG's own layers (`storage: `, `eval: `, …),
/// which are no part of PostgreSQL's words, and without `unsupported: `
/// when `peel_unsupported`.
#[must_use]
pub fn strip_layer_prefixes(msg: &str, peel_unsupported: bool) -> &str {
    let mut m = msg;
    loop {
        let next = peel_unsupported
            .then(|| m.strip_prefix("unsupported: "))
            .flatten()
            .or_else(|| m.strip_prefix("storage: "))
            .or_else(|| m.strip_prefix("eval: "))
            .or_else(|| m.strip_prefix("type mismatch: "))
            // a duplicate object rides StorageError::Corrupt, whose Display
            // adds this; a caller that got this far recognised the error
            .or_else(|| m.strip_prefix("corrupt on-disk format: "))
            .or_else(|| m.strip_prefix("parse: "))
            .or_else(|| m.strip_prefix("lex: "));
        match next {
            Some(n) => m = n,
            None => return m,
        }
    }
}
