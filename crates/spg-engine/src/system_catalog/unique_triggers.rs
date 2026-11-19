//! A deferrable primary key's or unique constraint's internal trigger, as
//! PostgreSQL 18.6 lists it in `pg_trigger`: `AFTER INSERT OR UPDATE FOR
//! EACH ROW EXECUTE FUNCTION unique_key_recheck()`, named
//! `PK_ConstraintTrigger_<oid>` or `Unique_ConstraintTrigger_<oid>`. SPG
//! rechecks a deferred key without a trigger; this row describes it.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, OidClass, Row, Value};

/// The `pg_proc` row of the function the trigger names.
pub(crate) const FUNCS: &[(i64, &str, &str, i32, i64)] =
    &[(1250, "unique_key_recheck", "f", 0, 2279)];

/// Every deferrable key: its table's key, its name, whether it is the primary key.
fn each_key(cat: &Catalog) -> Vec<(String, String, bool)> {
    let mut out = Vec::new();
    for key in cat.table_names() {
        let Some(t) = cat.get_by_key(&key) else {
            continue;
        };
        for uc in t
            .schema()
            .uniqueness_constraints
            .iter()
            .filter(|u| u.deferrable)
        {
            let name = super::pg_unique_conname(t, uc, &key);
            out.push((key.clone(), name, uc.is_primary_key));
        }
    }
    out
}

/// The registry key of the trigger of the key `conname` on `table`; NUL keeps it apart from
/// any trigger name and from a foreign key's.
fn key_of(cat: &Catalog, table: &str, conname: &str) -> Option<String> {
    let t = cat.oid_of(OidClass::Table, table)?;
    Some(alloc::format!("{t}/\0{conname}\0u"))
}

fn oid_of(cat: &Catalog, table: &str, conname: &str) -> Option<u32> {
    key_of(cat, table, conname).and_then(|k| cat.oid_of(OidClass::Trigger, &k))
}

fn name(primary: bool, oid: u32) -> String {
    alloc::format!(
        "{}_ConstraintTrigger_{oid}",
        if primary { "PK" } else { "Unique" }
    )
}

/// The triggers the OID registry numbers for these keys.
pub(crate) fn identities(cat: &Catalog, out: &mut Vec<(OidClass, String, bool)>) {
    for (table, conname, _) in each_key(cat) {
        if let Some(k) = key_of(cat, &table, &conname) {
            let temporary =
                spg_sql::namespace::bare_of(&table).starts_with(Catalog::TEMP_NAME_MARKER);
            out.push((OidClass::Trigger, k, temporary));
        }
    }
}

/// A key on `table` renamed `old` → `new` keeps its trigger's number.
pub(crate) fn move_key(cat: &mut Catalog, table: &str, old: &str, new: &str) {
    if let (Some(a), Some(b)) = (key_of(cat, table, old), key_of(cat, table, new)) {
        cat.move_oid(OidClass::Trigger, &a, &b);
    }
}

/// The triggers' `pg_trigger` rows.
pub(crate) fn rows(cat: &Catalog) -> Vec<Row<'static>> {
    // each key's `pg_constraint` oid, index and timing, by its table's oid and its name
    let keys: alloc::collections::BTreeMap<(i64, String), (i64, i64, bool)> =
        (super::synth_pg_constraint(cat).1.into_iter())
            .filter(|r| matches!(r.values[3], Value::Char1(b'p' | b'u')))
            .filter_map(
                |r| match (&r.values[0], &r.values[5], &r.values[8], &r.values[10]) {
                    (
                        Value::BigInt(o),
                        Value::Bool(deferred),
                        Value::BigInt(rel),
                        Value::BigInt(ix),
                    ) => Some((
                        (*rel, crate::eval::value_to_text(&r.values[1])),
                        (*o, *ix, *deferred),
                    )),
                    _ => None,
                },
            )
            .collect();
    let mut out = Vec::new();
    for (table, conname, primary) in each_key(cat) {
        let rel = super::relation_oid(cat, &table).unwrap_or(0);
        let (Some((conoid, conindid, deferred)), Some(oid)) = (
            keys.get(&(rel, conname.clone())).copied(),
            oid_of(cat, &table, &conname),
        ) else {
            continue;
        };
        out.push(Row::new(alloc::vec![
            Value::BigInt(i64::from(oid)),
            Value::BigInt(rel),
            Value::BigInt(0),
            Value::text(name(primary, oid)),
            Value::BigInt(FUNCS[0].0),
            // AFTER ROW, INSERT and UPDATE
            Value::SmallInt(21),
            Value::Char1(b'O'),
            Value::Bool(true),
            Value::BigInt(0),
            Value::BigInt(conindid),
            Value::BigInt(conoid),
            Value::Bool(true),
            Value::Bool(deferred),
            Value::SmallInt(0),
            Value::Int2Vector(Vec::new()),
            Value::Bytes(alloc::borrow::Cow::Owned(Vec::new())),
            Value::Null,
            Value::Null,
            Value::Null,
        ]));
    }
    out
}

/// The names of the triggers on the relation keyed `table`.
pub(crate) fn on_table(cat: &Catalog, table: &str) -> Vec<String> {
    (each_key(cat).into_iter())
        .filter(|(t, ..)| t == table)
        .filter_map(|(t, conname, primary)| Some(name(primary, oid_of(cat, &t, &conname)?)))
        .collect()
}

/// `pg_get_triggerdef` of the trigger numbered `oid`.
pub(crate) fn definition(cat: &Catalog, oid: i64, qualify: bool, pretty: bool) -> Option<String> {
    let (table, conname, primary) = each_key(cat)
        .into_iter()
        .find(|(t, c, _)| oid_of(cat, t, c).is_some_and(|o| i64::from(o) == oid))?;
    let t = cat.get_by_key(&table)?;
    let deferred = (t.schema().uniqueness_constraints.iter())
        .find(|u| u.deferrable && super::pg_unique_conname(t, u, &table) == conname)?
        .initially_deferred;
    let on = super::triggerdef::relation_shown(&table, qualify, !pretty);
    Some(alloc::format!(
        "CREATE CONSTRAINT TRIGGER \"{}\" AFTER INSERT OR UPDATE ON {on} DEFERRABLE INITIALLY {} \
         FOR EACH ROW EXECUTE FUNCTION unique_key_recheck()",
        name(primary, u32::try_from(oid).ok()?),
        if deferred { "DEFERRED" } else { "IMMEDIATE" },
    ))
}
