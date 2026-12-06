//! The branches of a set operation give each column one type, which an
//! untyped string in it is read as, before any row is.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, Expr, Literal, SelectItem, SelectStatement, UnionKind};
use spg_storage::{Catalog, ColumnSchema, DataType, Value};

use super::{Refused, plain};
use crate::EngineError;

/// What a branch gives one column.
pub(super) enum Output {
    Typed(DataType),
    Enum(String),
    Text(String),
    Null,
    Uncertain,
}

/// The outputs of `s`, none where it lists a `*`.
pub(super) fn outputs(
    s: &SelectStatement,
    cols: Option<&[ColumnSchema]>,
    cat: &Catalog,
) -> Vec<Output> {
    let output = |i: &SelectItem| match i {
        SelectItem::Expr { expr, .. } => Some(one(expr, cols, cat)),
        _ => None,
    };
    let listed: Option<Vec<Output>> = s.items.iter().map(output).collect();
    listed.unwrap_or_default()
}

fn one(e: &Expr, cols: Option<&[ColumnSchema]>, cat: &Catalog) -> Output {
    let Some(cols) = cols else {
        return Output::Uncertain;
    };
    let projected = crate::column_type::projected_user_type(Some(cat), e, cols);
    if let Some(key) = projected.enum_type
        && projected
            .stored_as
            .is_none_or(|ty| crate::describe::array_element_type(ty).is_none())
    {
        return Output::Enum(key);
    }
    match e {
        Expr::Literal(Literal::String(text)) => Output::Text(text.clone()),
        Expr::Literal(Literal::Null) => Output::Null,
        // a reg type's value is an oid that describes as text
        Expr::Cast {
            target: CastTarget::Named(_) | CastTarget::RegType | CastTarget::RegClass,
            ..
        } => Output::Uncertain,
        e if plain(e) && !crate::operand_types::made_here(e, cols) => {
            crate::describe::describe_expr_in(e, cols, Some(cat))
                .map_or(Output::Uncertain, |shape| Output::Typed(shape.ty))
        }
        _ => Output::Uncertain,
    }
}

pub(super) fn check(head: &[Output], peers: &[(UnionKind, Vec<Output>)], cat: &Catalog) -> Refused {
    if peers.iter().any(|(_, p)| p.len() != head.len()) {
        return Ok(());
    }
    for (i, first) in head.iter().enumerate() {
        let rest = peers.iter().map(|(k, p)| (*k, &p[i]));
        column(core::iter::once((UnionKind::All, first)).chain(rest), cat)?;
    }
    Ok(())
}

fn column<'a>(
    branches: impl Iterator<Item = (UnionKind, &'a Output)> + Clone,
    cat: &Catalog,
) -> Refused {
    if let Some(key) = branches.clone().find_map(|(_, output)| match output {
        Output::Enum(key) => Some(key),
        _ => None,
    }) {
        let Some(def) = cat.enum_types().get(key) else {
            return Ok(());
        };
        let name = crate::user_casts::shown(cat, key);
        for (_, output) in branches {
            match output {
                Output::Text(text) => {
                    let value = Value::Text(alloc::borrow::Cow::Borrowed(text));
                    crate::eval::apply_enum_cast(value, def, &name)?;
                }
                Output::Enum(other) if other == key => {}
                Output::Null => {}
                _ => return Ok(()),
            }
        }
        return Ok(());
    }
    let mut agreed: Option<DataType> = None;
    let mut texts = Vec::new();
    for (kind, o) in branches {
        match (o, agreed) {
            (Output::Uncertain | Output::Enum(_), _) => return Ok(()),
            (Output::Null, _) => {}
            (Output::Text(text), _) => texts.push(text),
            (Output::Typed(t), None) => agreed = Some(*t),
            (Output::Typed(t), Some(a)) if crate::conversions::types_unify(a, *t) => {
                agreed = crate::describe::sibling_type::resolved(&[a, *t]);
            }
            // as the statement's own branches are paired, when it runs
            (Output::Typed(t), Some(a)) => {
                let construct = crate::select::set_op_name(kind);
                let common = crate::casts::common_type::branches(construct, a, *t);
                agreed = Some(common.map_err(|message| EngineError::Raised {
                    sqlstate: alloc::borrow::Cow::Borrowed("42804"),
                    message,
                })?);
            }
        }
    }
    let Some(t) = agreed else {
        return Ok(());
    };
    let oid = crate::system_catalog::pg_type_oid(t);
    (texts.into_iter()).try_for_each(|text| crate::operand_types::read_as(text, oid))
}
