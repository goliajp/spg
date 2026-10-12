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
        let (schema, name) = d.split_once('.').unwrap_or(("public", d));
        f.schema = Some(String::from(schema));
        f.datatype = Some(String::from(name));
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
