//! `pg_get_triggerdef`.

use spg_storage::Catalog;

use super::*;

/// 8.0.3 — `pg_get_triggerdef`: the CREATE TRIGGER PG prints, measured on
/// 18.6. Events in PG's fixed order (INSERT, DELETE, UPDATE, TRUNCATE)
/// whatever order they were written in; the table always schema-qualified;
/// the function qualified when the search path leaves `public` out; the
/// WHEN predicate in catalog form, doubly parenthesised.
pub(crate) fn trigger_def(
    cat: &Catalog,
    oid: i64,
    qualify: bool,
    pretty: bool,
) -> Option<alloc::string::String> {
    let numbered = cat.triggers().iter().enumerate().find(|(i, t)| {
        let key = super::ri_triggers::trigger_key(cat, &t.table, &t.name);
        match key.and_then(|k| cat.oid_of(spg_storage::OidClass::Trigger, &k)) {
            Some(o) => i64::from(o) == oid,
            None => i64::try_from(*i).is_ok_and(|i| OID_TRIGGER_BASE + 1 + i == oid),
        }
    });
    let Some((_, t)) = numbered else {
        return super::ri_triggers::definition(cat, oid, qualify, pretty)
            .or_else(|| super::unique_triggers::definition(cat, oid, qualify, pretty));
    };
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
        let names = crate::ddl::stored_names::shown_for_path(&t.when_condition, cat, &cols);
        let pred = crate::catalog_deparse::predicate_text(
            names.as_deref().unwrap_or(&t.when_condition),
            &cols,
            qualify.then_some(cat),
        )
        .unwrap_or_else(|| t.when_condition.clone());
        alloc::format!(" WHEN ({pred})")
    };
    let head = alloc::format!(
        "CREATE TRIGGER {} {} {} ON {}{} FOR EACH {level}{when}",
        t.name,
        t.timing.to_ascii_uppercase(),
        events.join(" OR "),
        relation_shown(&t.table, qualify, !pretty),
        referencing(t),
    );
    if let Some(m) = &t.mysql {
        return Some(alloc::format!("{head} {}", m.body));
    }
    Some(alloc::format!(
        "{head} EXECUTE FUNCTION {}()",
        // bare where the path reaches this very function by its name
        match spg_sql::namespace::split_key(&t.function) {
            (schema, name)
                if cat
                    .functions_on_path(name)
                    .first()
                    .is_some_and(|f| f.schema() == schema) =>
            {
                alloc::string::String::from(name)
            }
            (schema, name) => alloc::format!("{schema}.{name}"),
        },
    ))
}

/// A relation in a trigger's definition: bare where the search path finds
/// it, unless `always` asks for its schema (`ON` outside pretty mode).
pub(crate) fn relation_shown(key: &str, public_hidden: bool, always: bool) -> String {
    let (schema, bare) = spg_sql::namespace::split_key(key);
    if !always && schema == "public" && !public_hidden {
        return String::from(bare);
    }
    alloc::format!("{schema}.{bare}")
}

/// ` REFERENCING OLD TABLE AS x NEW TABLE AS y`, as much as `t` declares.
fn referencing(t: &spg_storage::TriggerDef) -> String {
    let mut out = String::new();
    for (side, name) in [("OLD", &t.old_table), ("NEW", &t.new_table)] {
        if !name.is_empty() {
            out.push_str(if out.is_empty() { " REFERENCING" } else { "" });
            out.push_str(&alloc::format!(" {side} TABLE AS {name}"));
        }
    }
    out
}

/// A `pg_trigger` transition table name: NULL for none.
pub(crate) fn transition_name(name: &str) -> Value<'static> {
    if name.is_empty() {
        Value::Null
    } else {
        Value::text(String::from(name))
    }
}
