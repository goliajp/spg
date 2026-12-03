//! The helper functions `information_schema` keeps for its own views
//! (`_pg_char_max_length`, `_pg_expandarray`, …), which answer only a call
//! that reaches that schema; a bare one the search path takes there is
//! bound to its qualified name before it runs. Matches PG18 behavior.

use super::*;

/// What a parameter is declared as.
#[derive(Clone, Copy)]
enum Param {
    Oid,
    Int4,
    Int2,
    AnyArray,
    /// a row of this catalog
    RowOf(&'static str),
}

use Param::{AnyArray, Int2, Int4, Oid, RowOf};

const TYPE_AND_MOD: &[Param] = &[Oid, Int4];
const ATTRIBUTE_AND_TYPE: &[Param] = &[RowOf("pg_attribute"), RowOf("pg_type")];

const HELPERS: &[(&str, &[Param])] = &[
    ("_pg_char_max_length", TYPE_AND_MOD),
    ("_pg_char_octet_length", TYPE_AND_MOD),
    ("_pg_datetime_precision", TYPE_AND_MOD),
    ("_pg_expandarray", &[AnyArray]),
    ("_pg_index_position", &[Oid, Int2]),
    ("_pg_interval_type", TYPE_AND_MOD),
    ("_pg_numeric_precision", TYPE_AND_MOD),
    ("_pg_numeric_precision_radix", TYPE_AND_MOD),
    ("_pg_numeric_scale", TYPE_AND_MOD),
    ("_pg_truetypid", ATTRIBUTE_AND_TYPE),
    ("_pg_truetypmod", ATTRIBUTE_AND_TYPE),
];

/// Whether `bare` is a helper's name.
pub(crate) fn is_helper(bare: &str) -> bool {
    // asked of every call evaluated
    bare.starts_with("_pg_") && HELPERS.iter().any(|(h, _)| *h == bare)
}

/// The helper a call keyed `name` reaches, by its bare name.
pub(crate) fn qualified(name: &str) -> Option<&str> {
    let bare = name
        .strip_prefix("information_schema")?
        .strip_prefix(spg_sql::namespace::SEP)?;
    is_helper(bare).then_some(bare)
}

/// The helper a call written `name` reaches: through its schema, or bare
/// where the search path lists that and no user function comes first.
pub(crate) fn reached<'n>(cat: Option<&spg_storage::Catalog>, name: &'n str) -> Option<&'n str> {
    qualified(name).or_else(|| {
        let on_path = |cat: &spg_storage::Catalog| {
            cat.schema_on_path("information_schema") && cat.functions_on_path(name).is_empty()
        };
        (is_helper(name) && cat.is_some_and(on_path)).then_some(name)
    })
}

/// The type a call of a helper has; the set-returning one's is a record.
pub(crate) fn result_type(helper: &str) -> Option<DataType> {
    match helper {
        "_pg_expandarray" => None,
        "_pg_interval_type" => Some(DataType::Text),
        "_pg_truetypid" => Some(DataType::Oid),
        _ => Some(DataType::Int),
    }
}

impl Param {
    /// Whether an argument of the type an error names `ty` can be given.
    fn takes(self, ty: &str) -> bool {
        ty == "unknown"
            || match self {
                Oid => {
                    matches!(ty, "oid" | "smallint" | "integer" | "bigint") || ty.starts_with("reg")
                }
                Int4 => matches!(ty, "integer" | "smallint"),
                Int2 => ty == "smallint",
                AnyArray => ty.ends_with("[]") || matches!(ty, "int2vector" | "oidvector"),
                RowOf(catalog) => ty == catalog,
            }
    }
}

/// The refusal of `helper`, called as `written` with arguments of `types`, when it takes
/// no such ones.
pub(crate) fn refused(helper: &str, written: &str, types: &[String]) -> Option<EvalError> {
    let (_, params) = HELPERS.iter().find(|(h, _)| *h == helper)?;
    let fits = params.len() == types.len() && params.iter().zip(types).all(|(p, t)| p.takes(t));
    (!fits).then(|| no_such(written, &types.join(", ")))
}

fn no_such(written: &str, types: &str) -> EvalError {
    let name = spg_sql::namespace::display_key(written);
    EvalError::TypeMismatch {
        detail: format!("function {name}({types}) does not exist{NO_FUNCTION_HINT}"),
    }
}

/// The error for a helper called as `written` with values it does not take.
pub(crate) fn missing(written: &str, args: &[Value<'_>]) -> EvalError {
    no_such(written, &arg_type_list(args))
}

/// The call `name(args)` of a helper it reaches.
#[inline(never)]
pub(crate) fn eval(
    name: &str,
    args: &[Expr],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    let mut vals = Vec::with_capacity(args.len());
    for a in args {
        vals.push(crate::eval::eval_expr(a, row, ctx)?);
    }
    call(spg_sql::namespace::bare_of(name), name, &vals, ctx)
}

/// The helper `helper`, called as `written`, over `args`; each answers NULL for a NULL one.
fn call(
    helper: &str,
    written: &str,
    args: &[Value<'_>],
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    if helper == "_pg_expandarray" {
        return Err(EvalError::Raised {
            sqlstate: "0A000".into(),
            message: "set-valued function called in context that cannot accept a set".into(),
        });
    }
    let [first, second] = args else {
        return Err(missing(written, args));
    };
    if first.is_null() || second.is_null() {
        return Ok(Value::Null);
    }
    if matches!(helper, "_pg_truetypid" | "_pg_truetypmod") {
        return true_type(helper == "_pg_truetypid", first, second)
            .ok_or_else(|| missing(written, args));
    }
    let (Some(oid), Some(n)) = (number(first), number(second)) else {
        return Err(missing(written, args));
    };
    match helper {
        "_pg_index_position" => Ok(index_position(oid, n, ctx)),
        "_pg_interval_type" if oid == 1186 => {
            let shown =
                apply_function("format_type", &[Value::BigInt(oid), Value::BigInt(n)], ctx)?;
            let Value::Text(shown) = &shown else {
                return Ok(Value::Null);
            };
            // the fields follow `interval`, a precision and a space
            let fields = shown.strip_prefix("interval").and_then(|rest| {
                rest.trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, '(' | ')'))
                    .strip_prefix(' ')
            });
            Ok(fields.map_or(Value::Null, |f| Value::text(f.to_uppercase())))
        }
        _ => match type_fact(helper, oid, n) {
            None => Ok(Value::Null),
            Some(n) => i32::try_from(n)
                .map(Value::Int)
                .map_err(|_| EvalError::TypeMismatch {
                    detail: "integer out of range".into(),
                }),
        },
    }
}

/// A number, or the untyped literal of one.
fn number(v: &Value<'_>) -> Option<i64> {
    match v {
        Value::Text(t) => t.trim().parse().ok(),
        v => oid_arg(Some(v)),
    }
}

/// Where the column numbered `attnum` stands among the index's, from 1.
fn index_position(index: i64, attnum: i64, ctx: &EvalContext<'_>) -> Value<'static> {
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
fn true_type(id: bool, att: &Value<'_>, typ: &Value<'_>) -> Option<Value<'static>> {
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
fn type_fact(helper: &str, typid: i64, typmod: i64) -> Option<i64> {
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
