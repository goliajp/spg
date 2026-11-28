//! A call of an aggregate `CREATE AGGREGATE` made, resolved by its
//! arguments' types as PostgreSQL 18.6 resolves it: among a name's
//! overloads, the one whose argument types are the call's; against a
//! built-in of the same name, the user's when no built-in takes those
//! types or its schema comes before an explicit pg_catalog on the search
//! path.

use alloc::vec::Vec;

use spg_sql::ast::Expr;
use spg_storage::{Catalog, ColumnSchema, DataType};

use super::{AggKind, AggSpec};

/// The user aggregate `name(args)` calls: one of the call's argument
/// types, where no built-in takes them (`builtin`: the name is a built-in
/// one) or its schema comes before pg_catalog (`ahead`).
pub(crate) fn pick<'c>(
    cat: &'c Catalog,
    name: &str,
    args: &[Expr],
    cols: &[ColumnSchema],
    builtin: bool,
    ahead: &[alloc::string::String],
) -> Option<&'c spg_storage::AggregateDef> {
    let types: Vec<DataType> = (args.iter())
        .map(|a| crate::describe::describe_expr_type(a, cols))
        .collect::<Option<_>>()?;
    let fits = |a: &&spg_storage::AggregateDef| {
        let theirs = spg_storage::signature::identity_types(&a.args_repr);
        theirs.len() == types.len()
            && (theirs.iter().zip(&types))
                .all(|(t, d)| crate::conversions::type_name_to_data_type(t) == Some(*d))
    };
    let mine = cat.aggregates_on_path(name).into_iter().find(fits)?;
    let schema = spg_sql::namespace::schema_of(&mine.name);
    let oids: Vec<u32> = (types.iter())
        .map(|t| u32::try_from(crate::system_catalog::pg_type_oid(*t)).unwrap_or(0))
        .collect();
    let taken = builtin && crate::system_catalog::builtin_aggregate_takes(name, &oids);
    (!taken || ahead.iter().any(|s| s.eq_ignore_ascii_case(schema))).then_some(mine)
}

/// Point each of `specs` a user aggregate of those argument types takes
/// at it.
pub(super) fn claim(
    specs: &mut [AggSpec],
    cols: &[ColumnSchema],
    cat: Option<&Catalog>,
    search_path: Option<&str>,
) -> Result<(), crate::eval::EvalError> {
    let Some(cat) = cat else {
        return Ok(());
    };
    let ahead = crate::eval::functions::user_first::ahead_of_catalog(search_path);
    for spec in specs.iter_mut() {
        if spec.kind == AggKind::CountStar {
            continue;
        }
        let args: Vec<Expr> = match spec.kind {
            AggKind::User => spec.user_args.clone(),
            _ => spec.arg.iter().chain(spec.arg2.iter()).cloned().collect(),
        };
        let Some(mine) = pick(
            cat,
            &spec.name,
            &args,
            cols,
            spec.kind != AggKind::User,
            &ahead,
        ) else {
            continue;
        };
        spec.kind = AggKind::User;
        spec.user_args = args;
        spec.user = Some(super::user::of(cat, mine)?);
    }
    Ok(())
}
