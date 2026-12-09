//! Aggregates `CREATE AGGREGATE` made: which names are theirs, what a call resolves to, and a
//! group's inputs (kept per row) folded through the transition and final functions when the group
//! is finished, where the catalog and engine a user function needs are, and ORDER BY and DISTINCT
//! inside the call are settled.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use spg_sql::ast::Expr;
use spg_storage::{AggregateDef, Catalog, DataType, FunctionDef, Row, Value};

use super::{AggSpec, AggState};
use crate::eval::{EvalContext, EvalError};

#[cfg(feature = "std")]
extern crate std;

/// A user aggregate a call resolved to.
#[derive(Debug)]
pub(crate) struct UserAgg {
    pub(crate) def: AggregateDef,
    sfunc: FunctionDef,
    finalfunc: Option<FunctionDef>,
    nargs: usize,
}

impl UserAgg {
    /// The type the aggregate returns.
    pub(super) fn result_type(&self) -> DataType {
        let name = self
            .finalfunc
            .as_ref()
            .map_or(&self.def.stype, |f| &f.returns);
        crate::conversions::type_name_to_data_type(name).unwrap_or(DataType::Text)
    }
}

fn missing(detail: String) -> EvalError {
    EvalError::TypeMismatch { detail }
}

#[cfg(feature = "std")]
std::thread_local! {
    static NAMES: core::cell::RefCell<Vec<String>> = const { core::cell::RefCell::new(Vec::new()) };
}

/// The names this thread's statement can call a user aggregate by: each
/// one's key and written name (`public.ag`), and the bare names the path reaches.
#[cfg(feature = "std")]
pub(crate) fn install(cat: &Catalog) {
    let mut names: Vec<String> = Vec::new();
    for a in cat.aggregates() {
        names.extend([a.name.clone(), spg_sql::namespace::written_key(&a.name)]);
        let bare = spg_sql::namespace::bare_of(&a.name);
        if !cat.aggregates_on_path(bare).is_empty() {
            names.push(String::from(bare));
        }
    }
    names.sort();
    names.dedup();
    NAMES.with(|n| *n.borrow_mut() = names);
}

#[cfg(not(feature = "std"))]
pub(crate) fn install(_cat: &Catalog) {}

/// Whether `name` (as a call writes it, folded) names a user aggregate
/// this statement can reach.
pub(crate) fn is_user_aggregate(name: &str) -> bool {
    #[cfg(feature = "std")]
    {
        NAMES.with(|n| n.borrow().iter().any(|k| k == name))
    }
    #[cfg(not(feature = "std"))]
    {
        let _ = name;
        false
    }
}

/// The aggregate a call `name(…)` with `nargs` arguments means.
pub(crate) fn resolve(cat: &Catalog, name: &str, nargs: usize) -> Result<Arc<UserAgg>, EvalError> {
    let shown = spg_sql::namespace::display_key(name);
    let count = |a: &&AggregateDef| spg_storage::signature::identity_types(&a.args_repr).len();
    let found = cat
        .aggregates_on_path(name)
        .into_iter()
        .find(|a| count(a) == nargs);
    let gone = alloc::format!("function {shown} with {nargs} arguments does not exist");
    of(cat, found.ok_or_else(|| missing(gone))?)
}

/// Aggregate `def` with its transition and final functions.
pub(crate) fn of(cat: &Catalog, def: &AggregateDef) -> Result<Arc<UserAgg>, EvalError> {
    let function = |key: &str| {
        support(cat, key).ok_or_else(|| missing(alloc::format!("function {key} does not exist")))
    };
    Ok(Arc::new(UserAgg {
        sfunc: function(&def.sfunc)?,
        finalfunc: def.finalfunc.as_deref().map(function).transpose()?,
        nargs: spg_storage::signature::identity_types(&def.args_repr).len(),
        def: def.clone(),
    }))
}

type EvalFn<'a> =
    dyn Fn(&Expr, &Row<'static>, &EvalContext<'_>) -> Result<Value<'static>, EvalError> + 'a;

/// Keep one row's inputs for `spec`: its arguments and ORDER BY keys.
pub(super) fn feed(
    spec: &AggSpec,
    st: &mut AggState,
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
    eval: &EvalFn<'_>,
) -> Result<(), EvalError> {
    let args = spec
        .user_args
        .iter()
        .map(|e| eval(e, row, ctx))
        .collect::<Result<Vec<_>, _>>()?;
    for o in &spec.order_by {
        st.item_keys.push(eval(&o.expr, row, ctx)?);
    }
    st.user_rows.push(args);
    Ok(())
}

/// The value of `spec` over the inputs `st` kept.
pub(super) fn finish(
    agg: &UserAgg,
    spec: &AggSpec,
    st: &AggState,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    let width = spec.order_by.len();
    let mut order: Vec<usize> = (0..st.user_rows.len()).collect();
    if width > 0 {
        let keys = |i: usize| &st.item_keys[i * width..(i + 1) * width];
        order.sort_by(|&a, &b| {
            super::cmp_order_keys(
                &spec.order_by,
                &spec.order_enum_labels,
                &spec.order_collations,
                keys(a),
                keys(b),
                ctx.mysql_dialect,
            )
        });
    } else if spec.distinct {
        order.sort_by(|&a, &b| cmp_rows(&st.user_rows[a], &st.user_rows[b]));
    }
    if spec.distinct {
        let mut kept: Vec<usize> = Vec::with_capacity(order.len());
        for i in order {
            let row = &st.user_rows[i];
            if !kept
                .iter()
                .any(|&k| cmp_rows(&st.user_rows[k], row).is_eq())
            {
                kept.push(i);
            }
        }
        order = kept;
    }
    fold(
        agg,
        order.into_iter().map(|i| st.user_rows[i].as_slice()),
        ctx,
    )
}

fn cmp_rows(a: &[Value<'static>], b: &[Value<'static>]) -> core::cmp::Ordering {
    a.iter()
        .zip(b)
        .map(|(x, y)| crate::orderby::value_cmp(x, y))
        .find(|o| o.is_ne())
        .unwrap_or(core::cmp::Ordering::Equal)
}

/// Fold `rows` through the transition function, then the final one. A
/// strict one skips a row with a NULL, and with no initial state takes the
/// first row's value as the state; a non-strict one sees every row.
pub(crate) fn fold<'r>(
    agg: &UserAgg,
    rows: impl Iterator<Item = &'r [Value<'static>]>,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    let mut state = match &agg.def.initcond {
        Some(text) => crate::eval::cast::cast_value(
            Value::text(text.clone()),
            spg_sql::ast::CastTarget::Named(agg.def.stype.clone()),
        )?,
        None => Value::Null,
    };
    let mut unset = agg.def.initcond.is_none();
    for args in rows {
        if agg.sfunc.strict {
            if args.iter().any(|v| matches!(v, Value::Null)) {
                continue;
            }
            if unset {
                state = args.first().cloned().unwrap_or(Value::Null);
                unset = false;
                continue;
            }
        }
        let mut call = Vec::with_capacity(args.len() + 1);
        call.push(state);
        call.extend(args.iter().cloned());
        state = crate::eval::functions::call_user_function(&agg.sfunc, &call, ctx)?;
    }
    let Some(finalfunc) = &agg.finalfunc else {
        return Ok(state);
    };
    let mut call = alloc::vec![state];
    if agg.def.finalfunc_extra {
        call.resize(agg.nargs + 1, Value::Null);
    }
    crate::eval::functions::call_user_function(finalfunc, &call, ctx)
}

/// The function an aggregate files under `key`: a user function, or the
/// stand-in for a built-in one (`pg_catalog.name(types)`).
pub(crate) fn support(cat: &Catalog, key: &str) -> Option<FunctionDef> {
    if let Some(f) = cat.functions().get(key) {
        return Some(f.clone());
    }
    let (name, args) = key.strip_suffix(')')?.split_once('(')?;
    let (schema, bare) = name.split_once(spg_sql::namespace::SEP)?;
    let types: Vec<&str> = args.split(',').filter(|t| !t.is_empty()).collect();
    (schema == "pg_catalog").then(|| builtin_support(bare, &types))?
}

/// [`builtin_support`] for a name `CREATE AGGREGATE` wrote, maybe in `pg_catalog`.
pub(crate) fn written_builtin_support(name: &str, types: &[String]) -> Option<FunctionDef> {
    let types: Vec<&str> = types.iter().map(String::as_str).collect();
    match name.rsplit_once([spg_sql::namespace::SEP, '.']) {
        Some((schema, bare)) if schema.ends_with("pg_catalog") => builtin_support(bare, &types),
        Some(_) => None,
        None => builtin_support(name, &types),
    }
}

/// The stand-in for built-in `bare(types)` that SPG performs: an operator's
/// function or a listed one, polymorphic in the first argument's shape.
pub(crate) fn builtin_support(bare: &str, types: &[&str]) -> Option<FunctionDef> {
    // `any`, `anyelement`, `anycompatible`; `anyarray`, `anycompatiblearray`
    let element = |oid: i64| matches!(oid, 2276 | 2283 | 5077);
    let array = |oid: i64| matches!(oid, 2277 | 5078);
    let accepts = |declared: i64, actual: &str| {
        (array(declared) && actual.ends_with("[]"))
            || element(declared)
            || crate::system_catalog::agg_support_procs::written_type_oid(actual) == Some(declared)
    };
    let result = |oid: i64| {
        let shaped = |t: &&&str| t.ends_with("[]") == array(oid);
        if array(oid) || element(oid) {
            types.iter().find(shaped).map(|t| String::from(*t))
        } else {
            crate::system_catalog::agg_support_procs::type_name(oid)
        }
    };
    // a listed function says whether it is strict; an operator's is
    let operator = || {
        crate::system_catalog::operator_functions(bare)
            .find(|(_, l, r, _)| matches!(types, [a, b] if accepts(*l, a) && accepts(*r, b)))
            .map(|(_, _, _, res)| (res, true))
    };
    let listed = || {
        let callable = crate::eval::arity::KNOWN_FUNCTION_NAMES
            .binary_search(&bare)
            .is_ok();
        crate::system_catalog::PG_PROC_FUNCS
            .iter()
            .chain(crate::system_catalog::agg_support_procs::FUNCS)
            .filter(|(_, n, kind, ..)| callable && *n == bare && *kind == "f")
            .find(|(oid, ..)| {
                crate::system_catalog::proc_argtypes::proc_argtypes(*oid).is_some_and(|d| {
                    d.len() == types.len()
                        && d.iter().zip(types).all(|(d, t)| accepts(i64::from(*d), t))
                })
            })
            .map(|(oid, _, _, _, ret)| {
                (
                    *ret,
                    crate::system_catalog::proc_strict::builtin_is_strict(*oid),
                )
            })
    };
    let (returns, strict) = listed().or_else(operator)?;
    Some(FunctionDef {
        name: alloc::format!("pg_catalog{}{bare}", spg_sql::namespace::SEP),
        args_repr: alloc::format!("({})", types.join(", ")),
        returns: result(returns)?,
        language: String::from("internal"),
        body: String::new(),
        owner: None,
        acl: None,
        volatility: spg_storage::FN_IMMUTABLE,
        strict,
        security_definer: false,
        leakproof: false,
        parallel: spg_storage::FN_PARALLEL_SAFE,
        cost: None,
        rows: None,
        arg_defaults: alloc::vec::Vec::new(),
        config: alloc::vec::Vec::new(),
        older_release: false,
        body_form: None,
    })
}
