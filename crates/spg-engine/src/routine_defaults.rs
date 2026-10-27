//! Routine argument defaults: kept as PostgreSQL prints them
//! (`pg_get_function_arguments`), and given to a call that leaves an
//! argument out.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, FunctionArg, FunctionArgMode, FunctionArgType};
use spg_storage::{FunctionDef, Value};

use crate::EngineError;

/// The defaults `args` declare, for the trailing input arguments. An input
/// argument without one after one with one is refused, as PostgreSQL 18.6
/// refuses it.
pub(crate) fn declared(args: &[FunctionArg]) -> Result<Vec<String>, EngineError> {
    let mut out = Vec::new();
    for a in args.iter().filter(|a| a.mode != FunctionArgMode::Out) {
        match &a.default {
            Some(d) => out.push(shown(d, &a.ty)),
            None if !out.is_empty() => {
                return Err(EngineError::Unsupported(String::from(
                    "input parameters after one with a default value must also have defaults",
                )));
            }
            None => {}
        }
    }
    Ok(out)
}

fn shown(e: &Expr, ty: &FunctionArgType) -> String {
    let written = match ty {
        FunctionArgType::Typed(t) => alloc::format!("{t}"),
        FunctionArgType::Raw(r) => r.clone(),
    };
    match crate::conversions::type_name_to_data_type(&written) {
        Some(t) => crate::default_text::deparse_default(e, t)
            .unwrap_or_else(|| alloc::format!("NULL::{}", crate::default_text::type_name(t))),
        None => alloc::format!("{e}"),
    }
}

/// The default of input argument `i` of `f`, as an expression to evaluate.
pub(crate) fn default_of(f: &FunctionDef, i: usize) -> Option<Expr> {
    let n =
        spg_storage::function_arg_types(&spg_storage::signature::input_args(&f.args_repr)).len();
    let first = n.checked_sub(f.arg_defaults.len())?;
    let text = f.arg_defaults.get(i.checked_sub(first)?)?;
    spg_sql::parser::parse_expression(text).ok()
}

/// Can `f` take a call with `given` arguments?
pub(crate) fn takes(f: &FunctionDef, given: usize) -> bool {
    let n =
        spg_storage::function_arg_types(&spg_storage::signature::input_args(&f.args_repr)).len();
    // a VARIADIC one takes its fixed arguments and at least one more
    if variadic(f) {
        return given >= n;
    }
    (n.saturating_sub(f.arg_defaults.len())..=n).contains(&given)
}

/// Whether `f`'s last input argument is VARIADIC.
pub(crate) fn variadic(f: &FunctionDef) -> bool {
    let inputs = spg_storage::signature::input_args(&f.args_repr);
    let last = inputs
        .trim_end_matches(')')
        .rsplit(',')
        .next()
        .unwrap_or("");
    let last = last.trim().trim_start_matches('(');
    last.split_whitespace()
        .next()
        .is_some_and(|w| w.eq_ignore_ascii_case("variadic"))
}

/// The arguments a call of the VARIADIC `f` passes: its trailing ones
/// gathered into the array its last parameter takes, or with `gathered`
/// that array as the call wrote it, as [`as_variadic`] types it.
pub(crate) fn gather_variadic(
    f: &FunctionDef,
    mut given: Vec<Value<'static>>,
    gathered: bool,
) -> Result<Vec<Value<'static>>, EngineError> {
    let n = spg_storage::function_arg_types(&spg_storage::signature::input_args(&f.args_repr));
    let rest = given.split_off(n.len().saturating_sub(1).min(given.len()));
    let arr = if gathered {
        rest.into_iter().next().unwrap_or(Value::Null)
    } else if last_type(f).eq_ignore_ascii_case("anycompatiblearray") {
        // numbers meet at the widest, as in `ARRAY[1, 2.5]`
        crate::eval::values::build_array_from_values(&rest)
    } else {
        // each value read as the element type, an untyped literal included
        let elem = crate::conversions::type_name_to_data_type(&last_type(f))
            .and_then(crate::describe::array_element_type);
        let rest = match elem {
            Some(e) => rest
                .into_iter()
                .map(|v| crate::conversions::coerce_value(v, e, "", 0))
                .collect::<Result<Vec<_>, _>>()?,
            None => rest,
        };
        crate::conversions::array_literal_widen(rest)
    };
    given.push(as_variadic(f, arr)?);
    Ok(given)
}

/// The type `f`'s last input argument declares.
fn last_type(f: &FunctionDef) -> String {
    let types = spg_storage::function_arg_types(&spg_storage::signature::input_args(&f.args_repr));
    types
        .last()
        .map_or_else(String::new, |t| String::from(t.trim()))
}

/// Whether the trailing `args` a call of the VARIADIC `f` gathers fit its
/// last parameter, as PostgreSQL chooses a function: each reaches the
/// declared element type without a written cast, `anyarray` takes values
/// of one type, `anycompatiblearray` values of one type or numbers only. A
/// NULL fits any, and so does a string, which may be an untyped literal.
pub(crate) fn variadic_fits(f: &FunctionDef, args: &[Value<'_>]) -> bool {
    use spg_storage::DataType as D;
    let fixed =
        spg_storage::function_arg_types(&spg_storage::signature::input_args(&f.args_repr)).len();
    let rest: Vec<D> = args
        .get(fixed.saturating_sub(1)..)
        .unwrap_or_default()
        .iter()
        .filter(|v| !matches!(v, Value::Text(_)))
        .filter_map(Value::data_type)
        .collect();
    // the implicit casts between numbers run one way along this order
    let rank = |t: &D| match t {
        D::SmallInt => Some(0),
        D::Int => Some(1),
        D::BigInt => Some(2),
        D::Numeric { .. } => Some(3),
        D::Real => Some(4),
        D::Float => Some(5),
        _ => None,
    };
    let one_type = rest.windows(2).all(|w| w[0] == w[1]);
    let last = last_type(f).to_ascii_lowercase();
    match last.as_str() {
        "anyarray" => one_type,
        "anycompatiblearray" => one_type || rest.iter().all(|t| rank(t).is_some()),
        name => match crate::conversions::type_name_to_data_type(name)
            .and_then(crate::describe::array_element_type)
        {
            Some(elem) => rest.iter().all(|t| {
                *t == elem || matches!((rank(t), rank(&elem)), (Some(a), Some(b)) if a <= b)
            }),
            None => true,
        },
    }
}

/// `arr` as the array type `f`'s VARIADIC parameter declares; a
/// polymorphic `anyarray` leaves it as it is.
fn as_variadic(f: &FunctionDef, arr: Value<'static>) -> Result<Value<'static>, EngineError> {
    let types = spg_storage::function_arg_types(&spg_storage::signature::input_args(&f.args_repr));
    match types
        .last()
        .and_then(|t| crate::conversions::type_name_to_data_type(t))
    {
        Some(t) => crate::conversions::coerce_value(arr, t, "", 0),
        None => Ok(arr),
    }
}

/// `f`'s argument list as `pg_get_function_arguments` prints it: each
/// input argument that has a default followed by `DEFAULT <expr>`.
pub(crate) fn listed_with_defaults(f: &FunctionDef, list: &str) -> String {
    let parts: Vec<&str> = list.split(", ").filter(|p| !p.is_empty()).collect();
    let inputs: Vec<usize> = (0..parts.len())
        .filter(|i| !parts[*i].starts_with("OUT "))
        .collect();
    let first = inputs.len().saturating_sub(f.arg_defaults.len());
    let shown: Vec<String> = parts
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let nth = inputs.iter().position(|j| *j == i);
            match nth.and_then(|n| f.arg_defaults.get(n.checked_sub(first)?)) {
                Some(d) => alloc::format!("{p} DEFAULT {d}"),
                None => String::from(*p),
            }
        })
        .collect();
    shown.join(", ")
}

/// A call's arguments in declared order: `name => value` goes to the slot
/// of the parameter it names, in whichever routine of that name declares
/// it, and a slot left empty takes its default.
pub(crate) fn in_declared_order(routines: &[FunctionDef], args: &[Expr]) -> Vec<Expr> {
    if !args.iter().any(|a| matches!(a, Expr::NamedArg { .. })) {
        return args.to_vec();
    }
    let named = |f: &FunctionDef| {
        spg_storage::function_arg_names(&spg_storage::signature::input_args(&f.args_repr))
    };
    let Some((f, params)) = routines.iter().map(|f| (f, named(f))).find(|(_, ps)| {
        args.iter().all(|a| match a {
            Expr::NamedArg { name, .. } => ps.iter().any(|p| p.eq_ignore_ascii_case(name)),
            _ => true,
        })
    }) else {
        return args.to_vec();
    };
    let mut slots: Vec<Option<Expr>> = alloc::vec![None; params.len()];
    for (i, a) in args.iter().enumerate() {
        let (slot, e) = match a {
            Expr::NamedArg { name, expr } => (
                params.iter().position(|p| p.eq_ignore_ascii_case(name)),
                (**expr).clone(),
            ),
            other => (Some(i), other.clone()),
        };
        match slot.and_then(|s| slots.get_mut(s)) {
            Some(cell @ None) => *cell = Some(e),
            _ => return args.to_vec(),
        }
    }
    // an argument left out takes its default
    let filled = slots.into_iter().enumerate();
    filled
        .filter_map(|(i, s)| s.or_else(|| default_of(f, i)))
        .collect()
}
