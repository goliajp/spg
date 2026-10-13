//! The names of a relation the server itself provides: a catalog in
//! `pg_catalog`, or one of `information_schema`'s.

use alloc::string::String;
use alloc::vec::Vec;

use super::{Named, q};
use crate::Engine;
use crate::system_catalog::builtin_relations;

impl Engine {
    pub(super) fn name_builtin_relation(&self, oid: i64, sub: i32) -> Option<Named> {
        let r = builtin_relations::all(self.active_catalog()).find(|r| r.oid == oid)?;
        let kind = match r.relkind {
            "v" => "view",
            "m" => "materialized view",
            "i" => "index",
            "S" => "sequence",
            "c" => "composite type",
            _ => "table",
        };
        let schema = String::from(if r.namespace == 11 {
            "pg_catalog"
        } else {
            "information_schema"
        });
        let name = String::from(r.name);
        // pg_catalog is always searched; information_schema is not
        let shown = if r.namespace == 11 {
            q(&name)
        } else {
            alloc::format!("{}.{}", q(&schema), q(&name))
        };
        let identity = alloc::format!("{}.{}", q(&schema), q(&name));
        let mut named = Named {
            describe: alloc::format!("{kind} {shown}"),
            kind: String::from(kind),
            schema: Some(schema.clone()),
            name: Some(q(&name)),
            identity,
            names: alloc::vec![schema, name],
            args: Vec::new(),
        };
        if sub != 0 {
            let at = usize::try_from(sub).ok()?.checked_sub(1)?;
            let column = r.columns?.get(at)?.name.clone();
            named.describe = alloc::format!("column {} of {kind} {shown}", q(&column));
            named.kind = alloc::format!("{kind} column");
            named.identity = alloc::format!("{}.{}", named.identity, q(&column));
            named.names.push(column);
        }
        Some(named)
    }
}
