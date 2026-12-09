//! `information_schema.attributes`: a composite type's fields, described as
//! `information_schema.columns` describes a table's columns, with the
//! precision, length and interval fields each field's type declares.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::interval_typmod::IntervalTypmod;
use spg_storage::{Catalog, ColumnSchema, CompositeDef, DataType, Row, Value};

use super::field_atttypmod;

/// A field as a column of its type: its modifier unpacked to where a
/// column keeps it, and the user type it names.
fn field_column(cat: &Catalog, def: &CompositeDef, i: usize) -> (ColumnSchema, Option<String>) {
    let (name, ty) = &def.fields[i];
    let mut col = ColumnSchema::new(name.clone(), *ty, true);
    let typmod = field_atttypmod(def, i);
    match ty {
        DataType::Interval => {
            let t = IntervalTypmod::from_typmod(typmod).unwrap_or_default();
            (col.time_precision, col.interval_fields) = (t.precision, t.fields);
        }
        DataType::Time | DataType::TimeTz | DataType::Timestamp | DataType::Timestamptz => {
            col.time_precision = u8::try_from(typmod).ok();
        }
        _ => {}
    }
    col.collation_name = def.field_collations.get(i).cloned().flatten();
    let user = def.field_user_types.get(i).cloned().flatten();
    let array = def
        .field_ndims
        .get(i)
        .copied()
        .flatten()
        .is_some_and(|n| n > 0);
    if let Some(u) = user.as_ref().filter(|_| !array) {
        if cat.enum_types().get(u).is_some() {
            col.user_enum_type = Some(u.clone());
        } else if cat.domain_types().get(u).is_some() {
            col.user_domain_type = Some(u.clone());
        } else {
            col.user_composite_type = Some(u.clone());
        }
    }
    (col, user.filter(|_| array))
}

pub(crate) fn synth_information_schema_attributes(
    cat: &Catalog,
) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
    let schema = crate::info_schema::info_schema_columns("attributes")
        .expect("information_schema.attributes is listed");
    let mut rows: Vec<Row<'static>> = Vec::new();
    for (key, def) in cat.composite_types_here() {
        let (type_schema, type_name) = spg_sql::namespace::split_key(key);
        let type_schema = if type_schema.is_empty() {
            "public"
        } else {
            type_schema
        };
        for i in 0..def.fields.len() {
            let (col, array_of) = field_column(cat, def, i);
            #[allow(clippy::cast_possible_wrap)]
            let ordinal = (i + 1) as i32;
            let c = crate::info_schema_columns::info_column_row_in(
                cat,
                type_schema,
                type_name,
                ordinal,
                (&col, &[]),
                None,
                false,
                None,
                array_of.as_deref(),
            );
            let v = |at: usize| c.values[at].clone();
            let mut out: Vec<Value<'static>> = (0..5).map(v).collect();
            // attribute_default, is_nullable, then the column's data_type and lengths
            out.extend([Value::Null, Value::text("YES"), v(7), v(8), v(9)]);
            // character_set_*, collation_*, numeric_*, datetime and interval
            out.extend([16, 17, 18, 19, 20, 21, 10, 11, 12, 13, 14, 15].map(v));
            // attribute_udt_*, scope_*, maximum_cardinality, dtd_identifier
            out.extend([25, 26, 27, 28, 29, 30, 31, 32].map(v));
            out.push(Value::text("NO"));
            rows.push(Row::new(out));
        }
    }
    (schema, rows)
}
