//! `'f(a, b)'::regprocedure`: a function named by its signature.

use alloc::string::String;
use alloc::vec::Vec;

use super::{RegScope, fail, ident, type_name, type_oid, unqualified, with_args};
use crate::eval::EvalError;
use spg_storage::Value;

/// A function by signature: a user one on the search path, else a built-in.
pub(super) fn procedure_oid(scope: RegScope, t: &str) -> Result<i64, EvalError> {
    let (name, args) = with_args(t)?;
    let missing = || fail(alloc::format!("function \"{t}\" does not exist"));
    // a type made here is found on the search path
    let user_type = |a: &str| {
        let (key, array) = crate::user_type_arrays::resolve_type_name(scope.cat?, a.trim())?;
        Some(crate::user_type_arrays::type_identity(scope.cat?, &key, array)?.0)
    };
    let mut want: Vec<i64> = Vec::with_capacity(args.len());
    for a in &args {
        let extension = || crate::system_catalog::extension_procs::oid_by_name(scope.cat?, a);
        let oid = type_oid(a).or_else(|| user_type(a)).or_else(extension);
        want.push(oid.ok_or_else(|| fail(alloc::format!("type \"{a}\" does not exist")))?);
    }
    if let Some(cat) = scope.cat {
        let canonical: Vec<String> = want.iter().map(|o| type_name(*o)).collect();
        let sig = canonical.join(",");
        let written = crate::eval::relation_name::written_key(name)?;
        let declared = |f: &&spg_storage::FunctionDef| {
            let oids = crate::system_catalog::declared_arg_oids(cat, &f.args_repr);
            oids.len() == want.len() && oids.iter().zip(&want).all(|(d, w)| i64::from(*d) == *w)
        };
        let named =
            |f: &&spg_storage::FunctionDef| f.bare_name() == spg_sql::namespace::bare_of(&written);
        if let Some(f) = cat
            .functions_on_path(&written)
            .into_iter()
            .filter(named)
            .find(declared)
        {
            let key = spg_storage::function_signature_key(&f.name, &f.args_repr);
            return Ok(crate::system_catalog::function_oid_of_key(cat, &key));
        }
        if let Some(Value::RegProc(oid, _)) =
            crate::system_catalog::aggregate_regproc(cat, &written, Some(&sig))
        {
            return Ok(oid);
        }
    }
    let bare = ident(unqualified(name));
    if let Some(oid) = scope
        .cat
        .and_then(|c| crate::system_catalog::extension_procs::by_signature(c, &bare, &want))
    {
        return Ok(oid);
    }
    let takes =
        |a: &[u32]| a.len() == want.len() && a.iter().zip(&want).all(|(x, y)| i64::from(*x) == *y);
    crate::system_catalog::builtin_routines()
        .find(|(_, n, _, types)| *n == bare && takes(types))
        .map(|(oid, ..)| oid)
        .ok_or_else(missing)
}
