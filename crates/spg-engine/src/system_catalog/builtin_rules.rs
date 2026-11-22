//! The rules PostgreSQL 18.6 ships on its own relations: the two on
//! `pg_settings` that make `UPDATE pg_settings SET setting = … WHERE name =
//! …` a `set_config` call. Their oids and texts are PostgreSQL's.

use super::*;

/// `pg_settings`, which both rules are on.
const PG_SETTINGS_OID: i64 = 12104;

struct BuiltinRule {
    oid: i64,
    name: &'static str,
    instead: bool,
    qual: &'static str,
    action: &'static str,
    definition: &'static str,
    pretty: &'static str,
}

const RULES: [BuiltinRule; 2] = [
    BuiltinRule {
        oid: 12108,
        name: "pg_settings_u",
        instead: false,
        qual: "new.name = old.name",
        action: "SELECT set_config(old.name, new.setting, false)",
        definition: "CREATE RULE pg_settings_u AS\n    ON UPDATE TO pg_catalog.pg_settings\n   \
                     WHERE (new.name = old.name) DO  SELECT set_config(old.name, new.setting, \
                     false) AS set_config;",
        pretty: "CREATE RULE pg_settings_u AS\n    ON UPDATE TO pg_settings\n   WHERE new.name \
                 = old.name DO  SELECT set_config(old.name, new.setting, false) AS set_config;",
    },
    BuiltinRule {
        oid: 12109,
        name: "pg_settings_n",
        instead: true,
        qual: "",
        action: "",
        definition: "CREATE RULE pg_settings_n AS\n    ON UPDATE TO pg_catalog.pg_settings DO \
                     INSTEAD NOTHING;",
        pretty: "CREATE RULE pg_settings_n AS\n    ON UPDATE TO pg_settings DO INSTEAD NOTHING;",
    },
];

/// The rules' rows of `pg_rewrite`.
pub(super) fn pg_rewrite_rows() -> impl Iterator<Item = Row<'static>> {
    RULES.iter().map(|r| {
        Row::new(alloc::vec![
            Value::BigInt(r.oid),
            Value::text(r.name),
            Value::BigInt(PG_SETTINGS_OID),
            char1("2"),
            Value::Char1(b'O'),
            Value::Bool(r.instead),
            Value::text(if r.qual.is_empty() { "<>" } else { r.qual }),
            Value::text(r.action),
        ])
    })
}

/// The rules' rows of `pg_rules`.
pub(super) fn pg_rules_rows() -> impl Iterator<Item = Row<'static>> {
    RULES.iter().map(|r| {
        Row::new(alloc::vec![
            Value::text("pg_catalog"),
            Value::text("pg_settings"),
            Value::text(r.name),
            Value::text(r.definition),
        ])
    })
}

/// `pg_get_ruledef(oid, pretty)` of one of them.
pub(crate) fn ruledef(oid: i64, pretty: bool) -> Option<&'static str> {
    let r = RULES.iter().find(|r| r.oid == oid)?;
    Some(if pretty { r.pretty } else { r.definition })
}
