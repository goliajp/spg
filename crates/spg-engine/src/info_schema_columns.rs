//! `information_schema.columns`, in PostgreSQL 18.6's 44 columns; the
//! MySQL session's shape is `system_catalog::mysql_info_columns`.

use alloc::string::ToString;
use alloc::vec::Vec;

use spg_storage::{Catalog, ColumnSchema, DataType, Row, Value};

use crate::system_catalog::{
    CATALOG_RELATIONS, catalog_relation_columns, information_schema_data_type, is_serial,
    mysql_column_collation, mysql_data_type_text_of, mysql_info_columns, udt_name_for,
};

/// `information_schema.columns`: every table, view, system catalog and
/// `information_schema` relation's columns.
use crate::system_catalog::extension_types as ext;

pub(crate) fn synth_information_schema_columns(
    cat: &Catalog,
    mysql: bool,
    // a MySQL session's database name, which reflection filters `table_schema` by
    schema_name: &str,
) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
    if mysql {
        return mysql_info_columns(cat, schema_name);
    }
    // PostgreSQL 18.6's 44 columns, from the list the view's own entry uses
    let schema = crate::info_schema::info_schema_columns("columns")
        .expect("information_schema.columns is listed");
    // MySQL's view adds `column_type` (the declared type with its width) and
    // `character_set_name`, in the MySQL dialect only
    let mut rows: Vec<Row<'static>> = Vec::new();
    for tname in cat.visible_relation_keys() {
        // the loop walks keys; `tname` and `nsp` are what a client reads
        let key = tname;
        let nsp = alloc::string::String::from(cat.listed_schema(&key));
        let Some(tname) = cat.listed_name(&key).map(alloc::string::String::from) else {
            continue;
        };
        // A materialized view is not in information_schema (not SQL standard), as in its `tables`.
        if cat.materialized_views().contains_key(&key) {
            continue;
        }
        let Some(t) = cat.get_by_key(&key) else {
            continue;
        };
        let attnums = t.schema().attnums();
        for (i, col) in t.schema().columns.iter().enumerate() {
            // PG's ordinal_position is the column number, gaps and all
            let ordinal = i32::from(attnums[i]);
            // in the relation's own schema
            let identity = col
                .identity
                .and_then(|_| identity_sequence_of(cat, &key, &col.name));
            let array_of = crate::user_type_arrays::column_user_type(cat, col).filter(|(_, a)| *a);
            rows.push(info_column_row_in(
                cat,
                &nsp,
                &tname,
                ordinal,
                (col, &t.schema().columns),
                None,
                false,
                identity,
                array_of.map(|(k, _)| k),
            ));
        }
    }
    // view columns; a body that does not fully resolve contributes nothing
    for (vkey, view) in cat.views_all() {
        // another session's temporary view is not listed; a view has a schema of its own
        if !cat.in_current_database(vkey) {
            continue;
        }
        let vnsp = alloc::string::String::from(cat.listed_schema(vkey));
        let Some(vname) = cat.listed_name(vkey) else {
            continue;
        };
        // asked of the key: the bare name finds no view in another schema
        let cols = crate::describe::describe_view_key_columns(cat, vkey);
        // writable when the view is auto-updatable and the column a plain
        // base column, as the write path asks
        let updatable = crate::dml::view_is_auto_updatable(cat, view);
        let simple = crate::dml::view_simple_column_names(cat, view);
        for (i, col) in cols.iter().enumerate() {
            #[allow(clippy::cast_possible_wrap)]
            let ordinal = (i + 1) as i32;
            let writable = updatable && simple.iter().any(|n| n == &col.name);
            rows.push(info_column_row_in(
                cat,
                &vnsp,
                vname,
                ordinal,
                (col, &cols),
                Some(writable),
                false,
                None,
                None,
            ));
        }
    }
    // the system catalogs' own columns (PG 18.6: 34 rows for pg_class)
    for (name, _, relkind, _) in CATALOG_RELATIONS {
        let Some(cols) = catalog_relation_columns(name, cat) else {
            continue;
        };
        let updatable = (*relkind == "v").then_some(false);
        for (i, col) in cols.iter().enumerate() {
            #[allow(clippy::cast_possible_wrap)]
            let ordinal = (i + 1) as i32;
            rows.push(info_column_row_in(
                cat,
                "pg_catalog",
                name,
                ordinal,
                (col, &cols),
                updatable,
                false,
                None,
                None,
            ));
        }
    }
    // and `information_schema`'s own (PG 18.6: 696 rows)
    for name in crate::info_schema::info_schema_relation_names() {
        let Some(cols) = crate::info_schema::info_schema_columns(name) else {
            continue;
        };
        for (i, col) in cols.iter().enumerate() {
            #[allow(clippy::cast_possible_wrap)]
            let ordinal = (i + 1) as i32;
            rows.push(info_column_row_in(
                cat,
                "information_schema",
                name,
                ordinal,
                (col, &cols),
                Some(false),
                false,
                None,
                None,
            ));
        }
    }
    (schema, rows)
}

/// The same row, in a named schema.
pub(crate) fn info_column_row_in(
    cat: &Catalog,
    table_schema: &str,
    rel: &str,
    ordinal: i32,
    (col, siblings): (&ColumnSchema, &[ColumnSchema]),
    view_updatable: Option<bool>,
    mysql: bool,
    identity: Option<&spg_storage::SequenceDef>,
    array_of: Option<&str>,
) -> Row<'static> {
    // column_default: the DEFAULT as pg_get_expr gives it, else a serial's nextval, else NULL
    let default_text: Value<'static> = if let Some(txt) = &col.default_text {
        let shown = crate::ddl::stored_names::default_for_path(cat, col, txt);
        Value::text(crate::ddl::older_spelling::stored_text(cat, &shown).into_owned())
    } else if is_serial(col) {
        // 9.0.2 (C9) — in the table's own schema; see `synth_pg_attrdef`.
        let seq = alloc::format!("{rel}_{}_seq", col.name);
        Value::text(if table_schema.starts_with("pg_temp") {
            alloc::format!("nextval('{}'::regclass)", spg_sql::keywords::quote(&seq))
        } else {
            let key = spg_sql::namespace::qualified_key(table_schema, &seq);
            crate::sequence::names::shown_default(cat, &cat.in_this_database(&key))
        })
    } else {
        Value::Null
    };
    let (num_prec, num_scale): (Value<'static>, Value<'static>) = match col.ty {
        DataType::SmallInt => (Value::Int(16), Value::Int(0)),
        DataType::Int => (Value::Int(32), Value::Int(0)),
        DataType::BigInt => (Value::Int(64), Value::Int(0)),
        DataType::Float => (Value::Int(53), Value::Null),
        // v7.39 (round 269) — real carries 24 bits of mantissa.
        DataType::Real => (Value::Int(24), Value::Null),
        // an unconstrained numeric has no precision to report
        DataType::Numeric { precision: 0, .. } => (Value::Null, Value::Null),
        DataType::Numeric { precision, scale } => (
            Value::Int(i32::from(precision)),
            // a negative declared scale reads as 2048 + scale, the masked
            // typmod field (PG: -2 → 2046)
            Value::Int(if scale < 0 {
                2048 + i32::from(scale)
            } else {
                i32::from(scale)
            }),
        ),
        _ => (Value::Null, Value::Null),
    };
    let udt: &str = udt_name_for(col);
    // the declared precision, 6 when none was written, 0 for a date
    let dt_prec: Value<'static> = match col.ty {
        DataType::Date => Value::Int(0),
        DataType::Time
        | DataType::TimeTz
        | DataType::Timestamp
        | DataType::Timestamptz
        | DataType::Interval => Value::Int(col.time_precision.map_or(6, i32::from)),
        _ => Value::Null,
    };
    // An enum or composite column is USER-DEFINED and names its own type; a domain column describes
    // its base type and names the domain. A column of a user type's array is an ARRAY of `_<type>`.
    let user_type = (col.user_enum_type.as_deref())
        .or(col.user_composite_type.as_deref())
        .or(col.user_range_type.as_deref())
        .filter(|_| array_of.is_none());
    let type_key_parts = |key: &str| {
        let (schema, name) = spg_sql::namespace::split_key(key);
        let schema = if schema.is_empty() { "public" } else { schema };
        (
            Value::text(alloc::string::String::from(schema)),
            Value::text(alloc::string::String::from(name)),
        )
    };
    let (udt_schema, udt_name) = match (user_type, array_of) {
        (Some(t), _) => type_key_parts(t),
        (_, Some(t)) => {
            let (schema, name) = type_key_parts(t);
            (
                schema,
                Value::text(alloc::format!("_{}", crate::eval::value_to_text(&name))),
            )
        }
        // an extension's type (`halfvec` is vector's) is named in the extension's schema
        _ => match ext::data_type_oid(cat, col.ty).and_then(|oid| ext::name_of_oid(cat, oid)) {
            Some((t, array)) => {
                let schema = ext::extension_of(t).and_then(|x| cat.extensions().get(x).cloned());
                let name = alloc::format!("{}{t}", if array { "_" } else { "" });
                (Value::text(schema.unwrap_or_default()), Value::text(name))
            }
            None => (Value::text("pg_catalog"), Value::text::<&str>(udt)),
        },
    };
    let (domain_catalog, domain_schema, domain_name) = match col
        .user_domain_type
        .as_deref()
        .filter(|_| array_of.is_none())
    {
        Some(d) => {
            let (schema, name) = type_key_parts(d);
            (Value::text("spg"), schema, name)
        }
        None => (Value::Null, Value::Null, Value::Null),
    };
    let data_type = if user_type.is_some() && !mysql {
        Value::text("USER-DEFINED")
    } else {
        Value::text(if mysql {
            mysql_data_type_text_of(col)
        } else {
            information_schema_data_type(col.ty)
        })
    };
    let (collation_catalog, collation_schema, collation_name) = match &col.collation_name {
        _ if mysql => match mysql_column_collation(col) {
            Value::Null => (Value::Null, Value::Null, Value::Null),
            n => (Value::text("spg"), Value::text("pg_catalog"), n),
        },
        None => (Value::Null, Value::Null, Value::Null),
        Some(n) => {
            let (schema, name) =
                crate::info_schema_collation::schema_and_name(cat, n, col.collation_oid);
            (Value::text("spg"), schema, name)
        }
    };
    let char_len: Option<u32> = match col.ty {
        DataType::Varchar(n) | DataType::Char(n) if n > 0 && user_type.is_none() => Some(n),
        _ => None,
    };
    // Four bytes a character in UTF8; an unbounded string, PG's 1 GB.
    let octet_len = match (col.ty, char_len) {
        (_, Some(n)) => i32::try_from(n.saturating_mul(4)).map_or(Value::Null, Value::Int),
        (DataType::Text | DataType::Varchar(_), None) if user_type.is_none() => {
            Value::Int(1_073_741_824)
        }
        _ => Value::Null,
    };
    let identity_field = |f: fn(&spg_storage::SequenceDef) -> i64| {
        identity.map_or(Value::Null, |seq| Value::text(alloc::format!("{}", f(seq))))
    };
    // a view's columns are all nullable in PG, even over a NOT NULL base column, and a NOT NULL
    // domain's column is not
    let nullable = view_updatable.is_some()
        || (col.nullable && !crate::ddl::domain_type::column_refuses_null(cat, col));
    Row::new(alloc::vec![
        Value::text("spg"),
        Value::text(alloc::string::String::from(table_schema)),
        Value::text(rel.to_string()),
        Value::text(col.name.clone()),
        Value::Int(ordinal),
        default_text,
        Value::text::<&str>(if nullable { "YES" } else { "NO" }),
        data_type,
        char_len.map_or(Value::Null, |n| i32::try_from(n)
            .map_or(Value::Null, Value::Int)),
        octet_len,
        num_prec.clone(),
        // NUMERIC states its precision in decimal digits; every other numeric type in bits.
        match col.ty {
            DataType::Numeric { .. } => Value::Int(10),
            _ if matches!(num_prec, Value::Null) => Value::Null,
            _ => Value::Int(2),
        },
        num_scale,
        dt_prec,
        // interval_type, interval_precision, character_set_{catalog,schema,name}
        crate::eval::cast::interval::information_schema_type(col),
        Value::Null,
        Value::Null,
        Value::Null,
        Value::Null,
        collation_catalog,
        collation_schema,
        collation_name,
        domain_catalog,
        domain_schema,
        domain_name,
        Value::text("spg"),
        udt_schema,
        udt_name,
        // scope_{catalog,schema,name}, maximum_cardinality
        Value::Null,
        Value::Null,
        Value::Null,
        Value::Null,
        Value::text(alloc::format!("{ordinal}")),
        Value::text("NO"),
        // v7.39 (round 248) — a SERIAL column is NOT identity in PG
        // (is_identity keys off GENERATED … AS IDENTITY).
        Value::text::<&str>(if col.identity.is_some() { "YES" } else { "NO" }),
        match col.identity {
            Some(k) => Value::text::<&str>(k.generation()),
            None => Value::Null,
        },
        identity_field(|s| s.start),
        identity_field(|s| s.increment),
        identity_field(|s| s.max_value),
        identity_field(|s| s.min_value),
        Value::text::<&str>(if identity.is_some_and(|s| s.cycle) {
            "YES"
        } else {
            "NO"
        }),
        Value::text::<&str>(if col.generated_stored_expr.is_some() {
            "ALWAYS"
        } else {
            "NEVER"
        }),
        match &col.generated_stored_expr {
            Some(src) => {
                let shown = crate::catalog_deparse::generated_text(src, siblings, cat);
                Value::text(crate::ddl::older_spelling::stored_text(cat, &shown).into_owned())
            }
            None => Value::Null,
        },
        Value::text::<&str>(match view_updatable {
            Some(false) => "NO",
            _ => "YES",
        }),
    ])
}

/// The sequence behind an identity column.
fn identity_sequence_of<'a>(
    cat: &'a Catalog,
    table_key: &str,
    column: &str,
) -> Option<&'a spg_storage::SequenceDef> {
    cat.sequences_all().values().find(|s| {
        s.owned_by
            .as_ref()
            .is_some_and(|(t, c)| t == table_key && c == column)
    })
}
