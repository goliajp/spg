//! The databases `pg_database` lists, by number: the three every
//! PostgreSQL cluster is made with (template1 1, template0 4, postgres 5),
//! each one `CREATE DATABASE` made, numbered when it was made, and the
//! datadir's own database as 16384: its name, or while it has none the
//! name the session connected under.
//! A number stays with its database however others come and go.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::OidClass;

use crate::Engine;

const MADE_WITH: [(i64, &str); 3] = [(1, "template1"), (4, "template0"), (5, "postgres")];

/// `(oid, name)` of every database, in oid order.
pub(crate) fn databases(engine: &Engine) -> Vec<(i64, String)> {
    let cat = engine.active_catalog();
    let made = cat.created_databases();
    let mut out: Vec<(i64, String)> = MADE_WITH
        .iter()
        .filter(|(_, n)| !made.contains(*n))
        .map(|(o, n)| (*o, String::from(*n)))
        .collect();
    for name in made {
        let oid = cat.oid_of(OidClass::Database, name).map_or(0, i64::from);
        out.push((oid, name.clone()));
    }
    let connected = engine.session_param("spg.database").unwrap_or("spg");
    let own = cat.home_database().unwrap_or(connected);
    if !out.iter().any(|(_, n)| n == own) {
        out.push((super::CONNECTED_DATABASE_OID, String::from(own)));
    }
    out.sort();
    out
}

/// The number of the database `name`.
pub(crate) fn database_oid(engine: &Engine, name: &str) -> Option<i64> {
    databases(engine)
        .into_iter()
        .find(|(_, n)| n.eq_ignore_ascii_case(name))
        .map(|(o, _)| o)
}

/// The number of the database the session is in.
pub(crate) fn current_database_oid(engine: &Engine) -> i64 {
    let connected = engine.session_param("spg.database").unwrap_or("spg");
    database_oid(engine, connected).unwrap_or(super::CONNECTED_DATABASE_OID)
}

/// The number of the database a subscription was made in; `None` is the
/// datadir's own, which a session in a made database sees as `postgres`.
pub(crate) fn subscription_oid(eng: &Engine, database: Option<&str>) -> i64 {
    match database {
        _ if database == eng.active_catalog().effective_database().as_deref() => {
            current_database_oid(eng)
        }
        Some(name) => database_oid(eng, name).unwrap_or(0),
        None => database_oid(eng, "postgres").unwrap_or(5),
    }
}
