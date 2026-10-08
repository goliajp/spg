//! MERGE … RETURNING: what each action leaves, and its projection.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectItem};
use spg_storage::{ColumnSchema, DataType, Row, Value};

use super::{returning, rewrite_returning_old_new};
use crate::{CancelToken, Engine, EngineError, QueryResult, build_projection};

/// v7.39 (round 130) — one per action a MERGE actually took, captured so a
/// trailing `RETURNING` can project `merge_action()` / `OLD.*` / `NEW.*` / the
/// target+source aliases after the plan applies.
pub(super) struct MergeRetRecord {
    pub(super) action: &'static str,
    /// The row as `t.*` sees it: NEW for UPDATE/INSERT, the deleted row for DELETE.
    pub(super) target_final: Vec<Value<'static>>,
    /// Pre-image (UPDATE/DELETE); `None` (→ NULL block) for INSERT.
    pub(super) old: Option<Vec<Value<'static>>>,
    /// Post-image (UPDATE/INSERT); `None` (→ NULL block) for DELETE.
    pub(super) new: Option<Vec<Value<'static>>>,
    /// The source row that drove this action (for `s.*` references).
    pub(super) source: Vec<Value<'static>>,
    /// Where the replaced or removed row lies (UPDATE / DELETE).
    pub(super) old_pos: Option<usize>,
    /// That version and the writer that ended it, and the version written:
    /// what the system columns read.
    pub(super) old_version: Option<(returning::Version, u64)>,
    pub(super) new_version: Option<returning::Version>,
}

impl Engine {
    /// v7.39 (round 130) — project a MERGE's `RETURNING` list over the actions
    /// it took. Each `MergeRetRecord` is flattened into a synthetic row whose
    /// columns cover the target alias (`t.col` = post-image), the source alias
    /// (`s.col`), the bare target names, `OLD.*`/`NEW.*` blocks, and a
    /// `__merge_action` cell; RETURNING expressions are rewritten onto those
    /// names (`merge_action()` → `__merge_action`, `OLD.c`/`NEW.c` → the block
    /// cells) and evaluated. Matches PG18 byte-identical.
    pub(super) fn build_merge_returning(
        &self,
        target: &str,
        target_alias: &str,
        source_alias: &str,
        target_cols: &[ColumnSchema],
        source_cols: &[ColumnSchema],
        records: Vec<MergeRetRecord>,
        items: &[SelectItem],
    ) -> Result<QueryResult, EngineError> {
        let t_arity = target_cols.len();
        // Synthetic schema: [t.col…] [s.col…] [bare target col…]
        //                   [__ret_old_col…] [__ret_new_col…] [__merge_action]
        let mut syn: Vec<ColumnSchema> = Vec::new();
        for c in target_cols {
            syn.push(ColumnSchema::new(
                alloc::format!("{target_alias}.{}", c.name),
                c.ty,
                c.nullable,
            ));
        }
        // the system columns of the row each action leaves, right after the
        // target's own, which is where `t.*` knows to skip them; bare ones,
        // and OLD's and NEW's, at the end
        let sys = crate::select::SYSTEM_COLUMNS
            .iter()
            .zip(crate::select::SYSTEM_COLUMN_TYPES);
        for (name, ty) in sys.clone() {
            syn.push(ColumnSchema::new(
                alloc::format!("{target_alias}.{name}"),
                ty,
                true,
            ));
        }
        for c in source_cols {
            syn.push(ColumnSchema::new(
                alloc::format!("{source_alias}.{}", c.name),
                c.ty,
                c.nullable,
            ));
        }
        for c in target_cols {
            syn.push(ColumnSchema::new(c.name.clone(), c.ty, true));
        }
        for c in target_cols {
            syn.push(ColumnSchema::new(
                alloc::format!("__ret_old_{}", c.name),
                c.ty,
                true,
            ));
        }
        for c in target_cols {
            syn.push(ColumnSchema::new(
                alloc::format!("__ret_new_{}", c.name),
                c.ty,
                true,
            ));
        }
        syn.push(ColumnSchema::new(
            alloc::string::String::from("__merge_action"),
            DataType::Text,
            false,
        ));
        for (name, ty) in sys {
            syn.push(ColumnSchema::new(String::from(*name), ty, true));
        }
        returning::image_columns(&mut syn);
        let table_oid =
            crate::system_catalog::relation_oid(self.active_catalog(), target).unwrap_or(0);

        // Expand + rewrite the projection into flat (output_name, ty, expr)
        // triples against the synthetic schema.
        let expanded = expand_merge_returning_items(items, target_alias, source_alias, target_cols);
        let projection = build_projection(
            &expanded,
            &syn,
            "",
            self.sess().speaks_mysql,
            Some(self.active_catalog()),
        )?;
        let columns: Vec<ColumnSchema> = projection
            .iter()
            .map(crate::select::ProjectedItem::to_column_schema)
            .collect();

        let ctx = self.ev_ctx(&syn, None);
        let cancel = CancelToken::none();
        let mut out_rows: Vec<Row<'static>> = Vec::with_capacity(records.len());
        for rec in &records {
            let null_block = || alloc::vec![Value::Null; t_arity];
            let left = match (rec.action, rec.old_version, rec.new_version) {
                ("DELETE", Some(old), _) => Some(old),
                (_, _, Some(new)) => Some((new, 0)),
                _ => None,
            };
            let sys = match left {
                Some((v, xmax)) => returning::version_cells(v, xmax, table_oid),
                None => core::array::from_fn(|_| Value::Null),
            };
            let mut vals: Vec<Value<'static>> = Vec::with_capacity(syn.len());
            vals.extend(rec.target_final.iter().cloned()); // t.col
            vals.extend(sys.iter().cloned()); // t.ctid …
            vals.extend(rec.source.iter().cloned()); // s.col
            vals.extend(rec.target_final.iter().cloned()); // bare target col
            vals.extend(rec.old.clone().unwrap_or_else(null_block)); // __ret_old_
            vals.extend(rec.new.clone().unwrap_or_else(null_block)); // __ret_new_
            vals.push(Value::Text(rec.action.into())); // __merge_action
            vals.extend(sys); // bare ctid …
            let new = rec.new_version.map(|v| (v, 0));
            let null_row = alloc::vec![Value::Null; t_arity];
            let new_row = rec.new.as_deref().unwrap_or(&null_row);
            let old_row = rec.old.as_deref().unwrap_or(&null_row);
            vals.extend(returning::image_cells(
                rec.old_version,
                table_oid,
                target_cols,
                old_row,
            ));
            vals.extend(returning::image_cells(new, table_oid, target_cols, new_row));
            let syn_row = Row::new(vals);
            let mut proj: Vec<Value<'static>> = Vec::with_capacity(projection.len());
            for p in &projection {
                proj.push(self.eval_expr_with_correlated(&p.expr, &syn_row, &ctx, cancel, None)?);
            }
            out_rows.push(Row::new(proj));
        }
        Ok(QueryResult::Rows {
            columns,
            rows: out_rows,
        })
    }
}

/// v7.39 (round 130) — is `e` a bare `merge_action()` call?
fn is_merge_action_call(e: &Expr) -> bool {
    matches!(e, Expr::FunctionCall { name, args, ..}
        if name.eq_ignore_ascii_case("merge_action") && args.is_empty())
}

/// v7.39 (round 130) — replace `merge_action()` calls anywhere in `expr` with a
/// reference to the synthetic `__merge_action` column (the per-row action
/// string). Mirrors `rewrite_returning_old_new`'s tree walk.
pub(super) fn rewrite_merge_action(expr: &mut Expr) {
    match expr {
        Expr::FunctionCall { name, args, .. }
            if name.eq_ignore_ascii_case("merge_action") && args.is_empty() =>
        {
            *expr = Expr::Column(spg_sql::ast::ColumnName {
                token: spg_sql::ast::SrcToken::NONE,
                qualifier: None,
                name: String::from("__merge_action"),
            });
        }
        Expr::Binary { lhs, rhs, .. } => {
            rewrite_merge_action(lhs);
            rewrite_merge_action(rhs);
        }
        Expr::Unary { expr, .. } | Expr::Cast { expr, .. } | Expr::IsNull { expr, .. } => {
            rewrite_merge_action(expr)
        }
        Expr::FunctionCall { args, .. } => {
            for a in args {
                rewrite_merge_action(a);
            }
        }
        Expr::Case {
            operand,
            branches,
            else_branch,
        } => {
            if let Some(o) = operand {
                rewrite_merge_action(o);
            }
            for (c, v) in branches {
                rewrite_merge_action(c);
                rewrite_merge_action(v);
            }
            if let Some(x) = else_branch {
                rewrite_merge_action(x);
            }
        }
        _ => {}
    }
}

/// v7.39 (round 130) — expand a MERGE RETURNING list against the synthetic
/// schema `build_merge_returning` builds. `*` → bare target columns; `OLD.*` /
/// `NEW.*` → the pre/post-image blocks (aliased back to the bare column name);
/// `t.*` / `s.*` are left for `build_projection`'s prefix expansion. Scalar
/// expressions have `merge_action()` and `OLD.`/`NEW.` qualifiers rewritten onto
/// the synthetic column names.
fn expand_merge_returning_items(
    items: &[SelectItem],
    target_alias: &str,
    source_alias: &str,
    target_cols: &[ColumnSchema],
) -> Vec<SelectItem> {
    let mut out: Vec<SelectItem> = Vec::new();
    for it in items {
        match it {
            // PG expands a bare `*` in MERGE RETURNING to the source columns
            // first, then the target columns (the MERGE range-table order).
            SelectItem::Wildcard => {
                out.push(SelectItem::QualifiedWildcard(source_alias.into()));
                out.push(SelectItem::QualifiedWildcard(target_alias.into()));
            }
            SelectItem::QualifiedWildcard(q) => {
                let ql = q.to_ascii_lowercase();
                if ql == "old" || ql == "new" {
                    let prefix = if ql == "old" {
                        "__ret_old_"
                    } else {
                        "__ret_new_"
                    };
                    for c in target_cols {
                        out.push(SelectItem::Expr {
                            expr: Expr::Column(spg_sql::ast::ColumnName {
                                token: spg_sql::ast::SrcToken::NONE,
                                qualifier: None,
                                name: alloc::format!("{prefix}{}", c.name),
                            }),
                            alias: Some(c.name.clone()),
                        });
                    }
                } else {
                    out.push(SelectItem::QualifiedWildcard(q.clone()));
                }
            }
            SelectItem::Expr { expr, alias } => {
                let mut e = expr.clone();
                // PG labels an unaliased column by its bare name (dropping the
                // qualifier) and a bare `merge_action()` "merge_action". Capture
                // that from the ORIGINAL expr, before the OLD./NEW. rewrite
                // mangles the name into `__ret_old_*`.
                let out_alias = if alias.is_some() {
                    alias.clone()
                } else if is_merge_action_call(&e) {
                    Some(String::from("merge_action"))
                } else if let Expr::Column(c) = &e {
                    Some(c.name.clone())
                } else {
                    None
                };
                rewrite_merge_action(&mut e);
                returning::rename_whole_rows(&mut e, target_cols);
                rewrite_returning_old_new(&mut e);
                out.push(SelectItem::Expr {
                    expr: e,
                    alias: out_alias,
                });
            }
        }
    }
    out
}
