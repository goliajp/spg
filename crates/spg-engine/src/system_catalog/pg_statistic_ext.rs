//! `pg_statistic_ext`, the `pg_depend` rows of its objects, and
//! `pg_get_statisticsobjdef`.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, ColumnSchema, DataType, OidClass, Row, StatisticsExtDef, Value};

use super::relation_oids::{relation_display_for_oid, relation_oid};
use crate::eval::strings::pg_quote_ident;
use crate::role_directory::RoleDirectory;

/// `pg_statistic_ext`'s own oid, the class of its objects in `pg_depend`.
pub(crate) const PG_STATISTIC_EXT: i64 = 3381;

/// The role that owns `def`: the one recorded, else its table's owner.
pub(crate) fn statistics_owner<'a>(cat: &'a Catalog, def: &'a StatisticsExtDef) -> Option<&'a str> {
    def.owner.as_deref().or_else(|| {
        cat.get_by_key(&def.table)
            .and_then(|t| t.schema().owner.as_deref())
    })
}

pub(crate) fn statistics_oid(cat: &Catalog, def: &StatisticsExtDef) -> i64 {
    cat.oid_of(OidClass::StatisticsExt, &def.name)
        .map_or(0, i64::from)
}

/// `def`'s columns with their numbers, in number order, as PostgreSQL
/// keeps them.
fn numbered_columns(cat: &Catalog, def: &StatisticsExtDef) -> Vec<(i16, String)> {
    let Some(t) = cat.get_by_key(&def.table) else {
        return Vec::new();
    };
    let schema = t.schema();
    let nums = schema.attnums();
    let mut out: Vec<(i16, String)> = def
        .columns
        .iter()
        .filter_map(|c| {
            let pos = schema.columns.iter().position(|x| x.name == *c)?;
            Some((nums[pos], c.clone()))
        })
        .collect();
    out.sort_unstable();
    out
}

pub(crate) fn synth_pg_statistic_ext(
    cat: &Catalog,
    roles: &RoleDirectory,
) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
    let schema = alloc::vec![
        ColumnSchema::new("oid", DataType::Oid, false),
        ColumnSchema::new("stxrelid", DataType::Oid, false),
        ColumnSchema::new("stxname", DataType::Name, false),
        ColumnSchema::new("stxnamespace", DataType::Oid, false),
        ColumnSchema::new("stxowner", DataType::Oid, false),
        ColumnSchema::new("stxkeys", DataType::Int2Vector, false),
        ColumnSchema::new("stxstattarget", DataType::SmallInt, true),
        ColumnSchema::new("stxkind", DataType::Char1Array, false),
        ColumnSchema::new("stxexprs", DataType::PgNodeTree, true),
    ];
    let rows = cat
        .statistics_ext()
        .iter()
        .map(|st| {
            Row::new(alloc::vec![
                Value::BigInt(statistics_oid(cat, st)),
                Value::BigInt(relation_oid(cat, &st.table).unwrap_or(0)),
                Value::text(String::from(spg_sql::namespace::bare_of(&st.name))),
                Value::BigInt(super::namespace_oid_for_relname(cat, &st.name)),
                Value::BigInt(roles.owner_oid(statistics_owner(cat, st))),
                Value::Int2Vector(
                    numbered_columns(cat, st)
                        .into_iter()
                        .map(|(n, _)| n)
                        .collect()
                ),
                st.stattarget.map_or(Value::Null, Value::SmallInt),
                Value::text(alloc::format!("{{{}}}", st.kinds.join(","))),
                Value::Null,
            ])
        })
        .collect();
    (schema, rows)
}

/// The `pg_depend` rows of every object: on each of its columns ('a') and
/// on its schema ('n').
pub(crate) fn statistics_dependencies(
    cat: &Catalog,
) -> Vec<((i64, i64, i32), (i64, i64, i32), &'static str)> {
    let mut out = Vec::new();
    for st in cat.statistics_ext() {
        let me = (PG_STATISTIC_EXT, statistics_oid(cat, st), 0);
        if let Some(table) = relation_oid(cat, &st.table) {
            for (n, _) in numbered_columns(cat, st) {
                out.push((me, (1259, table, i32::from(n)), "a"));
            }
        }
        out.push((
            me,
            (2615, super::namespace_oid_for_relname(cat, &st.name), 0),
            "n",
        ));
    }
    out
}

/// `pg_get_statisticsobjdef(oid)`: the CREATE STATISTICS that makes the
/// object, its name qualified, its kinds left out when it has them all.
pub(crate) fn statisticsobjdef(cat: &Catalog, oid: i64) -> Option<String> {
    let st = cat
        .statistics_ext()
        .iter()
        .find(|st| statistics_oid(cat, st) == oid)?;
    let (schema, bare) = spg_sql::namespace::split_key(&st.name);
    let mut out = alloc::format!(
        "CREATE STATISTICS {}.{}",
        pg_quote_ident(schema),
        pg_quote_ident(bare)
    );
    if st.kinds.len() < 3 {
        let words: Vec<&str> = st
            .kinds
            .iter()
            .map(|k| match k.as_str() {
                "d" => "ndistinct",
                "f" => "dependencies",
                _ => "mcv",
            })
            .collect();
        out.push_str(&alloc::format!(" ({})", words.join(", ")));
    }
    let columns: Vec<String> = numbered_columns(cat, st)
        .iter()
        .map(|(_, c)| pg_quote_ident(c))
        .collect();
    let table = relation_oid(cat, &st.table).and_then(|o| relation_display_for_oid(cat, o))?;
    out.push_str(&alloc::format!(" ON {} FROM {table}", columns.join(", ")));
    Some(out)
}

/// `pg_get_statisticsobjdef_columns`: the columns, as in the definition.
pub(crate) fn statisticsobjdef_columns(cat: &Catalog, oid: i64) -> Option<String> {
    let st = cat
        .statistics_ext()
        .iter()
        .find(|st| statistics_oid(cat, st) == oid)?;
    let columns: Vec<String> = numbered_columns(cat, st)
        .iter()
        .map(|(_, c)| pg_quote_ident(c))
        .collect();
    Some(columns.join(", "))
}
