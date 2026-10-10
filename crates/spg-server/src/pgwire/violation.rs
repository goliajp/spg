//! The table a constraint violation is reported on, carried from where the
//! engine's error becomes wire text to where it is sent. The extended
//! protocol passes only the text between the two, and a connection runs
//! on one thread, so the table rides beside it.

use std::cell::RefCell;

use spg_engine::EngineError;

thread_local! {
    static TABLE: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Remember the table `e` is reported on, or that it names none.
pub(super) fn note(e: &EngineError) {
    TABLE.with(|t| *t.borrow_mut() = table_of(e).map(String::from));
}

/// The table the error being sent is reported on, forgotten once read.
pub(super) fn take() -> Option<String> {
    TABLE.with(|t| t.borrow_mut().take())
}

fn table_of(e: &EngineError) -> Option<&str> {
    match e {
        EngineError::OnTable { table, .. } => Some(table),
        EngineError::At { inner, .. } | EngineError::Located { inner, .. } => table_of(inner),
        _ => None,
    }
}

/// PostgreSQL's table and schema fields, which only a constraint violation
/// (class 23) carries: the table the engine reported it on, or else the
/// one the message names, in `public`.
pub(super) fn push_table(body: &mut Vec<u8>, sqlstate: &str, main: &str) {
    let table = take();
    if !sqlstate.starts_with("23") {
        return;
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
        for (code, value) in [(b's', schema), (b'd', name)] {
            body.push(code);
            body.extend_from_slice(value.as_bytes());
            body.push(0);
        }
        return;
    }
    let quoted_after = |marker: &str| -> Option<&str> {
        let rest = &main[main.find(marker)? + marker.len()..];
        rest.strip_prefix('"')?.split('"').next()
    };
    let named = table.as_deref().map(|k| {
        let schema = spg_sql::namespace::schema_of(k);
        let schema = if schema.is_empty() { "public" } else { schema };
        (spg_sql::namespace::relname(k), schema)
    });
    let parsed = || quoted_after("on table ").or_else(|| quoted_after("of relation "));
    if let Some((t, schema)) = named.or_else(|| parsed().map(|t| (t, "public"))) {
        for (code, value) in [(b't', t), (b's', schema)] {
            body.push(code);
            body.extend_from_slice(value.as_bytes());
            body.push(0);
        }
    }
}
