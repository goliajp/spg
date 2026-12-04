//! The branches of a set operation give each column one type, which an
//! untyped string in it is read as, before any row is.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, Expr, Literal, SelectItem, SelectStatement, UnionKind};
use spg_storage::{Catalog, ColumnSchema, DataType};

use super::{Refused, plain};
use crate::EngineError;

/// What a branch gives one column.
pub(super) enum Output {
    Typed(DataType),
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

pub(super) fn check(head: &[Output], peers: &[(UnionKind, Vec<Output>)]) -> Refused {
    if peers.iter().any(|(_, p)| p.len() != head.len()) {
        return Ok(());
    }
    for (i, first) in head.iter().enumerate() {
        let rest = peers.iter().map(|(k, p)| (*k, &p[i]));
        column(core::iter::once((UnionKind::All, first)).chain(rest))?;
    }
    Ok(())
}

fn column<'a>(branches: impl Iterator<Item = (UnionKind, &'a Output)>) -> Refused {
    let mut agreed: Option<DataType> = None;
    let mut texts = Vec::new();
    for (kind, o) in branches {
        match (o, agreed) {
            (Output::Uncertain, _) => return Ok(()),
            (Output::Null, _) => {}
            (Output::Text(text), _) => texts.push(text),
            (Output::Typed(t), None) => agreed = Some(*t),
            (Output::Typed(t), Some(a)) if crate::conversions::types_unify(a, *t) => {
                agreed = crate::describe::sibling_type::resolved(&[a, *t]);
            }
            (Output::Typed(t), Some(a)) => {
                let name = crate::conversions::pg_type_name_for_error;
                return Err(EngineError::Unsupported(alloc::format!(
                    "{} types {} and {} cannot be matched",
                    crate::select::set_op_name(kind),
                    name(a),
                    name(*t)
                )));
            }
        }
    }
    let Some(t) = agreed else {
        return Ok(());
    };
    let oid = crate::system_catalog::pg_type_oid(t);
    (texts.into_iter()).try_for_each(|text| crate::operand_types::read_as(text, oid))
}
