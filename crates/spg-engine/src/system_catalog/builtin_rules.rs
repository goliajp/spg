//! The rules PostgreSQL 18.6 ships on its own relations: each system view's
//! `_RETURN` rule, and the two on `pg_settings` that make `UPDATE pg_settings
//! SET setting = … WHERE name = …` a `set_config` call. Their oids and texts
//! are PostgreSQL's.

use super::system_view_rules::{SYSTEM_RULE_DEPENDS, SYSTEM_VIEW_RULES};
use super::*;

const PG_REWRITE: i64 = 2618;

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

/// The `_RETURN` rules' rows of `pg_rewrite`, one for each system view.
pub(super) fn system_view_rule_rows() -> impl Iterator<Item = Row<'static>> {
    SYSTEM_VIEW_RULES.iter().map(|(view, rule, def, _)| {
        Row::new(alloc::vec![
            Value::BigInt(*rule),
            Value::text("_RETURN"),
            Value::BigInt(*view),
            char1("1"),
            Value::Char1(b'O'),
            Value::Bool(true),
            Value::text("<>"),
            Value::text(*def),
        ])
    })
}

/// `pg_depend`'s rows for every rule on a system view.
pub(super) fn depend_rows() -> impl Iterator<Item = Row<'static>> {
    SYSTEM_RULE_DEPENDS
        .iter()
        .map(|(rule, class, obj, sub, t)| {
            let deptype = match t {
                b'a' => "a",
                b'i' => "i",
                _ => "n",
            };
            dep_row((PG_REWRITE, *rule, 0), (*class, *obj, *sub), deptype)
        })
}

/// The system view `view` as a rule's head names it: qualified, but for
/// `pg_catalog`'s in the `pretty` spelling, which leaves off a schema
/// the path reaches.
pub(crate) fn system_view_target(view: i64, pretty: bool) -> Option<String> {
    system_viewdef(view, false)?;
    let (name, namespace) = super::builtin_relations::named(view)?;
    Some(match namespace {
        11 if pretty => String::from(name),
        11 => alloc::format!("pg_catalog.{name}"),
        _ => alloc::format!("information_schema.{name}"),
    })
}

/// `pg_views`' rows for the system views, all `owner`'s.
pub(super) fn pg_views_rows(owner: &str) -> Vec<Row<'static>> {
    (SYSTEM_VIEW_RULES.iter())
        .filter_map(|(view, _, def, _)| {
            let (name, namespace) = super::builtin_relations::named(*view)?;
            let schema = if namespace == 11 {
                "pg_catalog"
            } else {
                "information_schema"
            };
            Some(Row::new(alloc::vec![
                Value::text(schema),
                Value::text(name),
                Value::text(String::from(owner)),
                Value::text(*def),
            ]))
        })
        .collect()
}

/// The system view's query `view` as `pg_get_viewdef` prints it, in its `pretty` form or not.
pub(crate) fn system_viewdef(view: i64, pretty: bool) -> Option<&'static str> {
    let at = SYSTEM_VIEW_RULES
        .binary_search_by_key(&view, |(v, ..)| *v)
        .ok()?;
    let (.., plain, nice) = SYSTEM_VIEW_RULES[at];
    Some(if pretty { nice } else { plain })
}

/// The system view whose `_RETURN` rule `oid` is.
pub(crate) fn system_view_of_rule(oid: i64) -> Option<i64> {
    SYSTEM_VIEW_RULES
        .iter()
        .find(|(_, rule, ..)| *rule == oid)
        .map(|(view, ..)| *view)
}
