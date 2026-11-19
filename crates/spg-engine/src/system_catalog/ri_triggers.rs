//! A foreign key's four internal triggers, as PostgreSQL 18.6 lists them
//! in `pg_trigger`: two checks on the referencing table (`RI_FKey_check_*`)
//! and two actions on the referenced one (`RI_FKey_<action>_*`), each
//! named `RI_ConstraintTrigger_{c|a}_<oid>`. SPG enforces keys without
//! triggers; these rows describe the same enforcement, and each one's
//! `tgenabled` is the key's `ri_enabled` letter that switches it.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, FkAction, ForeignKeyConstraint, OidClass, Row, Value};

use super::indexes::CatalogIndex;

/// `pg_proc` rows of the functions these triggers name.
#[rustfmt::skip]
pub(crate) const FUNCS: &[(i64, &str, &str, i32, i64)] = &[
    (1644, "RI_FKey_check_ins", "f", 0, 2279), (1645, "RI_FKey_check_upd", "f", 0, 2279),
    (1646, "RI_FKey_cascade_del", "f", 0, 2279), (1647, "RI_FKey_cascade_upd", "f", 0, 2279),
    (1648, "RI_FKey_restrict_del", "f", 0, 2279), (1649, "RI_FKey_restrict_upd", "f", 0, 2279),
    (1650, "RI_FKey_setnull_del", "f", 0, 2279), (1651, "RI_FKey_setnull_upd", "f", 0, 2279),
    (1652, "RI_FKey_setdefault_del", "f", 0, 2279), (1653, "RI_FKey_setdefault_upd", "f", 0, 2279),
    (1654, "RI_FKey_noaction_del", "f", 0, 2279), (1655, "RI_FKey_noaction_upd", "f", 0, 2279),
];

/// PostgreSQL numbers the referenced side's actions first.
const OID_ORDER: [usize; 4] = [2, 3, 0, 1];

/// `tgtype` by [`spg_storage::RI_TRIGGERS`] index: AFTER ROW and the event.
const TGTYPE: [i16; 4] = [5, 17, 9, 17];

fn table_oid(cat: &Catalog, key: &str) -> Option<u32> {
    cat.oid_of(OidClass::Table, key)
        .or_else(|| cat.oid_of(OidClass::View, key))
}

/// The registry key of a trigger `name` on the relation keyed `table`.
pub(crate) fn trigger_key(cat: &Catalog, table: &str, name: &str) -> Option<String> {
    table_oid(cat, table).map(|t| alloc::format!("{t}/{name}"))
}

/// The registry key of internal trigger `n` of the key `conname` on
/// `table`; NUL keeps it apart from any trigger name.
fn ri_key(cat: &Catalog, table: &str, conname: &str, n: usize) -> Option<String> {
    table_oid(cat, table).map(|t| alloc::format!("{t}/\0{conname}\0{n}"))
}

/// Every foreign key: its table's key, the key, its name, its index there.
fn each_key(cat: &Catalog) -> Vec<(String, &ForeignKeyConstraint, String, usize)> {
    let mut out = Vec::new();
    for key in cat.table_names() {
        let Some(t) = cat.get_by_key(&key) else {
            continue;
        };
        let bare = String::from(cat.listed_name(&key).unwrap_or(&key));
        for (i, fk) in t.schema().foreign_keys.iter().enumerate() {
            out.push((key.clone(), fk, super::pg_fk_conname(t, fk, &bare), i));
        }
    }
    out
}

/// Every trigger the OID registry numbers, user and internal, in the
/// order PostgreSQL would number them.
pub(crate) fn trigger_identities(cat: &Catalog) -> Vec<(OidClass, String, bool)> {
    let temporary =
        |table: &str| spg_sql::namespace::bare_of(table).starts_with(Catalog::TEMP_NAME_MARKER);
    let mut out = Vec::new();
    for t in cat.triggers() {
        if let Some(k) = trigger_key(cat, &t.table, &t.name) {
            out.push((OidClass::Trigger, k, temporary(&t.table)));
        }
    }
    for (table, _, conname, _) in each_key(cat) {
        for n in OID_ORDER {
            if let Some(k) = ri_key(cat, &table, &conname, n) {
                out.push((OidClass::Trigger, k, temporary(&table)));
            }
        }
    }
    super::unique_triggers::identities(cat, &mut out);
    out
}

/// A trigger on `table` renamed `old` → `new` keeps its number.
pub(crate) fn move_trigger(cat: &mut Catalog, table: &str, old: &str, new: &str) {
    if let (Some(a), Some(b)) = (trigger_key(cat, table, old), trigger_key(cat, table, new)) {
        cat.move_oid(OidClass::Trigger, &a, &b);
    }
}

/// A key on `table` renamed `old` → `new`: its internal triggers keep theirs.
pub(crate) fn move_key(cat: &mut Catalog, table: &str, old: &str, new: &str) {
    for n in 0..4 {
        if let (Some(a), Some(b)) = (ri_key(cat, table, old, n), ri_key(cat, table, new, n)) {
            cat.move_oid(OidClass::Trigger, &a, &b);
        }
    }
}

impl crate::Engine {
    /// Number new triggers and forget dropped ones: run after each
    /// statement that can change the catalog's tables or triggers.
    pub(crate) fn sync_trigger_oids(&mut self) {
        let wanted = trigger_identities(self.active_catalog());
        self.active_catalog_mut()
            .sync_oids(&[OidClass::Trigger], &wanted);
    }
}

/// The unique index on the referenced table that a key's columns match
/// (`pg_constraint.conindid`), its primary key first.
pub(crate) fn key_index_oid(indexes: &[CatalogIndex], fk: &ForeignKeyConstraint) -> i64 {
    let mut want = fk.parent_columns.clone();
    want.sort_unstable();
    indexes
        .iter()
        .filter(|ix| ix.table == fk.parent_table && ix.is_unique)
        .filter(|ix| ix.partial_predicate.is_none() && ix.expression.is_none())
        .filter(|ix| {
            let mut cols = ix.columns.clone();
            cols.sort_unstable();
            cols == want
        })
        .max_by_key(|ix| ix.is_primary)
        .map_or(0, |ix| ix.oid)
}

/// `RI_FKey_*`'s oid for internal trigger `n` of `fk`.
fn function_oid(fk: &ForeignKeyConstraint, n: usize) -> i64 {
    let action = |a: FkAction| match a {
        FkAction::Cascade => 1646,
        FkAction::Restrict => 1648,
        FkAction::SetNull => 1650,
        FkAction::SetDefault => 1652,
        FkAction::NoAction => 1654,
    };
    match n {
        0 => 1644,
        1 => 1645,
        2 => action(fk.on_delete),
        _ => action(fk.on_update) + 1,
    }
}

/// The internal triggers' `pg_trigger` rows.
pub(crate) fn rows(cat: &Catalog) -> Vec<Row<'static>> {
    // each key's `pg_constraint` oid and index, by its table's oid and its name
    let keys: alloc::collections::BTreeMap<(i64, String), (i64, i64)> =
        (super::synth_pg_constraint(cat).1.into_iter())
            .filter(|r| r.values[3] == Value::Char1(b'f'))
            .filter_map(
                |r| match (&r.values[0], &r.values[1], &r.values[8], &r.values[10]) {
                    (Value::BigInt(o), name, Value::BigInt(rel), Value::BigInt(ix)) => {
                        Some(((*rel, crate::eval::value_to_text(name)), (*o, *ix)))
                    }
                    _ => None,
                },
            )
            .collect();
    let constraint = |rel: i64, name: &str| keys.get(&(rel, String::from(name))).copied();
    let mut out = Vec::new();
    for (table, fk, conname, _) in each_key(cat) {
        let child = super::relation_oid(cat, &table).unwrap_or(0);
        let parent = super::relation_oid(cat, &fk.parent_table).unwrap_or(0);
        let Some((conoid, conindid)) = constraint(child, &conname) else {
            continue;
        };
        for n in OID_ORDER {
            let Some(oid) =
                ri_key(cat, &table, &conname, n).and_then(|k| cat.oid_of(OidClass::Trigger, &k))
            else {
                continue;
            };
            let check = n < 2;
            // a check, or an action that only checks, defers with the key
            let deferring = check || fk_action(fk, n) == FkAction::NoAction;
            out.push(Row::new(alloc::vec![
                Value::BigInt(i64::from(oid)),
                Value::BigInt(if check { child } else { parent }),
                Value::BigInt(0),
                Value::text(alloc::format!(
                    "RI_ConstraintTrigger_{}_{oid}",
                    if check { 'c' } else { 'a' }
                )),
                Value::BigInt(function_oid(fk, n)),
                Value::SmallInt(TGTYPE[n]),
                Value::Char1(fk.ri_enabled[n]),
                Value::Bool(true),
                Value::BigInt(if check { parent } else { child }),
                Value::BigInt(conindid),
                Value::BigInt(conoid),
                Value::Bool(deferring && fk.deferrable),
                Value::Bool(deferring && fk.initially_deferred),
                Value::SmallInt(0),
                Value::Int2Vector(Vec::new()),
                Value::Bytes(alloc::borrow::Cow::Owned(Vec::new())),
                Value::Null,
                Value::Null,
                Value::Null,
            ]));
        }
    }
    out
}

fn fk_action(fk: &ForeignKeyConstraint, n: usize) -> FkAction {
    if n == 2 { fk.on_delete } else { fk.on_update }
}

/// An internal trigger on a table: its name, and the key it belongs to as
/// the referencing table's key, the key's index there, and which of its
/// four triggers it is.
pub(crate) struct Internal {
    pub name: String,
    pub oid: u32,
    pub owner: String,
    pub fk: usize,
    pub n: usize,
}

/// The internal triggers on the relation keyed `table`, by oid.
pub(crate) fn on_table(cat: &Catalog, table: &str) -> Vec<Internal> {
    let mut out = Vec::new();
    for (owner, fk, conname, pos) in each_key(cat) {
        for n in 0..4 {
            let check = n < 2;
            if (if check { &owner } else { &fk.parent_table }) != table {
                continue;
            }
            let Some(oid) =
                ri_key(cat, &owner, &conname, n).and_then(|k| cat.oid_of(OidClass::Trigger, &k))
            else {
                continue;
            };
            let side = if check { 'c' } else { 'a' };
            let name = alloc::format!("RI_ConstraintTrigger_{side}_{oid}");
            out.push(Internal {
                name,
                oid,
                owner: owner.clone(),
                fk: pos,
                n,
            });
        }
    }
    out.sort_by_key(|t| t.oid);
    out
}

/// `pg_get_triggerdef` of the internal trigger numbered `oid`, as
/// PostgreSQL 18.6 prints a constraint trigger.
pub(crate) fn definition(cat: &Catalog, oid: i64, qualify: bool, pretty: bool) -> Option<String> {
    let (owner, fk, n) = each_key(cat)
        .into_iter()
        .find_map(|(table, fk, conname, _)| {
            let n = (0..4).find(|&n| {
                ri_key(cat, &table, &conname, n)
                    .and_then(|k| cat.oid_of(OidClass::Trigger, &k))
                    .is_some_and(|o| i64::from(o) == oid)
            })?;
            Some((table, fk, n))
        })?;
    let check = n < 2;
    let (on, from) = if check {
        (owner.as_str(), fk.parent_table.as_str())
    } else {
        (fk.parent_table.as_str(), owner.as_str())
    };
    let on = super::triggerdef::relation_shown(on, qualify, !pretty);
    let from = super::triggerdef::relation_shown(from, qualify, false);
    let deferring = check || fk_action(fk, n) == FkAction::NoAction;
    let timing = match (
        deferring && fk.deferrable,
        deferring && fk.initially_deferred,
    ) {
        (false, _) => "NOT DEFERRABLE INITIALLY IMMEDIATE",
        (true, false) => "DEFERRABLE INITIALLY IMMEDIATE",
        (true, true) => "DEFERRABLE INITIALLY DEFERRED",
    };
    let function = FUNCS.iter().find(|f| f.0 == function_oid(fk, n))?.1;
    Some(alloc::format!(
        "CREATE CONSTRAINT TRIGGER \"RI_ConstraintTrigger_{}_{oid}\" AFTER {} ON {on} FROM {from} \
         {timing} FOR EACH ROW EXECUTE FUNCTION \"{function}\"()",
        if check { 'c' } else { 'a' },
        spg_storage::RI_TRIGGERS[n].1,
    ))
}
