//! The rows of `pg_subscription`.

use alloc::vec::Vec;

use spg_storage::{ColumnSchema, Row, Value};

use crate::Engine;
use crate::system_catalog::char1;

/// `pg_subscription`: every database's subscriptions, as PostgreSQL lists them.
pub(crate) fn synth_pg_subscription(eng: &Engine) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
    let schema = crate::system_catalog::pg_subscription_schema();
    let mut rows: Vec<Row<'static>> = Vec::new();
    // subscription oids from 80_000, clear of the publications' 70_000s
    let (roles, kind) = (
        crate::role_directory::RoleDirectory::of(eng),
        spg_storage::NonTableKind::Subscription,
    );
    let mut oid: i64 = 80_000;
    for (name, sub) in eng.subscriptions().iter() {
        oid = oid.saturating_add(1);
        let pubs = sub.publications.iter().cloned().map(Some).collect();
        rows.push(Row::new(alloc::vec![
            Value::BigInt(oid),
            Value::BigInt(crate::system_catalog::subscription_oid(
                eng,
                sub.database.as_deref()
            )),
            // PostgreSQL's defaults for a subscription just created, where SPG keeps none
            Value::PgLsn(0), // subskiplsn
            Value::text(name.clone()),
            Value::BigInt(roles.owner_oid(eng.active_catalog().object_owner(kind, name))),
            Value::Bool(sub.enabled),
            Value::Bool(false), // subbinary
            char1("p"),         // substream
            char1("d"),         // subtwophasestate — disabled
            Value::Bool(false), // subdisableonerr
            Value::Bool(true),  // subpasswordrequired
            Value::Bool(false), // subrunasowner
            Value::Bool(false), // subfailover
            // what only a superuser may read, as on PostgreSQL: the column is refused to others
            Value::text(sub.conn_str.clone()),
            sub.slot_name.clone().map_or(Value::Null, Value::text),
            Value::text("off"), // subsynccommit
            Value::TextArray(pubs),
            Value::text("any"), // suborigin
        ]));
    }
    (schema, rows)
}
