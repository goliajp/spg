//! An untyped literal passed to one of hstore's functions where it takes an
//! hstore is read as one, as PostgreSQL resolves `akeys('a=>1')`; a value
//! typed text there names no function.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, Expr, Literal};

/// The argument of `name` that takes an hstore.
fn hstore_position(name: &str) -> Option<usize> {
    match name {
        "akeys"
        | "avals"
        | "skeys"
        | "svals"
        | "each"
        | "hstore_to_array"
        | "hstore_to_matrix"
        | "hstore_to_json"
        | "hstore_to_jsonb"
        | "hstore_to_json_loose"
        | "hstore_to_jsonb_loose"
        | "exist"
        | "isexists"
        | "defined"
        | "isdefined"
        | "delete"
        | "slice" => Some(0),
        "populate_record" => Some(1),
        _ => None,
    }
}

/// `args` with the untyped literal in `name`'s hstore position cast to
/// hstore, once `cat` has the extension; `None` when there is none.
pub(crate) fn typed_args(
    name: &str,
    args: &[Expr],
    cat: Option<&spg_storage::Catalog>,
) -> Option<Vec<Expr>> {
    let at = hstore_position(&name.to_ascii_lowercase())?;
    let installed = |c: &spg_storage::Catalog| c.extensions().contains_key("hstore");
    if !cat.is_some_and(installed) {
        return None;
    }
    let Some(Expr::Literal(Literal::String(_))) = args.get(at) else {
        return None;
    };
    let mut typed = args.to_vec();
    typed[at] = Expr::Cast {
        expr: Box::new(typed[at].clone()),
        target: CastTarget::Named(String::from("hstore")),
    };
    Some(typed)
}
