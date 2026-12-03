//! What `information_schema`'s scalar helpers work out: an index's column
//! positions, and the facts a type and its typmod hold.

use super::*;

/// Where the column numbered `attnum` stands among the index's, from 1.
pub(super) fn index_position(index: i64, attnum: i64, ctx: &EvalContext<'_>) -> Value<'static> {
    let Some(cat) = ctx.catalog else {
        return Value::Null;
    };
    let (cols, rows) = crate::system_catalog::synth_pg_index_raw(cat);
    let at = |name: &str| cols.iter().position(|c| c.name == name);
    let (Some(oid), Some(key)) = (at("indexrelid"), at("indkey")) else {
        return Value::Null;
    };
    rows.iter()
        .find(|r| oid_arg(r.values.get(oid)) == Some(index))
        .and_then(|r| crate::eval::values::array_elements(r.values.get(key)?))
        .and_then(|keys| keys.iter().position(|k| oid_arg(Some(k)) == Some(attnum)))
        .and_then(|p| i32::try_from(p + 1).ok())
        .map_or(Value::Null, Value::Int)
}

/// A column's type, or its typmod, seen through a domain: the domain's
/// base when `typ` is one, else the attribute's own. `None` where the
/// values are not the two catalogs' rows.
pub(super) fn true_type(id: bool, att: &Value<'_>, typ: &Value<'_>) -> Option<Value<'static>> {
    let field = |v: &Value<'_>, f: &str| match v {
        Value::Composite(fields) => fields
            .iter()
            .find(|(n, _)| n == f)
            .map(|(_, v)| v.clone().into_owned()),
        _ => None,
    };
    let domain = match field(typ, "typtype")? {
        Value::Char1(c) => c == b'd',
        Value::Text(t) => t == "d",
        _ => false,
    };
    match (domain, id) {
        (true, true) => field(typ, "typbasetype"),
        (true, false) => field(typ, "typtypmod"),
        (false, true) => field(att, "atttypid"),
        (false, false) => field(att, "atttypmod"),
    }
}

/// What the helpers that read a type and its typmod answer; `None` is NULL.
pub(super) fn type_fact(helper: &str, typid: i64, typmod: i64) -> Option<i64> {
    const TEXT: i64 = 25;
    const BPCHAR: i64 = 1042;
    const VARCHAR: i64 = 1043;
    const BIT: i64 = 1560;
    const VARBIT: i64 = 1562;
    const NUMERIC: i64 = 1700;
    let declared = |n: i64| (typmod != -1).then_some(n);
    match (helper, typid) {
        ("_pg_char_max_length", BPCHAR | VARCHAR) => declared(typmod - 4),
        ("_pg_char_max_length", BIT | VARBIT) => declared(typmod),
        // a character type with no declared length holds up to 1 GB
        ("_pg_char_octet_length", TEXT | BPCHAR | VARCHAR) if typmod == -1 => Some(1 << 30),
        // UTF-8 takes up to four bytes a character
        ("_pg_char_octet_length", BPCHAR | VARCHAR) => Some((typmod - 4) * 4),
        ("_pg_numeric_precision", 21) => Some(16),
        ("_pg_numeric_precision", 23) => Some(32),
        ("_pg_numeric_precision", 20) => Some(64),
        ("_pg_numeric_precision", 700) => Some(24),
        ("_pg_numeric_precision", 701) => Some(53),
        ("_pg_numeric_precision", NUMERIC) => declared(((typmod - 4) >> 16) & 0xFFFF),
        ("_pg_numeric_precision_radix", 21 | 23 | 20 | 700 | 701) => Some(2),
        ("_pg_numeric_precision_radix", NUMERIC) => Some(10),
        ("_pg_numeric_scale", 21 | 23 | 20) => Some(0),
        ("_pg_numeric_scale", NUMERIC) => declared((typmod - 4) & 0xFFFF),
        ("_pg_datetime_precision", 1082) => Some(0),
        ("_pg_datetime_precision", 1083 | 1114 | 1184 | 1266) => {
            Some(if typmod < 0 { 6 } else { typmod })
        }
        ("_pg_datetime_precision", 1186) => {
            let precision = typmod & 0xFFFF;
            Some(if typmod < 0 || precision == 0xFFFF {
                6
            } else {
                precision
            })
        }
        _ => None,
    }
}
