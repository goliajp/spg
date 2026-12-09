//! Hash-join keys over composite values.
//!
//! A table stores a composite column as a JSON object, while a derived
//! table, a function or a row constructor hands the join a record. Both
//! halves of the join have to encode the same record the same way, so a
//! composite key position is read as a record on both sides and encoded
//! by its field values alone: field names do not take part in `=`. An
//! array of a composite type is stored as the text of each record and is
//! read back as records the same way.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ColumnSchema, Value};

use crate::aggregate::{self, JoinKeyMode};
use crate::eval::EvalContext;

/// The composite types of the key columns of the probe side (`left`) and
/// of the build side (`peer`), given `(left, peer)` positions.
pub(super) fn sides<'s>(
    pairs: &[(usize, usize)],
    left: &'s [ColumnSchema],
    peer: &'s [ColumnSchema],
) -> (Types<'s>, Types<'s>) {
    (
        types(peer, pairs.iter().map(|p| p.1)),
        types(left, pairs.iter().map(|p| p.0)),
    )
}

/// The composite type of each key column on one side, `None` when no key
/// column holds one (the common case, which encodes as before).
type Types<'s> = Option<Vec<Option<&'s str>>>;

fn types<'s>(cols: &'s [ColumnSchema], positions: impl Iterator<Item = usize>) -> Types<'s> {
    let types: Vec<Option<&str>> = positions
        .map(|p| cols.get(p).and_then(|c| c.user_composite_type.as_deref()))
        .collect();
    types.iter().any(Option::is_some).then_some(types)
}

/// The key of one row's join values: `aggregate::encode_join_key_refs`,
/// except that a record, or a stored composite of a type in `types`, is
/// encoded by its fields, on either side whether or not it knows the type.
pub(super) fn encode(
    vals: &[&Value],
    out: &mut String,
    modes: &[JoinKeyMode],
    types: &Types<'_>,
    ctx: &EvalContext<'_>,
) {
    if types.is_none()
        && !vals
            .iter()
            .any(|v| matches!(v, Value::Composite(_) | Value::RecordArray(_)))
    {
        aggregate::encode_join_key_refs(vals, out, modes);
        return;
    }
    let types = types.as_deref().unwrap_or_default();
    out.clear();
    let mut one = String::new();
    for (i, v) in vals.iter().enumerate() {
        let v = match (types.get(i).copied().flatten(), v) {
            (Some(t), Value::Json(_) | Value::Text(_)) => {
                crate::eval::resolve::json_to_composite(v, t, ctx)
                    .map_or(Cow::Borrowed(*v), Cow::Owned)
            }
            (Some(t), Value::TextArray(items)) => {
                records(items, t, ctx).map_or(Cow::Borrowed(*v), Cow::Owned)
            }
            _ => Cow::Borrowed(*v),
        };
        match v.as_ref() {
            Value::Composite(fields) => push_record(out, fields, &mut one),
            Value::RecordArray(items) => {
                out.push('[');
                for item in items {
                    match item {
                        Value::Composite(fields) => push_record(out, fields, &mut one),
                        item => {
                            aggregate::encode_join_key_refs(&[item], &mut one, &[]);
                            out.push_str(&one);
                        }
                    }
                }
                out.push(']');
            }
            v => {
                let mode = modes.get(i).copied().unwrap_or_default();
                aggregate::encode_join_key_refs(&[v], &mut one, &[mode]);
                out.push_str(&one);
            }
        }
    }
}

/// A stored array of composites, its elements' texts, read as records.
fn records(
    items: &[Option<String>],
    type_name: &str,
    ctx: &EvalContext<'_>,
) -> Option<Value<'static>> {
    let cat = ctx.catalog?;
    let def = crate::plpgsql::row_types::composite_def(cat, type_name)?;
    crate::record_array::stored_of_type(items.to_vec(), &def, cat).ok()
}

fn push_record(out: &mut String, fields: &[(String, Value<'static>)], one: &mut String) {
    out.push('(');
    for (_, f) in fields {
        match f {
            Value::Composite(inner) => push_record(out, inner, one),
            f => {
                aggregate::encode_join_key_refs(&[f], one, &[]);
                out.push_str(one);
            }
        }
    }
    out.push(')');
}
