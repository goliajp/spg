//! `information_schema.columns`, in PostgreSQL 18.6's 44 columns; the
//! MySQL session's shape is `system_catalog::mysql_info_columns`.

use alloc::string::ToString;
use alloc::vec::Vec;

use spg_storage::{Catalog, ColumnSchema, DataType, Row, Value};

use crate::system_catalog::{
    CATALOG_RELATIONS, catalog_relation_columns, information_schema_data_type, is_serial,
    mysql_column_collation, mysql_data_type_text_of, mysql_info_columns, udt_name_for,
};

/// v7.16.2 — synthesise `information_schema.columns`. mailrs
/// queries are of shape `SELECT 1 FROM information_schema.columns
/// WHERE table_name = … AND column_name = … AND data_type = …` —
/// the v7.16.2 view returns the columns mailrs probes; broader
/// PG-spec parity (ordinal_position, is_nullable, character_
/// maximum_length, udt_name, …) lands as needed.
pub(crate) fn synth_information_schema_columns(
    cat: &Catalog,
    mysql: bool,
    // v7.39.2 — the name a MySQL session calls its database. Every row's
    // `TABLE_SCHEMA` carries it, because the canonical MySQL reflection
    // query is `WHERE table_schema = DATABASE()` and this view answered
    // `public` to it — so Django's introspection, Rails' schema dumper
    // and every JDBC tool were told the database has no tables at all.
    schema_name: &str,
) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
    if mysql {
        return mysql_info_columns(cat, schema_name);
    }
    // PostgreSQL 18.6's 44 columns in its order, from the same list the
    // view's own entry in this view is built from, so the two cannot
    // disagree.
    let schema = crate::info_schema::info_schema_columns("columns")
        .expect("information_schema.columns is listed");
    // v7.39 (round 362, M18) — MySQL's `information_schema.columns` has a
    // `column_type` column PG has no equivalent of: the full declared
    // type WITH its display width (`int(11)`, `varchar(10)`,
    // `decimal(10,2)`), which SQLAlchemy's mysql reflection reads to
    // recover a column's length and unsigned-ness. It is appended only in
    // the MySQL dialect, so the view's shape stays PG's on a PG session
    // (a PG query naming `column_type` still errors, as it does in PG).
    // v7.39 — and the charset a MySQL reflection reads to learn how a
    // column compares. `SELECT CHARACTER_SET_NAME FROM
    // information_schema.COLUMNS` errored with "column does not exist",
    // so an ORM could not tell a case-insensitive column from a binary
    // one. Measured on MySQL 9.7.2: character types report `utf8mb4`,
    // and int, decimal, date, blob and varbinary report NULL.
    //
    // Its partner `collation_name` is NOT appended here: PG's own view
    // already has that column, and a second one of the same name is
    // simply not the one a query resolves to. The first attempt did
    // exactly that, and the tell was a half-right answer — the charset
    // filled in and the collation still NULL. The existing column
    // answers in MySQL's terms on a MySQL session instead.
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
        // v7.39 (round 536) — a MATERIALIZED VIEW is not in this view.
        // PG omits them from information_schema entirely (they are not in
        // the SQL standard), and `information_schema.tables` here already
        // did — so SPG listed a relation that had columns and no table
        // row, disagreeing with PG and with itself.
        if cat.materialized_views().contains_key(&key) {
            continue;
        }
        let Some(t) = cat.get_by_key(&key) else {
            continue;
        };
        for (i, col) in t.schema().columns.iter().enumerate() {
            #[allow(clippy::cast_possible_wrap)]
            let ordinal = (i + 1) as i32;
            // 9.0.0 (C9) — in the relation's own schema. `info_column_row`
            // says `public`, which was every relation before a schema
            // could hold one.
            let identity = col
                .identity
                .and_then(|_| identity_sequence_of(cat, &key, &col.name));
            rows.push(info_column_row_in(
                &nsp, &tname, ordinal, col, None, false, identity,
            ));
        }
    }
    // v7.39 (round 268) — view columns. The view reported NO rows for a
    // view before this, so a reflection tool saw every view as a
    // relation with no columns at all. Shapes whose body does not fully
    // resolve contribute nothing rather than a guess.
    for (vkey, _) in cat.views_all() {
        // v7.39 (round 469) — a temporary view belongs to one session; the
        // others must not see it listed under its mangled storage name.
        //
        // 9.0.0 (C9) — and a view has a schema of its own.
        if !cat.in_current_database(vkey) {
            continue;
        }
        let vnsp = alloc::string::String::from(cat.listed_schema(vkey));
        let Some(vname) = cat.listed_name(vkey) else {
            continue;
        };
        // 9.0.0 (C9) — the three questions are asked of the KEY, which
        // is what the view registry is keyed by; the bare name finds
        // nothing for a view in another schema, so its columns were
        // listed nowhere.
        let cols = crate::describe::describe_view_columns(cat, vkey);
        // A column is writable only if the view itself is auto-updatable
        // AND the column is a plain base column — the same two questions
        // the write path asks (round 267).
        let updatable = crate::dml::view_is_auto_updatable(cat, vkey);
        let simple = crate::dml::view_simple_column_names(cat, vkey);
        for (i, col) in cols.iter().enumerate() {
            #[allow(clippy::cast_possible_wrap)]
            let ordinal = (i + 1) as i32;
            let writable = updatable && simple.iter().any(|n| n == &col.name);
            rows.push(info_column_row_in(
                &vnsp,
                vname,
                ordinal,
                col,
                Some(writable),
                false,
                None,
            ));
        }
    }
    // 9.0.0 — the system catalogs' own columns. PostgreSQL 18.6 answers
    // 34 rows for `WHERE table_name='pg_class'` and SPG answered none,
    // so a tool reflecting through `information_schema` was told the
    // catalogs have no columns — or do not exist.
    for (name, _, relkind, _) in CATALOG_RELATIONS {
        let Some(cols) = catalog_relation_columns(name, cat) else {
            continue;
        };
        let updatable = (*relkind == "v").then_some(false);
        for (i, col) in cols.iter().enumerate() {
            #[allow(clippy::cast_possible_wrap)]
            let ordinal = (i + 1) as i32;
            rows.push(info_column_row_in(
                "pg_catalog",
                name,
                ordinal,
                col,
                updatable,
                false,
                None,
            ));
        }
    }
    // 9.0.0 (N20) — and `information_schema`'s own columns. PG 18.6
    // answers 696 rows for its own schema and SPG answered none, so a
    // tool reflecting the whole database saw `information_schema` as
    // empty — the same defect as the catalogs above, one schema over.
    for name in crate::info_schema::info_schema_relation_names() {
        let Some(cols) = crate::info_schema::info_schema_columns(name) else {
            continue;
        };
        for (i, col) in cols.iter().enumerate() {
            #[allow(clippy::cast_possible_wrap)]
            let ordinal = (i + 1) as i32;
            rows.push(info_column_row_in(
                "information_schema",
                name,
                ordinal,
                col,
                Some(false),
                false,
                None,
            ));
        }
    }
    (schema, rows)
}

/// 9.0.0 — the same row, in a named schema. Every caller said `public`
/// because the catalogs were not listed at all.
fn info_column_row_in(
    table_schema: &str,
    rel: &str,
    ordinal: i32,
    col: &ColumnSchema,
    view_updatable: Option<bool>,
    mysql: bool,
    identity: Option<&spg_storage::SequenceDef>,
) -> Row<'static> {
    // column_default: v7.38 (read01) — the deparsed source text of the
    // DEFAULT expression (cached at CREATE TABLE), matching PG's
    // pg_get_expr output. Falls back to the serial nextval
    // spelling, else NULL.
    let default_text: Value<'static> = if let Some(txt) = &col.default_text {
        Value::text(txt.clone())
    } else if is_serial(col) {
        // 9.0.2 (C9) — in the table's own schema; see `synth_pg_attrdef`.
        let seq = spg_sql::namespace::qualified_key(
            table_schema,
            &alloc::format!("{rel}_{}_seq", col.name),
        );
        Value::text(alloc::format!(
            "nextval('{}'::regclass)",
            spg_sql::namespace::display_key(&seq)
        ))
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
        // v7.39 (round 272) — an UNCONSTRAINED `numeric` (the 0/0
        // sentinel) has no precision to report; PG leaves both NULL
        // there, and reporting 0 said the column holds nothing.
        DataType::Numeric { precision: 0, .. } => (Value::Null, Value::Null),
        DataType::Numeric { precision, scale } => (
            Value::Int(i32::from(precision)),
            // v7.39 (round 273) — PG reports a NEGATIVE declared scale
            // as 2048 + scale here (measured: -2 → 2046, -5 → 2043,
            // -1000 → 1048). Its typmod is stored masked and
            // information_schema reads the raw field.
            Value::Int(if scale < 0 {
                2048 + i32::from(scale)
            } else {
                i32::from(scale)
            }),
        ),
        _ => (Value::Null, Value::Null),
    };
    let udt: &str = udt_name_for(col);
    // v7.39 (round 248) — datetime_precision: PG reports 6 for the
    // microsecond-carrying types and 0 for date.
    let dt_prec: Value<'static> = match col.ty {
        DataType::Date => Value::Int(0),
        DataType::Time | DataType::Timestamp | DataType::Timestamptz | DataType::Interval => {
            Value::Int(6)
        }
        _ => Value::Null,
    };
    // An enum or composite column is USER-DEFINED and names its own type;
    // a domain column describes its base type and names the domain.
    let user_type = col
        .user_enum_type
        .as_deref()
        .or(col.user_composite_type.as_deref());
    let type_key_parts = |key: &str| {
        let (schema, name) = spg_sql::namespace::split_key(key);
        let schema = if schema.is_empty() { "public" } else { schema };
        (
            Value::text(alloc::string::String::from(schema)),
            Value::text(alloc::string::String::from(name)),
        )
    };
    let (udt_schema, udt_name) = match user_type {
        Some(t) => type_key_parts(t),
        None => (Value::text("pg_catalog"), Value::text::<&str>(udt)),
    };
    let (domain_catalog, domain_schema, domain_name) = match col.user_domain_type.as_deref() {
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
    let collation_name = if mysql {
        mysql_column_collation(col)
    } else {
        match col.collation_name.as_deref() {
            Some(n) => Value::text::<&str>(n),
            None => Value::Null,
        }
    };
    let (collation_catalog, collation_schema) = if matches!(collation_name, Value::Null) {
        (Value::Null, Value::Null)
    } else {
        (Value::text("spg"), Value::text("pg_catalog"))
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
    Row::new(alloc::vec![
        Value::text("spg"),
        Value::text(alloc::string::String::from(table_schema)),
        Value::text(rel.to_string()),
        Value::text(col.name.clone()),
        Value::Int(ordinal),
        default_text,
        // A view's columns are all nullable in PG, even over a NOT
        // NULL base column: the rows are a query result and the base
        // constraint is not carried through.
        Value::text::<&str>(if view_updatable.is_some() || col.nullable {
            "YES"
        } else {
            "NO"
        }),
        data_type,
        char_len.map_or(Value::Null, |n| i32::try_from(n)
            .map_or(Value::Null, Value::Int)),
        octet_len,
        num_prec.clone(),
        // NUMERIC states its precision in decimal digits; every
        // other numeric type states it in bits.
        match col.ty {
            DataType::Numeric { .. } => Value::Int(10),
            _ if matches!(num_prec, Value::Null) => Value::Null,
            _ => Value::Int(2),
        },
        num_scale,
        dt_prec,
        // interval_type, interval_precision, character_set_{catalog,schema,name}
        Value::Null,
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
            Some(src) => Value::text(src.clone()),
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
