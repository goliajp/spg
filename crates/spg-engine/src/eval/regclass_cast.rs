//! A value cast to `regclass`. A name is looked up in the catalog, which
//! walks it, so a statement keeps each name it cast: a constant like
//! `'pg_extension'::regclass` in a correlated subquery was looked up again
//! for every row of every run, which made one of pg_dump's queries take
//! minutes.

use alloc::string::String;

use spg_storage::{Catalog, Value};

use super::{EvalContext, EvalError, regclass_oid_for, relation_name};

/// `v` cast to regclass, or `None` for the cast the caller goes on with.
pub(super) fn regclass(
    v: &Value<'_>,
    ctx: &EvalContext<'_>,
) -> Result<Option<Value<'static>>, EvalError> {
    let (Value::Text(name), Some(engine)) = (v, ctx.engine) else {
        return uncached(v, ctx);
    };
    if let Some(hit) = engine.regclass_casts.lock().get(name.as_ref()) {
        return Ok(Some(hit.clone()));
    }
    let cast = uncached(v, ctx)?;
    if let Some(c) = &cast {
        engine
            .regclass_casts
            .lock()
            .insert(String::from(name.as_ref()), c.clone());
    }
    Ok(cast)
}

fn uncached(v: &Value<'_>, ctx: &EvalContext<'_>) -> Result<Option<Value<'static>>, EvalError> {
    // v7.39 (read01 ruleutils.c) — regclass is DUAL-shape: oid for
    // catalog joins (conrelid = 't'::regclass), name for display.
    let oid_in = match v {
        Value::SmallInt(n) => Some(i64::from(*n)),
        Value::Int(n) => Some(i64::from(*n)),
        Value::BigInt(n) => Some(*n),
        _ => None,
    };
    if let (Some(oid), Some(cat)) = (oid_in, ctx.catalog)
        && let Some(name) = numeric_name(cat, oid)
    {
        return Ok(Some(Value::RegClass(oid, name.into())));
    }
    // PostgreSQL's own index or TOAST relation, pg_toast's named with its schema
    if let Some((name, nsp)) = oid_in.and_then(crate::system_catalog::system_relation_of) {
        let name = if nsp == 99 {
            alloc::format!("pg_toast.{name}")
        } else {
            String::from(name)
        };
        return Ok(Some(Value::RegClass(oid_in.unwrap_or(0), name.into())));
    }
    if let Value::Text(s) = v
        && s.trim() == "-"
    {
        return Ok(Some(Value::RegClass(0, "-".into())));
    }
    if let Value::Text(s) = v
        && let Some(oid) = s
            .trim()
            .strip_prefix("information_schema.")
            .and_then(spg_sql::catalog_registry::information_schema_relation_oid)
    {
        return Ok(Some(Value::RegClass(oid, s.trim().into())));
    }
    // a TOAST relation, which only its schema reaches
    if let Value::Text(s) = v
        && let Some(oid) = (s.trim().strip_prefix("pg_toast."))
            .and_then(|n| crate::system_catalog::system_relation_named(n, 99))
    {
        return Ok(Some(Value::RegClass(oid, s.trim().into())));
    }
    if let (Value::Text(s), Some(cat)) = (v, ctx.catalog) {
        // `'sa.t'::regclass` names the relation in `sa` and no other,
        // whatever the search path reaches first
        let (bare, written_qualified) = relation_name::key(s)?;
        // an all-digit string is the OID itself, the relation need not
        // exist (`'999999'::regclass` is `999999`); psql \d sends one
        if !bare.is_empty()
            && bare.bytes().all(|b| b.is_ascii_digit())
            && let Ok(oid) = bare.parse::<i64>()
        {
            // qualified when a client would need it, as `regclassout` is
            let name = crate::system_catalog::relation_display_for_oid(cat, oid).unwrap_or(bare);
            return Ok(Some(Value::RegClass(oid, name.into())));
        }
        #[cfg(all(test, feature = "std"))]
        tests::record_name_lookup();
        if let Some(oid) = regclass_oid_for(cat, &bare, written_qualified) {
            // a RegClass carries the name a client reads, qualified only
            // when a client would need it, as the oid form is
            let shown = crate::system_catalog::relation_display_for_oid(cat, oid)
                .unwrap_or_else(|| spg_sql::namespace::display_key(&bare));
            return Ok(Some(Value::RegClass(oid, shown.into())));
        }
        // a name that is no relation is PG's error (`to_regclass` answers NULL); the
        // synthesised system views have no oid and keep the textual form
        const SYSTEM_RELS: &[&str] = &[
            "pg_roles",
            "pg_user",
            "pg_tables",
            "pg_views",
            "pg_settings",
            "pg_stat_activity",
            "pg_stat_database",
            "pg_stat_user_tables",
            "pg_class",
            "pg_attribute",
            "pg_type",
            "pg_proc",
            "pg_namespace",
            "pg_constraint",
            "pg_index",
            "pg_rewrite",
        ];
        if !SYSTEM_RELS.contains(&bare.as_str()) {
            return Err(EvalError::TypeMismatch {
                detail: alloc::format!(
                    "relation \"{}\" does not exist",
                    spg_sql::namespace::display_key(&bare)
                ),
            });
        }
    }
    Ok(None)
}

fn numeric_name(cat: &Catalog, oid: i64) -> Option<String> {
    use crate::system_catalog::{
        CATALOG_RELATIONS, relation_display_for_oid, relation_name_for_oid,
    };
    relation_display_for_oid(cat, oid)
        .or_else(|| {
            CATALOG_RELATIONS
                .iter()
                .find(|(_, relation_oid, ..)| *relation_oid == oid)
                .map(|(name, ..)| String::from(*name))
        })
        .or_else(|| {
            spg_sql::catalog_registry::information_schema_relation_for_oid(oid)
                .map(|name| alloc::format!("information_schema.{name}"))
        })
        .or_else(|| relation_name_for_oid(cat, oid))
}

#[cfg(all(test, feature = "std"))]
mod tests {
    extern crate std;

    use alloc::vec::Vec;
    use core::cell::Cell;

    use spg_storage::Value;

    use crate::{Engine, QueryResult};

    std::thread_local! {
        static NAME_LOOKUPS: Cell<Option<usize>> = const { Cell::new(None) };
    }

    pub(super) fn record_name_lookup() {
        if let Some(count) = NAME_LOOKUPS.get() {
            NAME_LOOKUPS.set(Some(count + 1));
        }
    }

    fn engine_with_relations() -> Engine {
        let mut engine = Engine::new();
        for sql in [
            "CREATE SCHEMA regclass_checks",
            "CREATE TABLE regclass_checks.source (id int PRIMARY KEY)",
            "CREATE TABLE regclass_checks.target (id int)",
            "INSERT INTO regclass_checks.source VALUES (1), (2), (3)",
        ] {
            engine.execute(sql).unwrap();
        }
        engine
    }

    fn assert_single_lookup(engine: &mut Engine) {
        NAME_LOOKUPS.set(Some(0));
        let result = engine.execute(
            "SELECT id, 'regclass_checks.target'::regclass::text
             FROM regclass_checks.source ORDER BY id",
        );
        let count = NAME_LOOKUPS.take().unwrap();

        let QueryResult::Rows { rows, .. } = result.unwrap() else {
            panic!("expected regclass cast rows");
        };
        let values: Vec<_> = rows.iter().map(|row| row.values.as_slice()).collect();
        let target = Value::text("regclass_checks.target");
        let expected: [&[Value<'_>]; 3] = [
            &[Value::Int(1), target.clone()],
            &[Value::Int(2), target.clone()],
            &[Value::Int(3), target],
        ];
        assert_eq!(values, expected);
        assert_eq!(count, 1, "regclass catalog name lookups");
    }

    #[test]
    fn a_constant_regclass_cast_is_looked_up_once_a_statement() {
        assert_single_lookup(&mut engine_with_relations());
    }

    #[test]
    fn a_fresh_statement_looks_up_the_same_regclass_name_again() {
        let mut engine = engine_with_relations();
        assert_single_lookup(&mut engine);
        assert_single_lookup(&mut engine);
    }
}
