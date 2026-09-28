//! `pg_get_triggerdef`.

use spg_storage::Catalog;

use super::*;

/// 8.0.3 — `pg_get_triggerdef`: the CREATE TRIGGER PG prints, measured on
/// 18.6. Events in PG's fixed order (INSERT, DELETE, UPDATE, TRUNCATE)
/// whatever order they were written in; the table always schema-qualified;
/// the function qualified when the search path leaves `public` out; the
/// WHEN predicate in catalog form, doubly parenthesised.
pub(crate) fn trigger_def(cat: &Catalog, oid: i64, qualify: bool) -> Option<alloc::string::String> {
    let index = usize::try_from(oid.checked_sub(OID_TRIGGER_BASE + 1)?).ok()?;
    let t = cat.triggers().get(index)?;
    let has = |ev: &str| t.events.iter().any(|e| e.eq_ignore_ascii_case(ev));
    let mut events: Vec<alloc::string::String> = Vec::new();
    for ev in ["INSERT", "DELETE", "UPDATE", "TRUNCATE"] {
        if !has(ev) {
            continue;
        }
        if ev == "UPDATE" && !t.update_columns.is_empty() {
            events.push(alloc::format!("UPDATE OF {}", t.update_columns.join(", ")));
        } else {
            events.push(alloc::string::String::from(ev));
        }
    }
    let level = if t.for_each.eq_ignore_ascii_case("ROW") {
        "ROW"
    } else {
        "STATEMENT"
    };
    let when = if t.when_condition.trim().is_empty() {
        alloc::string::String::new()
    } else {
        let cols = cat
            .get(&t.table)
            .map(|tb| tb.schema().columns.clone())
            .unwrap_or_default();
        let pred = crate::catalog_deparse::predicate_text(
            &t.when_condition,
            &cols,
            qualify.then_some(cat),
        )
        .unwrap_or_else(|| t.when_condition.clone());
        alloc::format!(" WHEN ({pred})")
    };
    Some(alloc::format!(
        "CREATE TRIGGER {} {} {} ON {}.{} FOR EACH {level}{when} EXECUTE FUNCTION {}()",
        t.name,
        t.timing.to_ascii_uppercase(),
        events.join(" OR "),
        spg_sql::namespace::schema_of(&t.table),
        spg_sql::namespace::bare_of(&t.table),
        match spg_sql::namespace::split_key(&t.function) {
            (schema, name) if qualify || schema != "public" => alloc::format!("{schema}.{name}"),
            (_, name) => alloc::string::String::from(name),
        },
    ))
}
