//! An `EXCLUDE` constraint as a table stores it.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ColumnSchema, DataType, ExclusionConstraint};

use crate::EngineError;

const ORDERED: &[&str] = &["=", "<>", "<", "<=", ">", ">="];
const RANGE: &[&str] = &[
    "=", "<>", "<", "<=", ">", ">=", "&&", "@>", "<@", "&<", "&>", "<<", ">>", "-|-",
];
const BOX: &[&str] = &[
    "=", "<", "<=", ">", ">=", "&&", "~=", "@>", "<@", "<<", ">>", "&<", "&>",
];
const CIRCLE: &[&str] = &[
    "=", "<>", "<", "<=", ">", ">=", "&&", "~=", "@>", "<@", "<<", ">>", "&<", "&>",
];
const POINT: &[&str] = &["~=", "<<", ">>"];
const INET: &[&str] = &[
    "=", "<>", "<", "<=", ">", ">=", "&&", "<<", ">>", "<<=", ">>=",
];
const SPATIAL: &[&str] = &["&&", "~=", "@>", "<@", "<<", ">>", "&<", "&>"];
const RANGE_GIST: &[&str] = &["&&", "=", "-|-", "@>", "<@", "&<", "&>", "<<", ">>"];

/// The operators PostgreSQL 18.6 has between two values of type `ty`, and
/// how its messages name that type in an operator's signature; `None` for
/// a type SPG does not check.
fn operators_of(ty: DataType) -> Option<(String, &'static [&'static str])> {
    use DataType as D;
    let own = || crate::conversions::pg_type_name_for_error(ty);
    Some(match ty {
        D::SmallInt | D::Int | D::BigInt | D::Text | D::Varchar(_) | D::Numeric { .. } => {
            (own(), ORDERED)
        }
        D::Float | D::Real | D::Bool => (own(), ORDERED),
        D::Range(_) => (String::from("anyrange"), RANGE),
        D::Multirange(_) => (String::from("anymultirange"), RANGE),
        D::PgBox => (own(), BOX),
        D::Circle => (own(), CIRCLE),
        D::Point => (own(), POINT),
        D::Inet | D::Cidr => (String::from("inet"), INET),
        _ => return None,
    })
}

/// The family of `ty`'s default operator class for access method `method`
/// and the operators in it; `None` when there is no such class.
fn family_of(
    ty: DataType,
    method: &str,
    btree_gist: bool,
) -> Option<(&'static str, &'static [&'static str])> {
    use DataType as D;
    let equality = matches!(method, "btree" | "hash");
    let ordinary = matches!(
        ty,
        D::SmallInt | D::Int | D::BigInt | D::Text | D::Varchar(_) | D::Numeric { .. }
    ) || matches!(ty, D::Float | D::Real | D::Bool | D::Inet | D::Cidr);
    match ty {
        // btree_gist's classes take an ordinary type's `=` and `<>`
        _ if ordinary && method == "gist" && btree_gist => Some(("btree_gist", &["=", "<>"])),
        D::SmallInt | D::Int | D::BigInt if equality => Some(("integer_ops", &["="])),
        D::Text | D::Varchar(_) if equality => Some(("text_ops", &["="])),
        D::Numeric { .. } if equality => Some(("numeric_ops", &["="])),
        D::Float | D::Real if equality => Some(("float_ops", &["="])),
        D::Bool if equality => Some(("bool_ops", &["="])),
        D::Inet | D::Cidr if equality => Some(("network_ops", &["="])),
        D::Range(_) if equality => Some(("range_ops", &["="])),
        D::Range(_) if matches!(method, "gist" | "spgist") => Some(("range_ops", RANGE_GIST)),
        D::Multirange(_) if equality => Some(("multirange_ops", &["="])),
        D::Multirange(_) if method == "gist" => Some(("multirange_ops", RANGE_GIST)),
        D::PgBox if method == "gist" => Some(("box_ops", SPATIAL)),
        D::Circle if method == "gist" => Some(("circle_ops", SPATIAL)),
        D::Point if method == "gist" => Some(("point_ops", POINT)),
        _ => None,
    }
}

fn raised(sqlstate: &'static str, message: String) -> EngineError {
    EngineError::Raised {
        sqlstate: sqlstate.into(),
        message,
    }
}

/// PostgreSQL's refusals of an exclusion constraint, in its order: an
/// access method without them, a type without a default operator class for
/// it, an operator the type does not have, one that is not commutative, one
/// outside the operator class's family.
fn check(
    (method, btree_gist): (&str, bool),
    columns: &[ColumnSchema],
    elements: &[(usize, String)],
) -> Result<(), EngineError> {
    if matches!(method, "gin" | "brin") {
        return Err(raised(
            "0A000",
            alloc::format!("access method \"{method}\" does not support exclusion constraints"),
        ));
    }
    for (pos, op) in elements {
        let ty = columns[*pos].ty;
        let Some((shown, operators)) = operators_of(ty) else {
            continue;
        };
        let Some((family, members)) = family_of(ty, method, btree_gist) else {
            return Err(raised(
                "42704",
                alloc::format!(
                    "data type {} has no default operator class for access method \"{method}\"\n\
                     HINT:  You must specify an operator class for the index or define a default \
                     operator class for the data type.",
                    crate::conversions::pg_type_name_for_error(ty)
                ),
            ));
        };
        let name = crate::conversions::pg_type_name_for_error(ty);
        if !operators.contains(&op.as_str()) {
            return Err(raised(
                "42883",
                alloc::format!(
                    "operator does not exist: {name} {op} {name}\nHINT:  No operator matches the \
                     given name and argument types. You might need to add explicit type casts."
                ),
            ));
        }
        if !matches!(op.as_str(), "=" | "<>" | "&&" | "-|-" | "~=") {
            return Err(raised(
                "42809",
                alloc::format!(
                    "operator {op}({shown},{shown}) is not commutative\nDETAIL:  Only commutative \
                     operators can be used in exclusion constraints."
                ),
            ));
        }
        if !members.contains(&op.as_str()) {
            return Err(raised(
                "42809",
                alloc::format!(
                    "operator {op}({shown},{shown}) is not a member of operator family \"{family}\"\n\
                     DETAIL:  The exclusion operator must be related to the index operator class \
                     for the constraint."
                ),
            ));
        }
    }
    Ok(())
}

/// The constraint `name`/`method`/`elements` over `columns` of the table
/// stored at `table_key`; unnamed, it is `<table>_<columns…>_excl`.
pub(crate) fn stored(
    (name, method, elements): (Option<&String>, Option<&String>, &[(String, String)]),
    (deferrable, initially_deferred, btree_gist): (bool, bool, bool),
    columns: &[ColumnSchema],
    table_key: &str,
) -> Result<ExclusionConstraint, EngineError> {
    let elements = (elements.iter())
        .map(
            |(col, op)| match columns.iter().position(|c| c.name == *col) {
                Some(pos) => Ok((pos, op.clone())),
                None => Err(EngineError::Unsupported(alloc::format!(
                    "column \"{col}\" named in key does not exist"
                ))),
            },
        )
        .collect::<Result<Vec<_>, _>>()?;
    check(
        (method.map_or("btree", String::as_str), btree_gist),
        columns,
        &elements,
    )?;
    let name = name.cloned().unwrap_or_else(|| {
        let mut joined = String::from(spg_storage::shown_relname(table_key));
        for (pos, _) in &elements {
            joined.push('_');
            joined.push_str(&columns[*pos].name);
        }
        joined + "_excl"
    });
    Ok(ExclusionConstraint {
        name,
        method: method.cloned(),
        elements,
        deferrable,
        initially_deferred,
    })
}

impl crate::Engine {
    /// Whether this database has `CREATE EXTENSION btree_gist`.
    pub(super) fn has_btree_gist(&self) -> bool {
        self.active_catalog()
            .extensions()
            .contains_key("btree_gist")
    }
}
