//! Why a view is not automatically updatable, in PostgreSQL 18.6's words
//! and order of precedence.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, FromClause, InsertStatement, SelectItem, SelectStatement};
use spg_storage::{Catalog, Table, ViewDef};

use super::{ComputedViewCol, ViewRedirect, and_optional_predicates, compose_view_maps, view_refs};
use crate::Engine;
use crate::bind_names::BaseOrder as Order;

/// Why a view is not auto-updatable: one reason, by PG's precedence
/// set-op > DISTINCT > GROUP BY > HAVING > WITH > LIMIT/OFFSET >
/// aggregate > window > set-returning > not-a-single-table.
/// `Unsupported` is a shape PG may update and SPG cannot redirect yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ViewNotUpdatable {
    SetOp,
    Distinct,
    GroupBy,
    Having,
    With,
    LimitOffset,
    Aggregate,
    Window,
    SetReturning,
    NotSingleTable,
    Unsupported,
}

impl ViewNotUpdatable {
    /// PG's DETAIL line.
    pub(super) fn detail(self) -> &'static str {
        match self {
            Self::SetOp => {
                "Views containing UNION, INTERSECT, or EXCEPT are not automatically updatable."
            }
            Self::Distinct => "Views containing DISTINCT are not automatically updatable.",
            Self::GroupBy => "Views containing GROUP BY are not automatically updatable.",
            Self::Having => "Views containing HAVING are not automatically updatable.",
            Self::With => "Views containing WITH are not automatically updatable.",
            Self::LimitOffset => {
                "Views containing LIMIT or OFFSET are not automatically updatable."
            }
            Self::Aggregate => {
                "Views that return aggregate functions are not automatically updatable."
            }
            Self::Window => "Views that return window functions are not automatically updatable.",
            Self::SetReturning => {
                "Views that return set-returning functions are not automatically updatable."
            }
            Self::NotSingleTable => {
                "Views that do not select from a single table or view are not automatically \
                 updatable."
            }
            Self::Unsupported => "This view shape is not auto-updatable in SPG.",
        }
    }
}

/// What the view's output columns make it: one returning an aggregate, a
/// window function or a set-returning call is not updatable.
fn item_reason(cat: &spg_storage::Catalog, items: &[SelectItem]) -> Option<ViewNotUpdatable> {
    let exprs = || {
        items.iter().filter_map(|i| match i {
            SelectItem::Expr { expr, .. } => Some(expr),
            _ => None,
        })
    };
    if exprs().any(crate::aggregate::contains_aggregate) {
        return Some(ViewNotUpdatable::Aggregate);
    }
    if exprs().any(|e| any_node(e, &|n| matches!(n, Expr::WindowFunction { .. }))) {
        return Some(ViewNotUpdatable::Window);
    }
    let user_set = |n: &Expr| match n {
        Expr::FunctionCall { name, .. } => cat.functions_on_path(name).iter().any(|f| {
            let r = f.returns.trim().to_ascii_uppercase();
            r.starts_with("SETOF") || r.starts_with("TABLE(")
        }),
        _ => false,
    };
    if exprs().any(|e| crate::select::expr_contains_builtin_srf(e) || any_node(e, &user_set)) {
        return Some(ViewNotUpdatable::SetReturning);
    }
    None
}

fn any_node(e: &Expr, f: &dyn Fn(&Expr) -> bool) -> bool {
    let mut found = false;
    let mut probe = e.clone();
    crate::expr_analysis::rewrite_nodes_mut(&mut probe, &mut |n| {
        found |= f(n);
        found
    });
    found
}

/// The redirect of a write through `view`, whose base an older release's
/// statement takes in the order `older`.
pub(super) fn of_view(
    engine: &Engine,
    view: &str,
    older: Order,
) -> Result<ViewRedirect, ViewNotUpdatable> {
    redirect_checked(engine.active_catalog(), view, engine.base_order(older))
}

/// The redirect of an UPDATE or DELETE.
pub(super) fn reentered(engine: &Engine, view: &str) -> Result<ViewRedirect, ViewNotUpdatable> {
    of_view(engine, view, Order::ViewFirst)
}

pub(super) fn of_insert(
    engine: &Engine,
    stmt: &InsertStatement,
) -> Result<ViewRedirect, ViewNotUpdatable> {
    of_view(engine, &stmt.table, Order::of_insert(stmt))
}

fn redirect_checked(
    catalog: &Catalog,
    view_name: &str,
    order: Order,
) -> Result<ViewRedirect, ViewNotUpdatable> {
    let view = catalog
        .view(view_name)
        .ok_or(ViewNotUpdatable::Unsupported)?;
    redirect_for_definition(catalog, view, order)
}

pub(super) fn view_redirect_for_definition(
    catalog: &Catalog,
    view: &ViewDef,
) -> Result<ViewRedirect, ViewNotUpdatable> {
    redirect_for_definition(catalog, view, Order::AsRead)
}

fn redirect_for_definition(
    catalog: &Catalog,
    view: &ViewDef,
    order: Order,
) -> Result<ViewRedirect, ViewNotUpdatable> {
    let view_name = view.name.as_str();
    let this_check = view.check_option;
    let stmt = spg_sql::parser::parse_stored_statement(&view.body)
        .map_err(|_| ViewNotUpdatable::Unsupported)?;
    let select = match stmt {
        spg_sql::ast::Statement::Select(s) => s,
        _ => return Err(ViewNotUpdatable::Unsupported),
    };
    let from = checked_from(catalog, &select)?;
    let (primary_name, below) = crate::bind_names::view_base(catalog, &from.primary, order);
    let base = catalog.get(&primary_name);
    let is_leaf = base.is_some();
    let out_cols = projected_columns(&select.items, &view.columns, base)?;
    let mut computed: Vec<ComputedViewCol> = out_cols
        .iter()
        .filter_map(|(n, _, e)| {
            e.clone().map(|def| ComputedViewCol {
                name: n.clone(),
                def,
                origin_view: String::from(view_name),
                origin_col: n.clone(),
            })
        })
        .collect();
    // The simple view→base pairs. `col_map` stays EMPTY on the pure
    // identity shape (no rename, no alias, no computed column) so the
    // established fast path — no rewriting at all — is byte-identical.
    let all_simple: Vec<(String, String)> = out_cols
        .iter()
        .filter_map(|(n, b, _)| b.clone().map(|b| (n.clone(), b)))
        .collect();
    // what the primary has, in its own order
    let primary_cols: Vec<String> = if is_leaf {
        let base = catalog.get(&primary_name);
        base.map(|t| t.schema().columns.iter().map(|c| c.name.clone()).collect())
            .unwrap_or_default()
    } else {
        let cols = crate::describe::describe_view_key_columns(catalog, &primary_name);
        cols.into_iter().map(|c| c.name).collect()
    };
    let adopts = out_cols.is_empty();
    let identity = adopts
        || computed.is_empty()
            && out_cols.len() == primary_cols.len()
            && (out_cols.iter().zip(&primary_cols))
                .all(|((v, b, _), p)| v == p && b.as_ref() == Some(p));
    let this_map: Vec<(String, String)> = if identity { Vec::new() } else { all_simple };
    let view_cols: Vec<(String, Option<String>)> = if computed.is_empty() {
        Vec::new()
    } else {
        out_cols
            .iter()
            .map(|(n, b, _)| (n.clone(), b.clone()))
            .collect()
    };
    let known = (from.primary.alias.clone())
        .unwrap_or_else(|| spg_sql::namespace::bare_of(&primary_name).into());
    let mut this_where = select.where_;

    // Leaf: the primary is a real base table.
    if catalog.get(&primary_name).is_some() {
        let refs = view_refs::ViewRefs::of_base(catalog, &primary_name, &known);
        for e in (this_where.iter_mut()).chain(computed.iter_mut().map(|c| &mut c.def)) {
            refs.mark(e).map_err(|_| ViewNotUpdatable::Unsupported)?;
        }
        let mut chain = Vec::new();
        if let Some(w) = &this_where {
            chain.push((
                alloc::string::String::from(view_name),
                w.clone(),
                this_check,
            ));
        }
        return Ok(ViewRedirect {
            base: primary_name,
            where_at_base: this_where,
            col_map: this_map,
            computed,
            view_cols,
            check_chain: chain,
        });
    }
    // Nested: the primary is itself an auto-updatable view — recurse and compose.
    if catalog.has_view(&primary_name) {
        let inner = redirect_checked(catalog, &primary_name, below)?;
        // this view's WHERE names the inner view's columns
        let refs = view_refs::ViewRefs::of_view(catalog, &primary_name, &inner, &known);
        if let Some(w) = &mut this_where {
            refs.mark(w).map_err(|_| ViewNotUpdatable::Unsupported)?;
        }
        let this_where_at_base = this_where;
        let mut chain = Vec::new();
        if let Some(w) = &this_where_at_base {
            chain.push((
                alloc::string::String::from(view_name),
                w.clone(),
                this_check,
            ));
        }
        chain.extend(inner.check_chain);
        if inner.computed.is_empty() {
            return Ok(ViewRedirect {
                base: inner.base,
                where_at_base: and_optional_predicates(this_where_at_base, inner.where_at_base),
                col_map: compose_view_maps(&this_map, &inner.col_map),
                computed: Vec::new(),
                view_cols: Vec::new(),
                check_chain: chain,
            });
        }
        // over a computed inner view each column resolves through the inner's
        // (a computed one keeps its origin; a wildcard adopts them unchanged)
        let inner_by_name: alloc::collections::BTreeMap<&str, &Option<String>> = inner
            .view_cols
            .iter()
            .map(|(n, b)| (n.as_str(), b))
            .collect();
        let mut composed: Vec<(String, Option<String>, Option<&ComputedViewCol>)> = Vec::new();
        if out_cols.is_empty() {
            for (n, b) in &inner.view_cols {
                let c = inner.computed.iter().find(|c| c.name == *n);
                composed.push((n.clone(), b.clone(), c));
            }
        } else {
            for (name, inner_ref, _) in &out_cols {
                let inner_ref = inner_ref.as_ref().ok_or(ViewNotUpdatable::Unsupported)?; // all-simple here
                if let Some(c) = inner.computed.iter().find(|c| c.name == *inner_ref) {
                    composed.push((name.clone(), None, Some(c)));
                } else {
                    let base = inner_by_name
                        .get(inner_ref.as_str())
                        .ok_or(ViewNotUpdatable::Unsupported)?;
                    // A simple inner column — its base name is right there.
                    composed.push((name.clone(), (*base).clone(), None));
                }
            }
        }
        let computed: Vec<ComputedViewCol> = composed
            .iter()
            .filter_map(|(n, _, c)| {
                c.map(|c| ComputedViewCol {
                    name: n.clone(),
                    def: c.def.clone(),
                    origin_view: c.origin_view.clone(),
                    origin_col: c.origin_col.clone(),
                })
            })
            .collect();
        let col_map: Vec<(String, String)> = composed
            .iter()
            .filter_map(|(n, b, _)| b.clone().map(|b| (n.clone(), b)))
            .collect();
        let view_cols: Vec<(String, Option<String>)> = composed
            .iter()
            .map(|(n, b, _)| (n.clone(), b.clone()))
            .collect();
        return Ok(ViewRedirect {
            base: inner.base,
            where_at_base: and_optional_predicates(this_where_at_base, inner.where_at_base),
            col_map,
            computed,
            view_cols,
            check_chain: chain,
        });
    }
    Err(ViewNotUpdatable::Unsupported)
}

fn checked_from<'a>(
    catalog: &Catalog,
    select: &'a SelectStatement,
) -> Result<&'a FromClause, ViewNotUpdatable> {
    // a WHERE and an ORDER BY are allowed, as PG auto-updates them; the
    // checks run in PG's reporting order (views breaking two rules at once)
    if !select.unions.is_empty() {
        return Err(ViewNotUpdatable::SetOp);
    }
    if select.distinct {
        return Err(ViewNotUpdatable::Distinct);
    }
    if select.group_by.is_some() || select.group_by_all {
        return Err(ViewNotUpdatable::GroupBy);
    }
    if select.having.is_some() {
        return Err(ViewNotUpdatable::Having);
    }
    if !select.ctes.is_empty() {
        return Err(ViewNotUpdatable::With);
    }
    if select.limit.is_some() || select.offset.is_some() {
        return Err(ViewNotUpdatable::LimitOffset);
    }
    if let Some(why) = item_reason(catalog, &select.items) {
        return Err(why);
    }
    let from = select
        .from
        .as_ref()
        .ok_or(ViewNotUpdatable::NotSingleTable)?;
    if !from.joins.is_empty() {
        return Err(ViewNotUpdatable::NotSingleTable);
    }
    if from.primary.unnest_expr.is_some() || from.primary.as_of_segment.is_some() {
        return Err(ViewNotUpdatable::NotSingleTable);
    }
    Ok(from)
}

// View column name, base column when writable, and expression for a computed column.
type ProjectedColumn = (String, Option<String>, Option<Expr>);

fn projected_columns(
    items: &[SelectItem],
    rename_cols: &[String],
    base: Option<&Table>,
) -> Result<Vec<ProjectedColumn>, ViewNotUpdatable> {
    // each output column is a primary column (writable) or, at the leaf, a
    // computed one (readable only); named by the rename list, else the
    // alias, else the column's own name; `*` projects declaration order
    let mut out_cols = Vec::new();
    for item in items {
        match item {
            spg_sql::ast::SelectItem::Wildcard | spg_sql::ast::SelectItem::QualifiedWildcard(_) => {
                // Leaf: resolve the primary's output columns (a base table's schema). Over a nested
                // view the wildcard is the identity pass-through (no per-column info needed) —
                // renamed-wildcard-over-nested-view bails at the rename length check below, as
                // before.
                if let Some(base) = base {
                    for c in &base.schema().columns {
                        out_cols.push((c.name.clone(), Some(c.name.clone()), None));
                    }
                }
            }
            spg_sql::ast::SelectItem::Expr { expr, alias } => match expr {
                spg_sql::ast::Expr::Column(c) => {
                    let name = alias.clone().unwrap_or_else(|| c.name.clone());
                    out_cols.push((name, Some(c.name.clone()), None));
                }
                other => {
                    // a computed column keeps the view updatable at the leaf
                    // level; over a nested view SPG cannot redirect it yet
                    if base.is_none() {
                        return Err(ViewNotUpdatable::Unsupported);
                    }
                    let name = alias.clone().unwrap_or_else(|| String::from("?column?"));
                    out_cols.push((name, None, Some(other.clone())));
                }
            },
        }
    }
    // A rename list overrides every view-side name positionally.
    if !rename_cols.is_empty() {
        if rename_cols.len() != out_cols.len() {
            return Err(ViewNotUpdatable::Unsupported);
        }
        for (slot, name) in out_cols.iter_mut().zip(rename_cols) {
            slot.0.clone_from(name);
        }
    }
    Ok(out_cols)
}
