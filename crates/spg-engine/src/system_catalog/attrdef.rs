//! `pg_attrdef`: a row per column default, a table's and a view's.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_storage::{Catalog, ColumnSchema, DataType, Row, Value};

use super::{is_serial, relation_oid};

/// The oid `pg_attrdef` gives a column's default.
pub(super) fn attrdef_oid(table_oid: i64, attnum: i32) -> i64 {
    table_oid
        .saturating_mul(1000)
        .saturating_add(i64::from(attnum))
}

/// `(attrdef oid, table oid, attnum, default text)` for every column
/// default, in the numbering `synth_pg_attrdef` publishes.
pub(super) fn attrdef_rows(cat: &Catalog) -> Vec<(i64, i64, i32, String)> {
    let (_, rows) = synth_pg_attrdef(cat);
    rows.iter()
        .filter_map(
            |r| match (&r.values[0], &r.values[1], &r.values[2], &r.values[3]) {
                (Value::BigInt(o), Value::BigInt(t), Value::SmallInt(n), Value::Text(x)) => {
                    Some((*o, *t, i32::from(*n), x.to_string()))
                }
                _ => None,
            },
        )
        .collect()
}

/// The sequence a `nextval('s')` default reads, as a key.
pub(crate) fn nextval_target(default_text: &str) -> Option<String> {
    let Ok(spg_sql::ast::Expr::FunctionCall { name, args, .. }) =
        spg_sql::parser::parse_expression(default_text)
    else {
        return None;
    };
    if !name.eq_ignore_ascii_case("nextval") {
        return None;
    }
    let lit = match args.first()? {
        spg_sql::ast::Expr::Literal(spg_sql::ast::Literal::String(s)) => s,
        spg_sql::ast::Expr::Cast { expr, .. } => match expr.as_ref() {
            spg_sql::ast::Expr::Literal(spg_sql::ast::Literal::String(s)) => s,
            _ => return None,
        },
        _ => return None,
    };
    // 9.0.1 (C9) — the KEY, so a `DEFAULT nextval('sa.s')` depends on
    // the sequence in `sa` and `pg_dump` orders it ahead of the table.
    Some(spg_sql::namespace::key_from_text(lit))
}

/// `pg_catalog.pg_attrdef`: a row per column with a DEFAULT, `adbin`
/// holding the default's text as `pg_get_expr` writes it (PostgreSQL keeps
/// a node tree there) under the session's path.
pub(crate) fn synth_pg_attrdef(cat: &Catalog) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
    let schema = alloc::vec![
        ColumnSchema::new("oid", DataType::Oid, false),
        ColumnSchema::new("adrelid", DataType::Oid, false),
        ColumnSchema::new("adnum", DataType::SmallInt, false),
        ColumnSchema::new("adbin", DataType::PgNodeTree, false),
    ];
    let mut rows: Vec<Row<'static>> = Vec::new();
    for tname in cat.visible_relation_keys() {
        // 9.0.0 (C9) — the loop walks KEYS; `tname` is the name a client
        // reads and `nsp` the schema column it belongs in, while every
        // catalog lookup below goes on `key`.
        let key = tname;
        let nsp = alloc::string::String::from(cat.listed_schema(&key));
        let Some(tname) = cat.listed_name(&key).map(alloc::string::String::from) else {
            continue;
        };
        // 8.0.3 — pg_class's oid for the table. A running count over the
        // visible names drifted from it past any other session's
        // temporary table, which pg_class still numbers.
        let (Some(t), Some(table_oid)) = (cat.get_by_key(&key), relation_oid(cat, &key)) else {
            continue;
        };
        for (i, col) in t.schema().columns.iter().enumerate() {
            // a SERIAL column's default is its sequence's nextval
            let serial_default;
            let enum_default;
            let generated;
            let txt = match &col.default_text {
                Some(txt) => {
                    enum_default = crate::ddl::stored_names::default_for_path(cat, col, txt);
                    &*enum_default
                }
                None if is_serial(col) => {
                    // the sequence is in the TABLE's schema and named there
                    let seq = spg_sql::namespace::qualified_key(
                        cat.listed_schema(&key),
                        &alloc::format!("{tname}_{}_seq", col.name),
                    );
                    serial_default = alloc::format!(
                        "nextval('{}'::regclass)",
                        spg_sql::namespace::display_key(&seq)
                    );
                    &serial_default
                }
                // a generated column's expression is pg_attrdef's to hold
                None => match &col.generated_stored_expr {
                    Some(expr) => {
                        generated =
                            crate::catalog_deparse::generated_text(expr, &t.schema().columns, cat);
                        &generated
                    }
                    None => continue,
                },
            };
            let adnum = t.schema().attnum_of(i);
            // Synthetic row OID: table OID × 1000 + column position. Distinct
            // per default, in a band that won't collide with table OIDs.
            let row_oid = attrdef_oid(table_oid, i32::from(adnum));
            rows.push(Row::new(alloc::vec![
                Value::BigInt(row_oid),
                Value::BigInt(table_oid),
                Value::SmallInt(adnum),
                Value::text(String::from(txt)),
            ]));
        }
    }
    // a view's own defaults, numbered as a table's are
    for key in cat.views_all().keys() {
        let Some(view_oid) = relation_oid(cat, key).filter(|_| cat.listed_name(key).is_some())
        else {
            continue;
        };
        let cols = crate::describe::describe_view_key_columns(cat, key);
        for (i, txt) in cols
            .iter()
            .enumerate()
            .filter_map(|(i, c)| Some((i, c.default_text.clone()?)))
        {
            let adnum = i16::try_from(i + 1).expect("≤ 32k view columns");
            rows.push(Row::new(alloc::vec![
                Value::BigInt(attrdef_oid(view_oid, i32::from(adnum))),
                Value::BigInt(view_oid),
                Value::SmallInt(adnum),
                Value::text(txt),
            ]));
        }
    }
    (schema, rows)
}
