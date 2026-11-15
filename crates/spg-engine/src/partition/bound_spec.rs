//! A partition's bound as written, checked against its parent and its
//! siblings and made the role the partition records. CREATE TABLE …
//! PARTITION OF and ATTACH PARTITION share it, with PostgreSQL's errors
//! and the values they point at.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, Literal, PartitionOfBoundsAst, SrcToken};
use spg_sql::namespace::relname;
use spg_storage::{ColumnSchema, DataType, PartitionBound, PartitionKind, PartitionRole, Value};

use super::range_bounds::{RangeRefusal, check_new_range, is_infinite, range_siblings};
use super::{children_of_parent, role_holds};
use crate::{Engine, EngineError};

pub(crate) fn raised(code: &'static str, message: String) -> EngineError {
    EngineError::Raised {
        sqlstate: code.into(),
        message,
    }
}

pub(crate) fn at(token: SrcToken, inner: EngineError) -> EngineError {
    EngineError::At {
        token,
        inner: Box::new(inner),
    }
}

/// What a partition's parent is partitioned by.
struct Parent {
    key: String,
    kind: PartitionKind,
    key_columns: Vec<ColumnSchema>,
}

impl Engine {
    /// The role `bounds` gives partition `child` of `parent`, refused as
    /// PostgreSQL refuses it: a bound of another strategy, a bad value, an
    /// empty or overlapping range, a modulus out of line, a second DEFAULT,
    /// or rows already in the DEFAULT partition that the bound would claim.
    pub(crate) fn partition_role_for(
        &self,
        parent: &str,
        child: &str,
        bounds: PartitionOfBoundsAst,
    ) -> Result<PartitionRole, EngineError> {
        let p = self.parent_of_bound(parent)?;
        let strategy = match p.kind {
            PartitionKind::Range => "range",
            PartitionKind::List => "list",
            PartitionKind::Hash => "hash",
        };
        let fits = matches!(
            (&bounds, p.kind),
            (PartitionOfBoundsAst::Default { .. }, _)
                | (PartitionOfBoundsAst::Range { .. }, PartitionKind::Range)
                | (PartitionOfBoundsAst::List { .. }, PartitionKind::List)
                | (PartitionOfBoundsAst::Hash { .. }, PartitionKind::Hash)
        );
        if !fits {
            let msg = format!("invalid bound specification for a {strategy} partition");
            return Err(at(bounds.at(), raised("42P16", msg)));
        }
        let cat = self.active_catalog();
        let default = (children_of_parent(cat, &p.key).into_iter())
            .filter(|c| c != child)
            .find(|c| {
                cat.get(c).is_some_and(|t| {
                    matches!(
                        t.schema().partition_role,
                        Some(PartitionRole::Default { .. })
                    )
                })
            });
        let role = match bounds {
            PartitionOfBoundsAst::Default { at: tok } => {
                if p.kind == PartitionKind::Hash {
                    let msg = "a hash-partitioned table may not have a default partition";
                    return Err(raised("42P16", msg.into()));
                }
                if let Some(d) = default {
                    let msg = format!(
                        "partition \"{}\" conflicts with existing default partition \"{}\"",
                        relname(child),
                        relname(&d)
                    );
                    return Err(at(tok, raised("42P17", msg)));
                }
                return Ok(PartitionRole::Default { parent_name: p.key });
            }
            PartitionOfBoundsAst::Range { lower, upper, .. } => {
                self.range_role(&p, child, &lower, &upper)?
            }
            PartitionOfBoundsAst::List { values, .. } => self.list_role(&p, child, values)?,
            PartitionOfBoundsAst::Hash {
                modulus,
                remainder,
                at: tok,
            } => self.hash_role_for(&p, child, modulus, remainder, tok)?,
        };
        if let Some(d) = default {
            self.refuse_default_rows(&p, &d, &role)?;
        }
        Ok(role)
    }

    fn parent_of_bound(&self, parent: &str) -> Result<Parent, EngineError> {
        let t = self.active_catalog().get(parent).ok_or_else(|| {
            EngineError::Storage(spg_storage::StorageError::TableNotFound {
                name: parent.into(),
            })
        })?;
        let Some(PartitionRole::Parent {
            kind,
            key_column_positions,
            ..
        }) = t.schema().partitioned_as()
        else {
            return Err(EngineError::Unsupported(format!(
                "\"{}\" is not partitioned",
                relname(parent)
            )));
        };
        Ok(Parent {
            key: t.schema().name.clone(),
            kind: *kind,
            key_columns: (key_column_positions.iter())
                .map(|p| t.schema().columns[*p].clone())
                .collect(),
        })
    }

    fn range_role(
        &self,
        p: &Parent,
        child: &str,
        lower: &[(Expr, SrcToken)],
        upper: &[(Expr, SrcToken)],
    ) -> Result<PartitionRole, EngineError> {
        for (side, list) in [("FROM", lower), ("TO", upper)] {
            if list.len() != p.key_columns.len() {
                let msg = format!("{side} must specify exactly one value per partitioning column");
                return Err(raised("42P16", msg));
            }
        }
        let lo = self.range_values(p, lower)?;
        let hi = self.range_values(p, upper)?;
        let siblings = range_siblings(self.active_catalog(), &p.key, child);
        let types: Vec<DataType> = p.key_columns.iter().map(|c| c.ty).collect();
        match check_new_range(&lo, &hi, &siblings) {
            None => {}
            Some(RangeRefusal::Empty { column }) => {
                let show =
                    |b: &[PartitionBound]| crate::system_catalog::range_bound_list_sql(b, &types);
                let msg = format!(
                    "empty range bound specified for partition \"{}\" DETAIL: Specified lower \
                     bound ({}) is greater than or equal to upper bound ({}).",
                    relname(child),
                    show(&lo),
                    show(&hi)
                );
                return Err(at(lower[column].1, raised("42P17", msg)));
            }
            Some(RangeRefusal::Overlaps {
                with,
                upper: on_upper,
                column,
            }) => {
                let tok = if on_upper {
                    upper[column].1
                } else {
                    lower[column].1
                };
                return Err(at(tok, overlap(child, &with)));
            }
        }
        Ok(PartitionRole::Range {
            parent_name: p.key.clone(),
            lower: lo,
            upper: hi,
        })
    }

    /// One side's values, each read as its key column's type; a value
    /// after MINVALUE (MAXVALUE) must be MINVALUE (MAXVALUE) too.
    fn range_values(
        &self,
        p: &Parent,
        side: &[(Expr, SrcToken)],
    ) -> Result<Vec<PartitionBound>, EngineError> {
        let mut out = Vec::with_capacity(side.len());
        for ((e, tok), col) in side.iter().zip(&p.key_columns) {
            out.push(self.range_value(e, *tok, col)?);
        }
        let mut infinite: Option<&PartitionBound> = None;
        for (b, (_, tok)) in out.iter().zip(side) {
            match infinite {
                Some(inf) if b != inf => {
                    let word = if *inf == PartitionBound::MinValue {
                        "MINVALUE"
                    } else {
                        "MAXVALUE"
                    };
                    let msg = format!("every bound following {word} must also be {word}");
                    return Err(at(*tok, raised("42804", msg)));
                }
                None if is_infinite(b) => infinite = Some(b),
                _ => {}
            }
        }
        Ok(out)
    }

    fn range_value(
        &self,
        e: &Expr,
        tok: SrcToken,
        col: &ColumnSchema,
    ) -> Result<PartitionBound, EngineError> {
        match e {
            Expr::FunctionCall { name, args, .. } if args.is_empty() && name == "MINVALUE" => {
                return Ok(PartitionBound::MinValue);
            }
            Expr::FunctionCall { name, args, .. } if args.is_empty() && name == "MAXVALUE" => {
                return Ok(PartitionBound::MaxValue);
            }
            Expr::Column(_) => {
                let msg = "cannot use column reference in partition bound expression";
                return Err(at(tok, raised("0A000", msg.into())));
            }
            Expr::Literal(Literal::Null) => {
                return Err(raised("42P17", "cannot specify NULL in range bound".into()));
            }
            _ => {}
        }
        let v = self.bound_value(e, col)?;
        if v.is_null() {
            return Err(raised("42P17", "cannot specify NULL in range bound".into()));
        }
        Ok(column_bound(v, col.ty))
    }

    /// A bound's value as its key column holds it: a timestamptz literal is
    /// a wall clock in the session's zone, any other value is converted to
    /// the column's type.
    pub(crate) fn bound_value(
        &self,
        e: &Expr,
        col: &ColumnSchema,
    ) -> Result<Value<'static>, EngineError> {
        let sess = self.dml_session();
        let ctx = crate::eval::EvalContext::new(&[], None).with_session(&sess);
        let row = spg_storage::Row::new(Vec::new());
        if col.ty == DataType::Timestamptz && crate::eval::is_unknown_string_literal(e) {
            let cast = Expr::Cast {
                expr: Box::new(e.clone()),
                target: spg_sql::ast::CastTarget::Timestamptz,
            };
            return crate::eval::eval_expr(&cast, &row, &ctx).map_err(EngineError::Eval);
        }
        let v = crate::eval::eval_expr(e, &row, &ctx).map_err(EngineError::Eval)?;
        match (&v, col.ty) {
            (Value::Text(_), DataType::Text | DataType::Varchar(_) | DataType::Char(_)) => Ok(v),
            (_, DataType::Text | DataType::Varchar(_) | DataType::Char(_)) if !v.is_null() => {
                Ok(Value::Text(crate::eval::value_to_text(&v).into()))
            }
            _ => crate::conversions::coerce_value(v, col.ty, &col.name, 0),
        }
    }

    fn list_role(
        &self,
        p: &Parent,
        child: &str,
        values: Vec<(Expr, SrcToken)>,
    ) -> Result<PartitionRole, EngineError> {
        let textual = super::bound_text_kind(p.key_columns[0].ty);
        let mut bounds: Vec<(PartitionBound, SrcToken)> = Vec::with_capacity(values.len());
        for (v, tok) in values {
            let b = super::evaluate_partition_bound(v, textual)?;
            if !bounds.iter().any(|(x, _)| *x == b) {
                bounds.push((b, tok));
            }
        }
        // the first value a sibling already holds is pointed at
        let cat = self.active_catalog();
        let siblings: Vec<(String, Vec<PartitionBound>)> = (children_of_parent(cat, &p.key))
            .into_iter()
            .filter(|c| c != child)
            .filter_map(|c| match &cat.get(&c)?.schema().partition_role {
                Some(PartitionRole::List { values, .. }) => Some((c, values.clone())),
                _ => None,
            })
            .collect();
        for (b, tok) in &bounds {
            if let Some((sib, _)) = siblings.iter().find(|(_, theirs)| theirs.contains(b)) {
                return Err(at(*tok, overlap(child, sib)));
            }
        }
        let bounds = bounds.into_iter().map(|(b, _)| b).collect();
        Ok(PartitionRole::List {
            parent_name: p.key.clone(),
            values: bounds,
        })
    }

    fn hash_role_for(
        &self,
        p: &Parent,
        child: &str,
        modulus: u32,
        remainder: u32,
        tok: SrcToken,
    ) -> Result<PartitionRole, EngineError> {
        use super::hash_moduli::{HashRefusal, check_new_hash};
        if modulus == 0 {
            let msg = "modulus for hash partition must be an integer value greater than zero";
            return Err(raised("42P16", msg.into()));
        }
        if remainder >= modulus {
            let msg = "remainder for hash partition must be less than modulus";
            return Err(raised("42P16", msg.into()));
        }
        let cat = self.active_catalog();
        let siblings: Vec<(String, u32, u32)> = (children_of_parent(cat, &p.key).into_iter())
            .filter(|c| c != child)
            .filter_map(|c| match cat.get(&c)?.schema().partition_role {
                Some(PartitionRole::Hash {
                    modulus, remainder, ..
                }) => Some((String::from(relname(&c)), modulus, remainder)),
                _ => None,
            })
            .collect();
        match check_new_hash(modulus, remainder, &siblings) {
            None => Ok(super::hash_role(cat, &p.key, modulus, remainder)),
            Some(HashRefusal::NotAFactor(detail)) => Err(raised(
                "42P17",
                format!(
                    "every hash partition modulus must be a factor of the next larger modulus \
                     DETAIL: {detail}"
                ),
            )),
            Some(HashRefusal::Overlaps(with)) => Err(at(tok, overlap(child, &with))),
        }
    }

    /// PostgreSQL's 23514 when a row already in DEFAULT partition `d` would
    /// belong to the new bound `role`.
    fn refuse_default_rows(
        &self,
        p: &Parent,
        d: &str,
        role: &PartitionRole,
    ) -> Result<(), EngineError> {
        let Some(t) = self.active_catalog().get(d) else {
            return Ok(());
        };
        let positions: Vec<usize> = (p.key_columns.iter())
            .filter_map(|k| t.schema().columns.iter().position(|c| c.name == k.name))
            .collect();
        let live = self.check_snapshot();
        for (_, row) in t.scan_visible(&live) {
            let keys: Vec<Value<'_>> = (positions.iter())
                .map(|i| row.values.get(*i).cloned().unwrap_or(Value::Null))
                .collect();
            if role_holds(role, &keys) {
                let msg = format!(
                    "updated partition constraint for default partition \"{}\" would be \
                     violated by some row",
                    relname(d)
                );
                return Err(raised("23514", msg).on_table(d));
            }
        }
        Ok(())
    }
}

fn overlap(child: &str, with: &str) -> EngineError {
    let msg = format!(
        "partition \"{}\" would overlap partition \"{}\"",
        relname(child),
        relname(with)
    );
    raised("42P17", msg)
}

/// A key column's value as the bound its type compares by.
fn column_bound(v: Value<'static>, ty: DataType) -> PartitionBound {
    match v {
        Value::Int(n) => PartitionBound::Int(n),
        Value::BigInt(n) => PartitionBound::BigInt(n),
        Value::SmallInt(n) => PartitionBound::SmallInt(n),
        Value::Date(d) => PartitionBound::Date(d),
        Value::Timestamp(m) => PartitionBound::TimestampTz(m),
        other => {
            let text = match other {
                Value::Text(s) => String::from(s.as_ref()),
                o => crate::eval::value_to_text(&o),
            };
            debug_assert!(super::bound_text_kind(ty));
            PartitionBound::Text(text)
        }
    }
}
