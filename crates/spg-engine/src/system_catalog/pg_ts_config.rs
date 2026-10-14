//! The text search catalogs: `pg_ts_config`, `pg_ts_config_map`,
//! `pg_ts_dict`, `pg_ts_parser`, `pg_ts_template`.
//!
//! The built-in rows are the configurations and dictionaries SPG performs,
//! with PostgreSQL 18.6's oids — not PG's thirty of each, which would
//! claim languages the engine does not have. `pg_ts_config_map` is
//! generated from the same map the indexer reads, so the catalog cannot
//! drift from what the engine does. User configurations follow.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, ColumnSchema, DataType, OidClass, Row, Value};

use crate::fts::{TokenType, TsConfig, TsDict};
use crate::role_directory::RoleDirectory;

const SNOWBALL_TEMPLATE: i64 = 13234;
const SIMPLE_TEMPLATE: i64 = 3727;
const DEFAULT_PARSER: i64 = 3722;

/// Every configuration: `(oid, name, namespace oid, owner oid, config)`.
fn configs(cat: &Catalog, roles: &RoleDirectory) -> Vec<(i64, String, i64, i64, TsConfig)> {
    let mut out = Vec::new();
    let builtins = [(TsConfig::SIMPLE_OID, "simple")]
        .into_iter()
        .chain(TsConfig::BUILTIN.iter().map(|(o, n, _)| (*o, *n)));
    for (oid, name) in builtins {
        if !cat.builtin_hidden(OidClass::TsConfig, u32::try_from(oid).unwrap_or(0)) {
            let config = TsConfig::builtin(name).expect("a built-in name");
            out.push((oid, String::from(name), 11, 10, config));
        }
    }
    for def in cat.ts_configs() {
        out.push((
            cat.oid_of(OidClass::TsConfig, &def.key)
                .map_or(0, i64::from),
            String::from(spg_sql::namespace::bare_of(&def.key)),
            super::namespace_oid_for_relname(cat, &def.key),
            roles.owner_oid(def.owner.as_deref()),
            crate::ddl::ts_configs::performed(cat, def),
        ));
    }
    out
}

pub(crate) fn synth_pg_ts_config(
    cat: &Catalog,
    roles: &RoleDirectory,
) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
    let schema = alloc::vec![
        ColumnSchema::new("oid", DataType::Oid, false),
        ColumnSchema::new("cfgname", DataType::Name, false),
        ColumnSchema::new("cfgnamespace", DataType::Oid, false),
        ColumnSchema::new("cfgowner", DataType::Oid, false),
        ColumnSchema::new("cfgparser", DataType::Oid, false),
    ];
    let rows = configs(cat, roles)
        .into_iter()
        .map(|(oid, name, namespace, owner, _)| {
            Row::new(alloc::vec![
                Value::BigInt(oid),
                Value::text(name),
                Value::BigInt(namespace),
                Value::BigInt(owner),
                Value::BigInt(DEFAULT_PARSER),
            ])
        })
        .collect();
    (schema, rows)
}

/// PG maps nineteen of its twenty-three types in each built-in
/// configuration; the four it leaves out — blank, tag, protocol, entity —
/// are the ones that produce no lexeme, which is why `<b>x</b>` indexes as
/// `x`.
pub(crate) fn synth_pg_ts_config_map(cat: &Catalog) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
    let schema = alloc::vec![
        ColumnSchema::new("mapcfg", DataType::Oid, false),
        ColumnSchema::new("maptokentype", DataType::Int, false),
        ColumnSchema::new("mapseqno", DataType::Int, false),
        ColumnSchema::new("mapdict", DataType::Oid, false),
    ];
    let mut rows = Vec::new();
    for (cfg, _, _, _, config) in configs(cat, &RoleDirectory::for_shape_only()) {
        for ty in TokenType::ALL {
            for (seq, dict) in (1..).zip(config.chain(ty)) {
                rows.push(Row::new(alloc::vec![
                    Value::BigInt(cfg),
                    Value::Int(ty as i32),
                    Value::Int(seq),
                    Value::BigInt(dict.oid()),
                ]));
            }
        }
    }
    (schema, rows)
}

pub(crate) fn synth_pg_ts_dict(
    cat: &Catalog,
    roles: &RoleDirectory,
) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
    let schema = alloc::vec![
        ColumnSchema::new("oid", DataType::Oid, false),
        ColumnSchema::new("dictname", DataType::Name, false),
        ColumnSchema::new("dictnamespace", DataType::Oid, false),
        ColumnSchema::new("dictowner", DataType::Oid, false),
        ColumnSchema::new("dicttemplate", DataType::Oid, false),
        ColumnSchema::new("dictinitoption", DataType::Text, true),
    ];
    let mut rows: Vec<Row<'static>> = TsDict::ALL
        .iter()
        .map(|(oid, dict, name)| {
            let (template, init) = match dict {
                TsDict::Stem(lang) => (
                    SNOWBALL_TEMPLATE,
                    Value::text(alloc::format!(
                        "language = '{0}', stopwords = '{0}'",
                        lang.name()
                    )),
                ),
                TsDict::Simple | TsDict::Made { .. } => (SIMPLE_TEMPLATE, Value::Null),
            };
            Row::new(alloc::vec![
                Value::BigInt(*oid),
                Value::text(*name),
                Value::BigInt(11),
                Value::BigInt(10),
                Value::BigInt(template),
                init,
            ])
        })
        .collect();
    for def in cat.ts_dicts() {
        let template = match def.template.as_str() {
            "snowball" => SNOWBALL_TEMPLATE,
            _ => SIMPLE_TEMPLATE,
        };
        rows.push(Row::new(alloc::vec![
            Value::BigInt(cat.oid_of(OidClass::TsDict, &def.key).map_or(0, i64::from)),
            Value::text(String::from(spg_sql::namespace::bare_of(&def.key))),
            Value::BigInt(super::namespace_oid_for_relname(cat, &def.key)),
            Value::BigInt(roles.owner_oid(def.owner.as_deref())),
            Value::BigInt(template),
            crate::ddl::ts_dicts::init_option(def).map_or(Value::Null, Value::text),
        ]));
    }
    (schema, rows)
}

pub(crate) fn synth_pg_ts_parser(_cat: &Catalog) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
    let schema = alloc::vec![
        ColumnSchema::new("oid", DataType::Oid, false),
        ColumnSchema::new("prsname", DataType::Name, false),
        ColumnSchema::new("prsnamespace", DataType::Oid, false),
        ColumnSchema::new("prsstart", DataType::RegProc, false),
        ColumnSchema::new("prstoken", DataType::RegProc, false),
        ColumnSchema::new("prsend", DataType::RegProc, false),
        ColumnSchema::new("prsheadline", DataType::RegProc, false),
        ColumnSchema::new("prslextype", DataType::RegProc, false),
    ];
    // One parser, as PG has. Its function oids are 0: the parser is built
    // into the engine, not a catalogued function, so naming one would leave
    // `pg_ts_parser JOIN pg_proc` dangling.
    let none = || Value::RegProc(0, "-".into());
    let rows = alloc::vec![Row::new(alloc::vec![
        Value::BigInt(DEFAULT_PARSER),
        Value::text("default"),
        Value::BigInt(11),
        none(),
        none(),
        none(),
        none(),
        none(),
    ])];
    (schema, rows)
}

pub(crate) fn synth_pg_ts_template(_cat: &Catalog) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
    let schema = alloc::vec![
        ColumnSchema::new("oid", DataType::Oid, false),
        ColumnSchema::new("tmplname", DataType::Name, false),
        ColumnSchema::new("tmplnamespace", DataType::Oid, false),
        ColumnSchema::new("tmplinit", DataType::RegProc, false),
        ColumnSchema::new("tmpllexize", DataType::RegProc, false),
    ];
    // The templates the dictionaries point at. PG also ships synonym,
    // ispell and thesaurus; SPG implements none of them.
    let rows = [
        (
            SIMPLE_TEMPLATE,
            "simple",
            (3725, "dsimple_init"),
            (3726, "dsimple_lexize"),
        ),
        (
            SNOWBALL_TEMPLATE,
            "snowball",
            (13232, "dsnowball_init"),
            (13233, "dsnowball_lexize"),
        ),
    ]
    .into_iter()
    .map(|(oid, name, init, lexize)| {
        Row::new(alloc::vec![
            Value::BigInt(oid),
            Value::text(name),
            Value::BigInt(11),
            Value::RegProc(init.0, init.1.into()),
            Value::RegProc(lexize.0, lexize.1.into()),
        ])
    })
    .collect();
    (schema, rows)
}
