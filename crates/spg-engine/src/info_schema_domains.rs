//! `information_schema.domains`, in PostgreSQL 18.6's 27 columns. A domain
//! over a built-in type describes that type as a column of it would be
//! described; one over another domain, an enum or a composite is
//! `USER-DEFINED` and names that type.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, DataType, DomainDef, Row, Value};

/// One row per domain, `information_schema`'s own five included.
pub(crate) fn rows(cat: &Catalog, catalog_name: &str) -> Vec<Row<'static>> {
    let own = information_schemas_own();
    (own.iter().chain(cat.domain_types().values()))
        .map(|d| row(cat, catalog_name, d))
        .collect()
}

/// The domains `information_schema` declares its columns over, as PostgreSQL 18.6 declares them.
pub(crate) fn information_schemas_own() -> [DomainDef; 5] {
    let domain = |name: &str, base_type: DataType| DomainDef {
        name: alloc::format!("information_schema{}{name}", spg_sql::namespace::SEP),
        base_type,
        nullable: true,
        not_null_name: None,
        default: None,
        checks: Vec::new(),
        base_domain: None,
        collation: (base_type != DataType::Int).then(|| String::from("C")),
        time_precision: None,
        interval_fields: None,
        elem_len: None,
    };
    let mut time_stamp = domain("time_stamp", DataType::Timestamptz);
    (time_stamp.collation, time_stamp.time_precision) = (None, Some(2));
    time_stamp.default = Some(String::from("CURRENT_TIMESTAMP(2)"));
    [
        domain("cardinal_number", DataType::Int),
        domain("character_data", DataType::Varchar(0)),
        domain("sql_identifier", DataType::Name),
        time_stamp,
        domain("yes_or_no", DataType::Varchar(3)),
    ]
}

fn schema_and_name(key: &str) -> (Value<'static>, Value<'static>) {
    let (schema, name) = spg_sql::namespace::split_key(key);
    let schema = if schema.is_empty() { "public" } else { schema };
    (
        Value::text(String::from(schema)),
        Value::text(String::from(name)),
    )
}

fn row(cat: &Catalog, catalog_name: &str, d: &DomainDef) -> Row<'static> {
    let catalog = || Value::text(String::from(catalog_name));
    let value = crate::ddl::domain_type::as_column(d);
    // the columns view's row for a column of the base type: [7] data_type
    // through [15] interval_precision, [16..=18] character set, [19..=21]
    // collation, [25..=27] udt, [28..=31] scope and maximum_cardinality
    let row = crate::info_schema_columns::info_column_row_in(
        cat,
        "",
        "",
        1,
        (&value, &[]),
        None,
        false,
        None,
        None,
    );
    let mut col = row.values;
    let mut take = |i: usize| core::mem::replace(&mut col[i], Value::Null);
    let collation = match (take(20), take(21)) {
        (_, Value::Null) => [Value::Null, Value::Null, Value::Null],
        (schema, name) => [catalog(), schema, name],
    };
    let (described, udt) = match d.base_domain.as_deref() {
        Some(over) => {
            let (schema, name) = schema_and_name(over);
            (
                alloc::vec![Value::text("USER-DEFINED")],
                [catalog(), schema, name],
            )
        }
        None => {
            // an array is named as format_type names it, not ARRAY
            let shown = crate::eval::pg_typeof_name_for_datatype(d.base_type);
            let data_type = match (take(7), shown) {
                (Value::Text(t), Some(s)) if t == "ARRAY" => Value::text(String::from(s)),
                (t, _) => t,
            };
            let mut described = alloc::vec![data_type];
            described.extend((8..=18).map(&mut take));
            (described, [catalog(), take(26), take(27)])
        }
    };
    let (schema, name) = schema_and_name(&d.name);
    let mut values = alloc::vec![catalog(), schema, name];
    values.push(described[0].clone());
    let typed = |i: usize| described.get(i - 7).cloned().unwrap_or(Value::Null);
    values.extend([typed(8), typed(9), typed(16), typed(17), typed(18)]);
    values.extend(collation);
    values.extend((10..=15).map(typed));
    let default = crate::ddl::stored_names::domain_default(cat, d);
    let respelled = |t: String| crate::ddl::older_spelling::stored_text(cat, &t).into_owned();
    values.push(default.map_or(Value::Null, |t| Value::text(respelled(t))));
    values.extend(udt);
    values.extend([Value::Null, Value::Null, Value::Null, Value::Null]);
    values.push(Value::text("1"));
    Row::new(values)
}
