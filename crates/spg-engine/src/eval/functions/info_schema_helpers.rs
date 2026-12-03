//! The helper functions `information_schema` keeps for its own views
//! (`_pg_char_max_length`, `_pg_expandarray`, …), which answer only a call
//! that reaches that schema; a bare one the search path takes there is
//! bound to its qualified name before it runs. Matches PG18 behavior.

mod facts;

use super::*;
use facts::{index_position, true_type, type_fact};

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

/// The helper the call `name(args)` reaches: through its schema, or bare
/// where the search path lists that and no user function the path also
/// finds fits the arguments better. `cols` types the columns they read.
pub(crate) fn reached<'n>(
    cat: Option<&spg_storage::Catalog>,
    name: &'n str,
    args: &[Expr],
    cols: &[ColumnSchema],
) -> Option<&'n str> {
    use crate::default_text::user_resolve::Reached;
    if let Some(helper) = qualified(name) {
        return Some(helper);
    }
    let cat = cat.filter(|c| is_helper(name) && c.schema_on_path("information_schema"))?;
    let users = rivals(cat, name);
    let first = users.is_empty()
        || match crate::default_text::user_call_args::reach(cat, name, args, cols) {
            Some((_, reached)) => matches!(reached, Ok(Reached::Helper)),
            // an argument whose type is not told: the path decides
            None => {
                let path = cat.effective_search_path();
                let at = |schema: &str| path.iter().position(|s| s == schema);
                let helper = at("information_schema");
                users.iter().all(|f| helper < at(f.schema()))
            }
        };
    first.then_some(name)
}

/// The user functions a bare call of a helper's name may also mean. One in
/// `public` is keyed as one in `information_schema` would be, and is on the
/// path only where `public` is.
pub(crate) fn rivals<'c>(
    cat: &'c spg_storage::Catalog,
    name: &str,
) -> Vec<&'c spg_storage::FunctionDef> {
    let path = cat.effective_search_path();
    let mut found = cat.functions_on_path(name);
    found.retain(|f| path.iter().any(|s| s == f.schema()));
    found
}

/// The type oids of the parameters of the helper `name`, if it is one.
pub(crate) fn param_oids(name: &str) -> Option<Vec<u32>> {
    let (_, params) = HELPERS.iter().find(|(h, _)| *h == name)?;
    let oid = |p: &Param| match p {
        Oid => 26,
        Int4 => 23,
        Int2 => 21,
        AnyArray => 2277,
        RowOf("pg_attribute") => 75,
        RowOf(_) => 71,
    };
    Some(params.iter().map(oid).collect())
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
    /// The number an untyped literal gives it; a row's is not read.
    fn read(self, text: &str) -> Result<Option<i64>, EvalError> {
        let ty = match self {
            Oid => DataType::Oid,
            Int4 => DataType::Int,
            Int2 => DataType::SmallInt,
            RowOf(_) if !text.trim_start().starts_with('(') => {
                return Err(EvalError::Raised {
                    sqlstate: "22P02".into(),
                    message: format!(
                        "malformed record literal: \"{text}\"\nDETAIL:  Missing left parenthesis."
                    ),
                });
            }
            AnyArray | RowOf(_) => return Ok(None),
        };
        let read = crate::coerce_value(Value::text(text), ty, "", 0);
        let read = read.map_err(crate::plpgsql::errors::engine_to_eval)?;
        Ok(oid_arg(Some(&read)))
    }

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

/// The refusal of `helper`, called as `written` with `args` of `types`, when it takes no such
/// ones, an untyped literal among them read as its parameter's type.
pub(crate) fn refused(
    helper: &str,
    written: &str,
    args: &[Expr],
    types: &[String],
) -> Option<EvalError> {
    let (_, params) = HELPERS.iter().find(|(h, _)| *h == helper)?;
    if params.len() != types.len() || !params.iter().zip(types).all(|(p, t)| p.takes(t)) {
        return Some(no_such(written, &types.join(", ")));
    }
    params.iter().zip(types).zip(args).find_map(|((p, t), a)| {
        if matches!(p, AnyArray) && t == "unknown" {
            return Some(EvalError::Raised {
                sqlstate: "42804".into(),
                message: "could not determine polymorphic type because input has type unknown"
                    .into(),
            });
        }
        match a {
            Expr::Literal(spg_sql::ast::Literal::String(s)) => p.read(s).err(),
            _ => None,
        }
    })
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
    let params = HELPERS.iter().find(|(h, _)| *h == helper);
    let number = |at: usize, v: &Value<'_>| match (v, params) {
        (Value::Text(t), Some((_, ps))) => ps[at].read(t),
        (v, _) => Ok(oid_arg(Some(v))),
    };
    let (Some(oid), Some(n)) = (number(0, first)?, number(1, second)?) else {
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
