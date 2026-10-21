//! A constraint's oid (`pg_constraint.oid`), given once when it is made and
//! kept, as PostgreSQL keeps it: a table's by `table-oid/name`, a domain's by
//! `d` and the type's oid. They were numbered by position, so dropping one
//! renumbered the rest, and a comment on a constraint moved to another or
//! went missing.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, OidClass, Row, Value};

use crate::Engine;

fn key(conrelid: i64, contypid: i64, conname: &str) -> String {
    if conrelid == 0 {
        alloc::format!("d{contypid}/{conname}")
    } else {
        alloc::format!("{conrelid}/{conname}")
    }
}

fn identity(row: &Row<'_>) -> Option<(i64, i64, String)> {
    match (&row.values[1], &row.values[8], &row.values[9]) {
        (Value::Text(name), Value::BigInt(rel), Value::BigInt(typ)) => {
            Some((*rel, *typ, String::from(name.as_ref())))
        }
        _ => None,
    }
}

/// The oid of constraint `name` on table `table` (a key).
pub(crate) fn table_constraint_oid(cat: &Catalog, table: &str, name: &str) -> Option<i64> {
    let rel = super::relation_oid(cat, table)?;
    cat.oid_of(OidClass::Constraint, &key(rel, 0, name))
        .map(i64::from)
}

/// Fill in each row's oid from the register.
pub(crate) fn number(cat: &Catalog, rows: &mut [Row<'static>]) {
    for row in rows {
        if let Some((rel, typ, name)) = identity(row) {
            let oid = cat.oid_of(OidClass::Constraint, &key(rel, typ, &name));
            row.values[0] = Value::BigInt(oid.map_or(0, i64::from));
        }
    }
}

impl Engine {
    /// Number the triggers and constraints a statement made, and forget
    /// the ones it dropped.
    pub(crate) fn sync_member_oids(&mut self) {
        self.sync_trigger_oids();
        self.sync_constraint_oids();
    }

    /// Give every constraint made since the last statement its oid, and
    /// forget a dropped one's.
    fn sync_constraint_oids(&mut self) {
        let cat = self.active_catalog();
        let (_, rows) = super::synth_pg_constraint(cat);
        let wanted: Vec<(OidClass, String, bool)> = rows
            .iter()
            .filter_map(identity)
            .map(|(rel, typ, name)| {
                let temporary = rel != 0
                    && super::relation_key_for_oid(cat, rel).is_some_and(|k| {
                        spg_sql::namespace::bare_of(&k).starts_with(Catalog::TEMP_NAME_MARKER)
                    });
                (OidClass::Constraint, key(rel, typ, &name), temporary)
            })
            .collect();
        self.active_catalog_mut()
            .sync_oids(&[OidClass::Constraint], &wanted);
    }
}

/// A constraint of relation `conrelid` renamed `old` → `new` keeps its number.
pub(crate) fn move_constraint(cat: &mut Catalog, conrelid: i64, old: &str, new: &str) {
    cat.move_oid(
        OidClass::Constraint,
        &key(conrelid, 0, old),
        &key(conrelid, 0, new),
    );
}
