//! Where a MERGE's RETURNING list is evaluated, and what it describes.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectItem};
use spg_storage::{Catalog, ColumnSchema, DataType};

use super::super::{returning, rewrite_returning_old_new};
use crate::{EngineError, build_projection};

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
pub(super) fn expand_merge_returning_items(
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

/// The synthetic row a MERGE's RETURNING list is evaluated over, and the
/// list projected onto it: the executor's columns, and Describe's.
pub(crate) fn merge_returning_projection(
    target_alias: &str,
    source_alias: &str,
    target_cols: &[ColumnSchema],
    source_cols: &[ColumnSchema],
    items: &[SelectItem],
    mysql: bool,
    catalog: &spg_storage::Catalog,
) -> Result<(Vec<ColumnSchema>, Vec<crate::select::ProjectedItem>), EngineError> {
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
    // Expand + rewrite the projection into flat (output_name, ty, expr)
    // triples against the synthetic schema.
    let expanded = expand_merge_returning_items(items, target_alias, source_alias, target_cols);
    let projection = build_projection(&expanded, &syn, "", mysql, Some(catalog))?;
    Ok((syn, projection))
}

/// A MERGE's RETURNING columns, from the projection its executor builds,
/// for Describe; NoData when a relation it names cannot be resolved here.
pub(crate) fn merge_returning_columns(
    m: &spg_sql::ast::MergeStatement,
    catalog: &Catalog,
    typing: crate::describe::Typing,
) -> Vec<ColumnSchema> {
    let Some(items) = &m.returning else {
        return Vec::new();
    };
    let Some(target) = catalog.get(&m.target) else {
        return Vec::new();
    };
    let source_cols = match &m.source_select {
        Some(sub) => {
            let mut cols = crate::describe::describe_select_columns(sub, catalog, typing, &[], 0);
            for (c, name) in cols.iter_mut().zip(&m.source_column_aliases) {
                c.name.clone_from(name);
            }
            cols
        }
        None => match catalog.get(&m.source) {
            Some(t) => t.schema().columns.clone(),
            None => return Vec::new(),
        },
    };
    let mysql = matches!(
        typing,
        crate::describe::Typing::Evaluated(crate::describe::Dialect::MySql)
    );
    merge_returning_projection(
        m.target_alias.as_deref().unwrap_or(&m.target),
        m.source_alias.as_deref().unwrap_or(&m.source),
        &target.schema().columns,
        &source_cols,
        items,
        mysql,
        catalog,
    )
    .map(|(_, projection)| {
        projection
            .iter()
            .map(crate::select::ProjectedItem::to_column_schema)
            .collect()
    })
    .unwrap_or_default()
}
