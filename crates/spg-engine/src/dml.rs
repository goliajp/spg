//! DML execution — the row-mutating statements (INSERT / UPDATE /
//! MERGE / DELETE) lifted out of `lib.rs` (v7.32 engine
//! modularisation). These `impl Engine` methods are dispatched from
//! `Engine::execute` and reach deep into the storage / catalog / WAL
//! internals, which `lib.rs` exposes pub(crate) for them.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, InsertStatement, SelectItem};

/// v7.37.19 (19.13) — view auto-updatable redirect.
///
/// PG calls a view "simple-query" auto-updatable when its body has
/// the shape `SELECT col1, col2, ... FROM base_table` with no
/// joins / WHERE / GROUP BY / HAVING / DISTINCT / aggregates /
/// unions / ORDER BY / LIMIT / OFFSET. SPG mirrors PG's rule.
///
/// When `view_name` matches such a view in the active catalog,
/// returns `Some(base_table_name)` and the INSERT/UPDATE/DELETE
/// dispatcher rewrites stmt.table to the base. Column lists are
/// preserved as-is — the parsed view body has plain Column
/// references with the same names as the base table's columns
/// (column rename via the view's `columns:` field is rejected by
/// the auto-updatable check), so no per-column mapping is needed.
///
/// Returns None when:
///   - view_name is not a view (a real table → caller's existing path)
///   - the view's body is not a simple-query shape
///   - the view's `columns:` field is non-empty (column rename)
/// v7.38 (read01 P6.46) — resolve an auto-updatable simple view to its base
/// table plus the view's own WHERE predicate (if any). UPDATE / DELETE on the
/// view rewrite to the base table AND-ing the view's WHERE onto the caller's;
/// INSERT ignores the WHERE (no WITH CHECK OPTION support yet). Returns `None`
/// when the view is not a simple single-table projection.
/// v7.39 (round 136) — the resolved target of a write through an auto-updatable
/// view, following nested views down to the real base table.
/// v7.39 (round 154/155) — one computed (expression) column of a view,
/// as seen from the OUTERMOST redirected view.
#[derive(Clone)]
struct ComputedViewCol {
    /// The column's name at the outermost view.
    name: String,
    /// Defining expression, over base-table columns.
    def: spg_sql::ast::Expr,
    /// The view level that defines the expression and its column name
    /// THERE — PG attributes a write-target error to that level even
    /// when an outer view re-exports the column under another name.
    origin_view: String,
    origin_col: String,
}

struct ViewRedirect {
    /// The real base table (bottom of the view chain).
    base: String,
    /// Composed WHERE (every level's predicate AND-ed), in base columns. Filters
    /// which base rows an UPDATE / DELETE through the view may touch.
    where_at_base: Option<spg_sql::ast::Expr>,
    /// Outermost-view-col → base-table-col map (composed across the chain).
    /// Empty when no level renames columns (the common path).
    col_map: Vec<(String, String)>,
    /// v7.39 (round 154) — computed (expression) view columns. PG keeps
    /// such a view auto-updatable; a write TARGETING one of these errors
    /// ("View columns that are not columns of their base relation are
    /// not updatable"), reads of them rewrite to the expression. Round
    /// 155 — a plain projection over a computed view composes: the
    /// re-exported column carries the DEFINING level's view and column
    /// name (PG attributes the error there, through any outer rename).
    computed: Vec<ComputedViewCol>,
    /// v7.39 (round 154) — the view's full output column order,
    /// `(view_col, Some(base_col) = simple | None = computed)`. Filled
    /// only when `computed` is non-empty (positional writes can no
    /// longer be derived from `col_map` alone then).
    view_cols: Vec<(String, Option<String>)>,
    /// Per-level `(view_name, qual_at_base, check_option)`, outermost first, for
    /// WITH CHECK OPTION enforcement (only WHERE-bearing levels appear).
    check_chain: Vec<(String, spg_sql::ast::Expr, u8)>,
}

/// Compose two view column maps: `a` maps outer→mid, `b` maps mid→base; the
/// result maps outer→base. An empty map is the identity.
fn compose_view_maps(a: &[(String, String)], b: &[(String, String)]) -> Vec<(String, String)> {
    if a.is_empty() {
        return b.to_vec();
    }
    if b.is_empty() {
        return a.to_vec();
    }
    let bm: alloc::collections::BTreeMap<&String, &String> =
        b.iter().map(|(k, v)| (k, v)).collect();
    a.iter()
        .map(|(outer, mid)| {
            let base = bm
                .get(mid)
                .map(|s| (*s).clone())
                .unwrap_or_else(|| mid.clone());
            (outer.clone(), base)
        })
        .collect()
}

/// v7.39 (round 267) — why a view is not auto-updatable. PG reports a
/// specific DETAIL per reason, and when several apply it names exactly
/// one: measured precedence on PG 18.4 is set-op > DISTINCT > GROUP BY
/// > WITH > LIMIT/OFFSET > not-a-single-table, which is the order the
/// checks below run in.
///
/// `Unsupported` is the honest odd one out: the shape may well be
/// auto-updatable in PG, but SPG's redirect cannot express it yet. It
/// must not borrow a PG DETAIL it does not mean.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ViewNotUpdatable {
    SetOp,
    Distinct,
    GroupBy,
    With,
    LimitOffset,
    NotSingleTable,
    Unsupported,
}

impl ViewNotUpdatable {
    /// PG's DETAIL line, verbatim from PG 18.4.
    fn detail(self) -> &'static str {
        match self {
            Self::SetOp => {
                "Views containing UNION, INTERSECT, or EXCEPT are not automatically updatable."
            }
            Self::Distinct => "Views containing DISTINCT are not automatically updatable.",
            Self::GroupBy => "Views containing GROUP BY are not automatically updatable.",
            Self::With => "Views containing WITH are not automatically updatable.",
            Self::LimitOffset => {
                "Views containing LIMIT or OFFSET are not automatically updatable."
            }
            Self::NotSingleTable => {
                "Views that do not select from a single table or view are not automatically \
                 updatable."
            }
            Self::Unsupported => "This view shape is not auto-updatable in SPG.",
        }
    }
}

/// The verb-dependent halves of PG's non-updatable-view error.
struct WriteVerb {
    /// "insert into" / "update" / "delete from", as it appears after
    /// "cannot " in the primary message.
    cannot: &'static str,
    /// "inserting into" / "updating" / "deleting from", for the HINT.
    gerund: &'static str,
    /// "INSERT" / "UPDATE" / "DELETE", for the trigger and rule names.
    keyword: &'static str,
}

const INSERT_VERB: WriteVerb = WriteVerb {
    cannot: "insert into",
    gerund: "inserting into",
    keyword: "INSERT",
};
const UPDATE_VERB: WriteVerb = WriteVerb {
    cannot: "update",
    gerund: "updating",
    keyword: "UPDATE",
};
const DELETE_VERB: WriteVerb = WriteVerb {
    cannot: "delete from",
    gerund: "deleting from",
    keyword: "DELETE",
};

/// Build PG's full "cannot <verb> view" error for a non-updatable view.
/// MERGE names itself in the HINT and offers only the trigger, not the
/// rule — measured on PG 18.4.
fn view_not_updatable_error(
    view_name: &str,
    verb: &WriteVerb,
    reason: ViewNotUpdatable,
    via_merge: bool,
) -> EngineError {
    let hint = if via_merge {
        alloc::format!(
            "To enable {} the view using MERGE, provide an INSTEAD OF {} trigger.",
            verb.gerund,
            verb.keyword,
        )
    } else {
        alloc::format!(
            "To enable {} the view, provide an INSTEAD OF {} trigger or an unconditional ON {} \
             DO INSTEAD rule.",
            verb.gerund,
            verb.keyword,
            verb.keyword,
        )
    };
    EngineError::Unsupported(alloc::format!(
        "cannot {} view \"{}\" DETAIL: {} HINT: {}",
        verb.cannot,
        view_name,
        reason.detail(),
        hint,
    ))
}

/// v7.39 (round 267) — the single auto-updatability judgement. The write
/// paths and `information_schema` both go through it, so the catalog
/// cannot advertise an updatability the engine does not honour (before
/// this round it advertised NO for every view while happily writing
/// through the simple ones).
pub(crate) fn view_is_auto_updatable(catalog: &spg_storage::Catalog, view_name: &str) -> bool {
    view_redirect_checked(catalog, view_name).is_ok()
}

/// v7.39 (round 268) — the view's columns that are plain base columns,
/// i.e. legal write targets. Computed (expression) columns are excluded:
/// PG keeps such a view updatable but reports is_updatable = NO for that
/// one column, and a write targeting it errors. Reading it off the same
/// redirect the write path uses keeps the catalog's per-column answer
/// and the engine's behaviour in step.
pub(crate) fn view_simple_column_names(
    catalog: &spg_storage::Catalog,
    view_name: &str,
) -> Vec<String> {
    let Ok(vr) = view_redirect_checked(catalog, view_name) else {
        return Vec::new();
    };
    if !vr.view_cols.is_empty() {
        // Filled only when the view has computed columns; the pairing
        // says which is which.
        return vr
            .view_cols
            .iter()
            .filter(|(_, base)| base.is_some())
            .map(|(n, _)| n.clone())
            .collect();
    }
    if !vr.col_map.is_empty() {
        return vr.col_map.iter().map(|(v, _)| v.clone()).collect();
    }
    // The identity shape keeps col_map empty as a fast path: every
    // column passes through from the base table under its own name.
    catalog
        .get(&vr.base)
        .map(|t| t.schema().columns.iter().map(|c| c.name.clone()).collect())
        .unwrap_or_default()
}

fn view_redirect_to_simple_base(
    catalog: &spg_storage::Catalog,
    view_name: &str,
) -> Option<ViewRedirect> {
    view_redirect_checked(catalog, view_name).ok()
}

fn view_redirect_checked(
    catalog: &spg_storage::Catalog,
    view_name: &str,
) -> Result<ViewRedirect, ViewNotUpdatable> {
    let view = catalog
        .views_all()
        .get(view_name)
        .ok_or(ViewNotUpdatable::Unsupported)?;
    let this_check = view.check_option;
    // v7.39 (round 133) — a column-rename list maps the view's column names back
    // to the primary's columns.
    let rename_cols = view.columns.clone();
    let stmt =
        spg_sql::parser::parse_statement(&view.body).map_err(|_| ViewNotUpdatable::Unsupported)?;
    let select = match stmt {
        spg_sql::ast::Statement::Select(s) => s,
        _ => return Err(ViewNotUpdatable::Unsupported),
    };
    // Simple-query shape. A WHERE is allowed, and so is ORDER BY — PG
    // auto-updates `SELECT a FROM t ORDER BY a` (measured on 18.4), and
    // ordering is meaningless to a write anyway. SPG rejected it until
    // round 267, which made an INSERT PG accepts fail here.
    //
    // The order of these checks is PG's reporting precedence, measured
    // by building views that break two rules at once.
    if !select.unions.is_empty() {
        return Err(ViewNotUpdatable::SetOp);
    }
    if select.distinct {
        return Err(ViewNotUpdatable::Distinct);
    }
    if select.group_by.is_some() || select.group_by_all || select.having.is_some() {
        return Err(ViewNotUpdatable::GroupBy);
    }
    if !select.ctes.is_empty() {
        return Err(ViewNotUpdatable::With);
    }
    if select.limit.is_some() || select.offset.is_some() {
        return Err(ViewNotUpdatable::LimitOffset);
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
    let primary_name = from.primary.name.clone();
    let is_leaf = catalog.get(&primary_name).is_some();
    // Build the view's output columns in order: each is either a simple
    // primary column (writable) or — leaf level only, v7.39 round 154 —
    // a computed expression (readable, not a write target; PG keeps the
    // view auto-updatable). The view-side name is the rename-list entry
    // when present, else the item alias, else the column's own name.
    // `*` projects the primary's columns in declaration order.
    let mut out_cols: Vec<(String, Option<String>, Option<spg_sql::ast::Expr>)> = Vec::new(); // (view-side name, base col, computed expr)
    for item in &select.items {
        match item {
            spg_sql::ast::SelectItem::Wildcard | spg_sql::ast::SelectItem::QualifiedWildcard(_) => {
                // Leaf: resolve the primary's output columns (a base
                // table's schema). Over a nested view the wildcard is the
                // identity pass-through (no per-column info needed) —
                // renamed-wildcard-over-nested-view bails at the rename
                // length check below, as before.
                if is_leaf {
                    let base = catalog
                        .get(&primary_name)
                        .ok_or(ViewNotUpdatable::Unsupported)?;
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
                    // v7.39 (round 154) — a computed column keeps the view
                    // auto-updatable ONLY for plain expressions at the leaf
                    // level: an aggregate (`SELECT max(v) …`) makes the
                    // whole view non-updatable in PG, and window / SRF /
                    // subquery shapes stay conservatively rejected too.
                    if !is_leaf
                        || crate::aggregate::contains_aggregate(other)
                        || expr_mentions_subquery_or_window(other)
                    {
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
            slot.0 = name;
        }
    }
    let computed: Vec<ComputedViewCol> = out_cols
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
    let identity = computed.is_empty() && all_simple.iter().all(|(v, b)| v.eq_ignore_ascii_case(b));
    let this_map: Vec<(String, String)> = if identity { Vec::new() } else { all_simple };
    let view_cols: Vec<(String, Option<String>)> = if computed.is_empty() {
        Vec::new()
    } else {
        out_cols
            .iter()
            .map(|(n, b, _)| (n.clone(), b.clone()))
            .collect()
    };
    let this_where = select.where_;

    // Leaf: the primary is a real base table.
    if catalog.get(&primary_name).is_some() {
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
        let inner = view_redirect_checked(catalog, &primary_name)?;
        let inner_map: alloc::collections::BTreeMap<String, String> =
            inner.col_map.iter().cloned().collect();
        let inner_cmap: alloc::collections::BTreeMap<String, spg_sql::ast::Expr> = inner
            .computed
            .iter()
            .map(|c| (c.name.clone(), c.def.clone()))
            .collect();
        // This view's WHERE references the inner view's columns; translate them
        // to base columns through the inner map (round 155 — a computed
        // reference substitutes its defining expression).
        let this_where_at_base = this_where.map(|mut w| {
            if !inner_map.is_empty() || !inner_cmap.is_empty() {
                rewrite_view_refs_to_base(&mut w, &inner_map, &inner_cmap, None);
            }
            w
        });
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
        // v7.39 (round 155) — compose over a computed inner view: each of
        // this level's (all-simple — expressions bailed above for a
        // non-leaf) columns resolves through the inner's columns. A
        // re-exported computed column keeps the inner's origin for error
        // attribution. A wildcard pass-through (empty out_cols) adopts
        // the inner's columns unchanged.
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

/// v7.39 (round 154) — shapes that make a view non-auto-updatable even
/// as a "computed column": subqueries and window functions (aggregates
/// are checked separately via `contains_aggregate`).
fn expr_mentions_subquery_or_window(e: &spg_sql::ast::Expr) -> bool {
    if crate::subquery::expr_has_subquery(e) {
        return true;
    }
    let mut found = false;
    let mut probe = e.clone();
    crate::expr_analysis::rewrite_nodes_mut(&mut probe, &mut |n| {
        if matches!(n, spg_sql::ast::Expr::WindowFunction { .. }) {
            found = true;
        }
        false
    });
    found
}

/// v7.39 (round 154) — PG's error for a write that targets a computed
/// (expression) view column; the view stays auto-updatable otherwise.
/// `verb` is "insert into" / "update" / "merge into" (PG varies it by
/// statement kind).
fn view_computed_col_write_err(verb: &str, col: &str, view: &str) -> EngineError {
    EngineError::Unsupported(alloc::format!(
        "cannot {verb} column \"{col}\" of view \"{view}\" \
         DETAIL: View columns that are not columns of their base relation are not updatable."
    ))
}

/// v7.39 (round 154) — the round-133 ref rewriter extended for computed
/// view columns: a simple column renames to its base column, a computed
/// column substitutes its defining expression. `target_alias` selects
/// the context: `Some(alias)` (MERGE) rewrites only bare / alias-
/// qualified refs — source-alias refs must survive — and stamps the
/// alias onto every rewritten ref (the combined-row context resolves
/// target columns through it); `None` (single-table UPDATE / DELETE /
/// INSERT context) rewrites every ref and leaves them bare.
fn rewrite_view_refs_to_base(
    expr: &mut spg_sql::ast::Expr,
    map: &alloc::collections::BTreeMap<String, String>,
    computed: &alloc::collections::BTreeMap<String, spg_sql::ast::Expr>,
    target_alias: Option<&str>,
) {
    use spg_sql::ast::Expr;
    crate::expr_analysis::rewrite_nodes_mut(expr, &mut |n| {
        if let Expr::Column(c) = n {
            let eligible = match target_alias {
                None => true,
                Some(a) => {
                    c.qualifier.is_none()
                        || c.qualifier
                            .as_deref()
                            .is_some_and(|q| q.eq_ignore_ascii_case(a))
                }
            };
            if eligible {
                if let Some(base) = map.get(&c.name) {
                    c.name = base.clone();
                    c.qualifier = target_alias.map(Into::into);
                } else if let Some(def) = computed.get(&c.name) {
                    let mut sub = def.clone();
                    if let Some(q) = target_alias {
                        crate::expr_analysis::rewrite_nodes_mut(&mut sub, &mut |m| {
                            if let Expr::Column(mc) = m {
                                if mc.qualifier.is_none() {
                                    mc.qualifier = Some(q.into());
                                }
                                return true;
                            }
                            false
                        });
                    }
                    *n = sub;
                }
            }
            return true;
        }
        false
    });
}

/// v7.39 (round 133) — rewrite an auto-updatable view's column references in a
/// write predicate / assignment to the base table's columns (the view rename
/// map is view-col → base-col). Bare and view-qualified refs both remap; the
/// qualifier is dropped since the base is a single table.
fn rewrite_view_col_refs(
    expr: &mut spg_sql::ast::Expr,
    map: &alloc::collections::BTreeMap<String, String>,
) {
    use spg_sql::ast::Expr;
    match expr {
        Expr::Column(c) => {
            if let Some(base) = map.get(&c.name) {
                c.name = base.clone();
                c.qualifier = None;
            }
        }
        Expr::Binary { lhs, rhs, .. } => {
            rewrite_view_col_refs(lhs, map);
            rewrite_view_col_refs(rhs, map);
        }
        Expr::Unary { expr, .. } | Expr::Cast { expr, .. } | Expr::IsNull { expr, .. } => {
            rewrite_view_col_refs(expr, map)
        }
        Expr::FunctionCall { args, .. } => {
            for a in args {
                rewrite_view_col_refs(a, map);
            }
        }
        Expr::Case {
            operand,
            branches,
            else_branch,
        } => {
            if let Some(o) = operand {
                rewrite_view_col_refs(o, map);
            }
            for (c, v) in branches {
                rewrite_view_col_refs(c, map);
                rewrite_view_col_refs(v, map);
            }
            if let Some(x) = else_branch {
                rewrite_view_col_refs(x, map);
            }
        }
        _ => {}
    }
}

/// v7.39 (round 134) — rewrite a RETURNING projection on a column-renamed view:
/// each item's column refs map from view columns to base columns, but the
/// OUTPUT name stays the view column (PG labels `RETURNING a` "a", not the base
/// "id"). A bare `*` expands to `base AS view` for every mapped column.
fn rewrite_view_returning_items(
    items: &[spg_sql::ast::SelectItem],
    col_map: &[(String, String)],
    computed: &[ComputedViewCol],
    view_cols: &[(String, Option<String>)],
) -> Vec<spg_sql::ast::SelectItem> {
    use spg_sql::ast::{Expr, SelectItem};
    let map: alloc::collections::BTreeMap<String, String> = col_map.iter().cloned().collect();
    let cmap: alloc::collections::BTreeMap<String, Expr> = computed
        .iter()
        .map(|c| (c.name.clone(), c.def.clone()))
        .collect();
    let mut out: Vec<SelectItem> = Vec::new();
    for it in items {
        match it {
            // `RETURNING *` / `v.*` → the view's columns (base value, view
            // name). v7.39 (round 154) — a computed column projects its
            // defining expression (evaluated on the post-write row, as PG);
            // `view_cols` carries the declaration order when one exists.
            SelectItem::Wildcard | SelectItem::QualifiedWildcard(_) => {
                if view_cols.is_empty() {
                    for (view_col, base_col) in col_map {
                        out.push(SelectItem::Expr {
                            expr: Expr::Column(spg_sql::ast::ColumnName {
                                token: spg_sql::ast::SrcToken::NONE,
                                qualifier: None,
                                name: base_col.clone(),
                            }),
                            alias: Some(view_col.clone()),
                        });
                    }
                } else {
                    for (view_col, base_col) in view_cols {
                        let expr = match base_col {
                            Some(b) => Expr::Column(spg_sql::ast::ColumnName {
                                token: spg_sql::ast::SrcToken::NONE,
                                qualifier: None,
                                name: b.clone(),
                            }),
                            None => cmap
                                .get(view_col)
                                .cloned()
                                .expect("view_cols and computed come from the same projection"),
                        };
                        out.push(SelectItem::Expr {
                            expr,
                            alias: Some(view_col.clone()),
                        });
                    }
                }
            }
            SelectItem::Expr { expr, alias } => {
                // Preserve the view column name as the output name before the
                // ref rewrite renames it to the base column.
                let out_alias = if alias.is_some() {
                    alias.clone()
                } else if let Expr::Column(c) = expr
                    && (map.contains_key(&c.name) || cmap.contains_key(&c.name))
                {
                    Some(c.name.clone())
                } else {
                    alias.clone()
                };
                let mut e = expr.clone();
                rewrite_view_refs_to_base(&mut e, &map, &cmap, None);
                out.push(SelectItem::Expr {
                    expr: e,
                    alias: out_alias,
                });
            }
        }
    }
    out
}

/// v7.39 (round 132/136) — a pending `WITH CHECK OPTION` to enforce on the base
/// rows a write through an auto-updatable view produces. `chain` is the per-view
/// `(name, qual_at_base, own_check_option)` list (outermost first) down the
/// nested-view stack; `written_opt` is the outermost (written) view's option.
#[derive(Clone)]
struct ViewCheck {
    written_opt: u8,
    chain: Vec<(String, spg_sql::ast::Expr, u8)>,
}

/// v7.38 (read01 P6.46) — AND two optional predicates (the view's WHERE and the
/// caller's WHERE) into one.
fn and_optional_predicates(
    a: Option<spg_sql::ast::Expr>,
    b: Option<spg_sql::ast::Expr>,
) -> Option<spg_sql::ast::Expr> {
    match (a, b) {
        (Some(x), Some(y)) => Some(spg_sql::ast::Expr::Binary {
            lhs: alloc::boxed::Box::new(x),
            op: spg_sql::ast::BinOp::And,
            rhs: alloc::boxed::Box::new(y),
        }),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None,
    }
}
use spg_storage::{ColumnSchema, DataType, Row, StorageError, Value};

use crate::eval::{EvalContext, EvalError};
use crate::{
    CancelToken, Engine, EngineError, QueryResult, any_column_changed, apply_fk_child_step,
    apply_on_conflict_assignments, build_projection, canonicalize_set_value, check_unsigned_range,
    coerce_value, enforce_check_constraints, enforce_enum_label, enforce_fk_inserts,
    enforce_not_null, enforce_unique_index_inserts, enforce_unique_updates,
    enforce_uniqueness_inserts, eval, eval_runtime_default_free, expr_has_subquery,
    literal_expr_to_value, literal_expr_to_value_in, lookup_row_position_by_keys,
    plan_fk_parent_deletions, plan_fk_parent_updates, resolve_column_default_free, triggers,
    try_index_seek_positions, try_pk_predicate,
};

/// Pre-borrow snapshots gathered by `prepare_insert_snapshots` for the
/// INSERT row loop, taken before the mutable catalog borrow opens.
struct InsertSnapshots {
    // 9.0.4 — the transaction's clock reading, taken once. A runtime
    // DEFAULT answers `now()` with the instant the statement started,
    // the way `now()` written in the statement does; reading the clock
    // per row stored a different timestamp on each row of one INSERT.
    clock: Option<i64>,
    before_insert_triggers: Vec<(spg_storage::FunctionDef, String, String)>,
    after_insert_triggers: Vec<(spg_storage::FunctionDef, String, String)>,
    trigger_session_cfg: Option<String>,
    enum_label_lookup: alloc::collections::BTreeMap<usize, Vec<String>>,
    set_variant_lookup: alloc::collections::BTreeMap<usize, Vec<String>>,
    seq_floors: alloc::collections::BTreeMap<usize, i64>,
}

impl Engine {
    /// v4.4 `UPDATE <table> SET col = expr [, ...] [WHERE cond]`.
    /// Filter pass uses the same WHERE eval as `exec_select`. Per
    /// matched row, evaluate each RHS expression against the *old*
    /// row, then call `Table::update_row` which rebuilds indices.
    /// Indexed columns are correctly reflected because rebuild
    /// happens after the cell rewrite.
    /// v7.39 (round 132/136) — enforce a view's `WITH CHECK OPTION` over the base
    /// rows a write produced. Each row must satisfy the qual of every checked
    /// view in the chain (only a definite TRUE passes — NULL / FALSE fail,
    /// mirroring row visibility). PG's cascade rule: the written view's qual is
    /// always checked; an underlying view's qual is checked iff the written view
    /// is CASCADED or that underlying view itself has a check option (and a
    /// CASCADED underlying re-arms the cascade for its own underlyings). The
    /// error names the specific failing view (SQLSTATE 44000 + failing-row
    /// DETAIL). Constant `2` = CASCADED, `1` = LOCAL, `0` = none.
    fn enforce_view_check(
        &self,
        check: &ViewCheck,
        rows: &[Vec<Value<'static>>],
        schema_cols: &[ColumnSchema],
        base_table: &str,
    ) -> Result<(), EngineError> {
        let ctx = self.ev_ctx(schema_cols, Some(base_table));
        let cancel = CancelToken::none();
        for vals in rows {
            let row = Row::new(vals.clone());
            let mut cascade = check.written_opt == 2;
            for (view_name, qual, opt) in &check.chain {
                if cascade || *opt != 0 {
                    let v = self.eval_expr_with_correlated(qual, &row, &ctx, cancel, None)?;
                    if !matches!(v, Value::Bool(true)) {
                        let failing = crate::constraints::format_failing_row(vals);
                        return Err(EngineError::Unsupported(alloc::format!(
                            "new row violates check option for view \"{view_name}\" \
                             DETAIL: Failing row contains ({failing})."
                        )));
                    }
                }
                if *opt == 2 {
                    cascade = true;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn exec_update_cancel(
        &mut self,
        stmt: &spg_sql::ast::UpdateStatement,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        let table = stmt.table.clone();
        self.bump_table_change(&table);
        let r = self
            .exec_update_cancel_inner(stmt, None, cancel)
            .map_err(|e| enrich_not_null(e, &table));
        // v7.38.16 — an UPDATE rewrites `rows`, which moves the positions
        // an expression index stores; storage retires it and only an
        // evaluator can refill it. Do that here, while the statement
        // still holds the relation, so the index does not quietly stop
        // being used after the table's first UPDATE.
        // (Next to readers the write refilled its own copy of the table.)
        if r.is_ok() && !self.world.is_shared() {
            crate::expr_index::refresh_named(self.active_catalog_mut(), &table)?;
        }
        // 7.38.1 S2.1 — an AUTOCOMMIT writer's tuple locks live only
        // as long as its statement (its implicit tx commits with it);
        // in-tx locks stay held until COMMIT/ROLLBACK releases them.
        self.release_autocommit_stmt_locks();
        r
    }

    /// v7.39 (round 533) — resolve the UNQUALIFIED assignment leaves that
    /// `UPDATE … FROM` could not classify at parse time.
    ///
    /// A name that is only the SOURCE's becomes the same correlated
    /// scalar subquery the parser builds for a qualified one. A name
    /// that is in BOTH is refused with PG's wording. A name that is only
    /// the target's, or neither, is left exactly as it was — so a
    /// statement with nothing to resolve is returned untouched and pays
    /// no clone.
    fn resolve_update_from_leaves(
        &self,
        stmt: &spg_sql::ast::UpdateStatement,
        target_cols: &[ColumnSchema],
    ) -> Result<Option<spg_sql::ast::UpdateStatement>, EngineError> {
        let Some(src) = stmt.from_sources.as_deref() else {
            return Ok(None);
        };
        // The source relations' columns, by the names they are known by.
        let mut source_cols: Vec<alloc::string::String> = Vec::new();
        for t in core::iter::once(&src.from.primary).chain(src.from.joins.iter().map(|j| &j.table))
        {
            if let Some(tbl) = self.active_catalog().get_written(&t.name, t.qualified) {
                for c in &tbl.schema().columns {
                    source_cols.push(c.name.clone());
                }
            }
        }
        if source_cols.is_empty() {
            return Ok(None);
        }
        let in_target = |n: &str| target_cols.iter().any(|c| c.name.eq_ignore_ascii_case(n));
        let in_source = |n: &str| source_cols.iter().any(|c| c.eq_ignore_ascii_case(n));
        let mut out = stmt.clone();
        let mut changed = false;
        for (_, expr) in &mut out.assignments {
            resolve_unqualified_source_leaf(
                expr,
                &in_target,
                &in_source,
                &src.from,
                src.sub_where.as_ref(),
                &mut changed,
            )?;
        }
        Ok(changed.then_some(out))
    }

    /// v7.39 (round 621) — a partition-parent UPDATE that touches the key
    /// column, done as PG does it: the row moves to the partition its new key
    /// belongs to. See the call site for the shape and the failure contract.
    fn exec_partition_key_update(
        &mut self,
        stmt: &spg_sql::ast::UpdateStatement,
        _key_cols: &[String],
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        use spg_sql::ast::{DeleteStatement, InsertStatement, Overriding, SelectItem};
        let parent = stmt.table.clone();
        let children = crate::partition::children_of_parent(self.active_catalog(), &parent);
        // Phase 1 — capture EVERY child's victims before reinserting any.
        // Interleaving the two was the first cut, and it double-moved rows: a
        // child processed later saw the rows an earlier child had just routed
        // into it, deleted them again, and RETURNING reported the row twice.
        let mut captured: Vec<(String, Vec<ColumnSchema>, Vec<Row<'static>>)> = Vec::new();
        let mut total: usize = 0;
        for child in children {
            let del = DeleteStatement {
                table_qualified: false,
                ctes: Vec::new(),
                table: child.clone(),
                only: false,
                alias: None,
                where_: stmt.where_.clone(),
                order_limit: None,
                returning: Some(alloc::vec![SelectItem::Wildcard]),
            };
            let (pre_cols, pre_rows) = match self.exec_delete_cancel(&del, cancel)? {
                QueryResult::Rows { columns, rows } => (columns, rows),
                _ => continue,
            };
            if pre_rows.is_empty() {
                continue;
            }
            total += pre_rows.len();
            captured.push((child, pre_cols, pre_rows));
        }
        // Phase 2 — post-images from the PRE-image (PG's rule: `SET v = v +
        // 100` reads the old v), then one reinsert through the parent's
        // routing. On any failure every child's pre-images go back first.
        let mut moved_rows: Vec<Row<'static>> = Vec::new();
        let mut columns_seen: Option<Vec<ColumnSchema>> = None;
        let mut all_pre: Vec<(String, Vec<String>, Vec<Vec<Expr>>)> = Vec::new();
        let mut all_post: Vec<Vec<Expr>> = Vec::new();
        let mut post_col_names: Vec<String> = Vec::new();
        let mut result = Ok(());
        'children: for (child, pre_cols, pre_rows) in &captured {
            let ctx = self.ev_ctx(pre_cols, Some(child));
            let mut corr_memo = crate::memoize::MemoizeCache::default();
            let mut pre_tuples: Vec<Vec<Expr>> = Vec::with_capacity(pre_rows.len());
            for row in pre_rows {
                let mut pre_t = Vec::with_capacity(pre_cols.len());
                let mut post_t = Vec::with_capacity(pre_cols.len());
                for (i, col) in pre_cols.iter().enumerate() {
                    let old = row.values.get(i).cloned().unwrap_or(Value::Null);
                    match crate::substitute::value_to_literal_expr_permissive(old.clone()) {
                        Ok(e) => pre_t.push(e),
                        Err(e) => {
                            result = Err(e);
                            pre_tuples.push(pre_t);
                            all_pre.push((
                                child.clone(),
                                pre_cols.iter().map(|c| c.name.clone()).collect(),
                                pre_tuples,
                            ));
                            break 'children;
                        }
                    }
                    let assigned = stmt
                        .assignments
                        .iter()
                        .find(|(c, _)| c.eq_ignore_ascii_case(&col.name));
                    let new_v = match assigned {
                        Some((_, expr)) => match self.eval_expr_with_correlated(
                            expr,
                            row,
                            &ctx,
                            cancel,
                            Some(&mut corr_memo),
                        ) {
                            Ok(v) => v,
                            Err(e) => {
                                result = Err(e);
                                pre_tuples.push(pre_t);
                                all_pre.push((
                                    child.clone(),
                                    pre_cols.iter().map(|c| c.name.clone()).collect(),
                                    pre_tuples,
                                ));
                                break 'children;
                            }
                        },
                        None => old,
                    };
                    match crate::substitute::value_to_literal_expr_permissive(new_v) {
                        Ok(e) => post_t.push(e),
                        Err(e) => {
                            result = Err(e);
                            pre_tuples.push(pre_t);
                            all_pre.push((
                                child.clone(),
                                pre_cols.iter().map(|c| c.name.clone()).collect(),
                                pre_tuples,
                            ));
                            break 'children;
                        }
                    }
                }
                if stmt.returning.is_some() {
                    let vals: Vec<Value<'static>> = post_t
                        .iter()
                        .map(|e| literal_expr_to_value(e.clone()).unwrap_or(Value::Null))
                        .collect();
                    moved_rows.push(Row::new(vals));
                }
                pre_tuples.push(pre_t);
                all_post.push(post_t);
            }
            if post_col_names.is_empty() {
                post_col_names = pre_cols.iter().map(|c| c.name.clone()).collect();
            }
            all_pre.push((
                child.clone(),
                pre_cols.iter().map(|c| c.name.clone()).collect(),
                pre_tuples,
            ));
            if columns_seen.is_none() {
                columns_seen = Some(pre_cols.clone());
            }
        }
        let outcome = match result {
            Ok(()) if !all_post.is_empty() => self
                .exec_insert(InsertStatement {
                    table_qualified: false,
                    ctes: Vec::new(),
                    table: parent.clone(),
                    alias: None,
                    columns: Some(post_col_names),
                    rows: all_post,
                    select_source: None,
                    on_conflict: None,
                    returning: None,
                    overriding: Overriding::None,
                    mysql_ignore: false,
                })
                .map(|_| ()),
            other => other,
        };
        if let Err(e) = outcome {
            for (child, names, tuples) in all_pre {
                if tuples.is_empty() {
                    continue;
                }
                let _ = self.exec_insert(InsertStatement {
                    table_qualified: false,
                    ctes: Vec::new(),
                    table: child,
                    alias: None,
                    columns: Some(names),
                    rows: tuples,
                    select_source: None,
                    on_conflict: None,
                    returning: None,
                    overriding: Overriding::None,
                    mysql_ignore: false,
                });
            }
            return Err(e);
        }
        if let (Some(ret), Some(cols)) = (&stmt.returning, columns_seen) {
            let ctx = self.ev_ctx(&cols, Some(&parent));
            let mut out_rows = Vec::with_capacity(moved_rows.len());
            let mut out_cols: Vec<ColumnSchema> = Vec::new();
            for row in &moved_rows {
                let mut vals = Vec::new();
                let mut names: Vec<ColumnSchema> = Vec::new();
                for item in ret {
                    match item {
                        SelectItem::Wildcard | SelectItem::QualifiedWildcard(_) => {
                            for (i, c) in cols.iter().enumerate() {
                                vals.push(row.values.get(i).cloned().unwrap_or(Value::Null));
                                names.push(c.clone());
                            }
                        }
                        SelectItem::Expr { expr, alias } => {
                            let v = eval::eval_expr(expr, row, &ctx).map_err(EngineError::Eval)?;
                            let name = match alias {
                                Some(a) => a.clone(),
                                None => crate::select::default_output_name(expr, false),
                            };
                            names.push(ColumnSchema::new(
                                name,
                                v.data_type().unwrap_or(spg_storage::DataType::Text),
                                true,
                            ));
                            vals.push(v);
                        }
                    }
                }
                if out_cols.is_empty() {
                    out_cols = names;
                }
                out_rows.push(Row::new(vals));
            }
            return Ok(QueryResult::Rows {
                columns: out_cols,
                rows: out_rows,
            });
        }
        Ok(QueryResult::CommandOk {
            affected: total,
            modified_catalog: false,
        })
    }

    /// 9.0.3 — one row through one list of row triggers.
    ///
    /// The `UPDATE OF (cols)` and `WHEN` filters, the firing, the notices
    /// a body raised and the SQL it embedded — the loop every DML path
    /// writes around `fire_row_trigger`. `Ok(None)` is a BEFORE trigger
    /// that returned NULL: the row is skipped.
    ///
    /// MERGE fired no row triggers at all for its UPDATE and DELETE
    /// actions; PostgreSQL 18.6 fires them, and an audit trigger is the
    /// ordinary reason a table has one.
    ///
    /// # Errors
    /// Whatever the trigger body raised, with its SQLSTATE.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn fire_row_trigger_list(
        &mut self,
        table_name: &str,
        schema_cols: &[ColumnSchema],
        list: &[(
            spg_storage::FunctionDef,
            Vec<alloc::string::String>,
            alloc::string::String,
            alloc::string::String,
        )],
        op: &str,
        is_after: bool,
        new_row: Option<Row<'static>>,
        old_row: Option<&Row<'static>>,
        trigger_session_cfg: Option<&str>,
        deferred: &mut Vec<triggers::DeferredEmbeddedStmt>,
        notices: &mut Vec<(crate::NoticeSeverity, alloc::string::String)>,
    ) -> Result<Option<Row<'static>>, EngineError> {
        let mut row = new_row;
        for (fd, filter, when, tgname) in list {
            if !filter.is_empty()
                && let (Some(new), Some(old)) = (row.as_ref(), old_row)
                && !any_column_changed(filter, schema_cols, old, new)
            {
                continue;
            }
            if !triggers::trigger_when_holds(when, row.as_ref(), old_row, schema_cols)? {
                continue;
            }
            let raise_sink = triggers::NoticeSink::default();
            let fired = triggers::fire_row_trigger(
                fd,
                row.clone(),
                old_row,
                table_name,
                schema_cols,
                &[],
                trigger_session_cfg,
                is_after,
                &triggers::TgMeta {
                    op,
                    name: tgname,
                    level: "ROW",
                },
                Some(&raise_sink),
            );
            notices.extend(raise_sink.into_inner());
            let (outcome, embedded) = fired.map_err(crate::triggers::trigger_error_to_engine)?;
            deferred.extend(embedded);
            match outcome {
                triggers::TriggerOutcome::Row(r) => row = Some(r),
                triggers::TriggerOutcome::Skip => return Ok(None),
            }
        }
        Ok(row)
    }

    /// 9.0.3 — every check an UPDATE makes between choosing its rows and
    /// writing them, in PostgreSQL's order: stored generated columns
    /// recomputed, outbound foreign keys, NOT NULL, CHECK, row security,
    /// a view's WITH CHECK OPTION, uniqueness, exclusion, and the
    /// inbound foreign-key actions on children.
    ///
    /// Its own method because MERGE's UPDATE action ran none of them:
    /// `MERGE … WHEN MATCHED THEN UPDATE SET v = -1` stored -1 through a
    /// `CHECK (v >= 0)` that PostgreSQL 18.6 refuses. One statement kind
    /// with its own copy of a pipeline is how that happened.
    ///
    /// Returns the rows paired with their pre-update values, which the
    /// caller needs for RETURNING and for the FK passes.
    ///
    /// # Errors
    /// Whichever check the rows break, in PostgreSQL's words.
    fn check_update_plan(
        &mut self,
        table_name: &str,
        qualified: bool,
        schema_cols: &[ColumnSchema],
        planned: &mut Vec<(usize, Vec<Value<'static>>)>,
        sess: &crate::eval::DmlSession,
        view_check: Option<&ViewCheck>,
    ) -> Result<Vec<(usize, Vec<Value<'static>>, Vec<Value<'static>>)>, EngineError> {
        // v7.37.7(sentori Epic 3 P1)— recompute stored generated
        // columns against each post-UPDATE candidate row, BEFORE
        // FK / CHECK / trigger passes so guards reason about the
        // computed value the same way they would for a literal cell.
        {
            let mut staged: Vec<Vec<Value<'static>>> = planned
                .iter()
                .map(|(_pos, new_vals)| new_vals.clone())
                .collect();
            apply_generated_stored_columns(schema_cols, &mut staged, self.sess().speaks_mysql)?;
            for ((_pos, new_vals), recomputed) in planned.iter_mut().zip(staged) {
                *new_vals = recomputed;
            }
        }
        // v7.6.6 — capture pre-update row values for the FK
        // enforcement passes below. `planned` carries new values
        // only; pair them with the old row.
        let (plan_with_old, self_fks) = {
            let table = self
                .active_catalog()
                .get_written(table_name, qualified)
                .ok_or_else(|| {
                    EngineError::Storage(StorageError::TableNotFound {
                        name: table_name.into(),
                    })
                })?;
            let with_old: Vec<(usize, Vec<Value<'static>>, Vec<Value<'static>>)> = planned
                .iter()
                .map(|(pos, new_vals)| (*pos, table.rows()[*pos].values.clone(), new_vals.clone()))
                .collect();
            (with_old, table.schema().foreign_keys.clone())
        };
        // v7.6.6 — Stage 2a: outbound FK check. For every row whose
        // local FK columns changed, the new value must exist in the
        // parent.
        // The post-update rows, once for every check below (each used to
        // copy them for itself).
        let new_rows: Vec<Vec<Value<'static>>> = planned
            .iter()
            .map(|(_pos, new_vals)| new_vals.clone())
            .collect();
        if !self_fks.is_empty() {
            // v7.39 (round 288) — a DEFERRED constraint is not checked
            // here; COMMIT (or SET CONSTRAINTS IMMEDIATE) runs it.
            let now = self.immediate_fks(&self_fks);
            for fk in &self_fks {
                let changed: Vec<Vec<Value<'static>>> = plan_with_old
                    .iter()
                    .filter(|(_, old, new)| {
                        fk.local_columns.iter().any(|&c| old.get(c) != new.get(c))
                    })
                    .map(|(_, _, new)| new.clone())
                    .collect();
                self.note_deferred_fk_rows(table_name, core::slice::from_ref(fk), &changed);
            }
            // 9.2.0 — each key checks only the rows whose key columns the
            // UPDATE changes, as the comment above always said and as
            // PostgreSQL 18 does: a row that broke a key added NOT VALID
            // could not have any other column updated.
            for fk in &now {
                let changed: Vec<Vec<Value<'static>>> = plan_with_old
                    .iter()
                    .filter(|(_, old, new)| {
                        fk.local_columns.iter().any(|&c| old.get(c) != new.get(c))
                    })
                    .map(|(_, _, new)| new.clone())
                    .collect();
                if changed.is_empty() {
                    continue;
                }
                let found = enforce_fk_inserts(
                    self.active_catalog(),
                    table_name,
                    core::slice::from_ref(fk),
                    &changed,
                    self.sess().speaks_mysql,
                    &self.check_snapshot(),
                )?;
                self.wait_for_versions(&found.waits.0)?;
                self.rely_on_fk_keys(found.relies_on)?;
            }
        }
        // v7.13.0 — CHECK constraint enforcement on UPDATE
        // (mailrs round-5 G3). Predicates evaluated against the
        // candidate post-UPDATE row; false rejects the UPDATE.
        {
            // v7.39 (read01 round 117) — NOT NULL on the post-update rows,
            // pre-write with PG's `DETAIL: Failing row contains (...)`. Before
            // CHECK, matching PG's ordering.
            enforce_not_null(self.active_catalog(), table_name, &new_rows)?;
            enforce_check_constraints(self.active_catalog(), table_name, &new_rows, Some(sess))?;
            // v7.39 (RLS) Phase 2 — UPDATE WITH CHECK on the post-update rows.
            let schema = self
                .active_catalog()
                .get_written(table_name, qualified)
                .map(spg_storage::Table::schema_shared);
            let cols: &[ColumnSchema] = schema.as_ref().map_or(&[], |s| &s.columns);
            self.rls_check_new_rows(table_name, spg_storage::PolicyCmd::Update, cols, &new_rows)?;
            // v7.39 (round 132) — WITH CHECK OPTION on the post-update rows.
            if let Some(check) = view_check {
                self.enforce_view_check(check, &new_rows, cols, table_name)?;
            }
        }
        // 8.0.3 — an UPDATE that moves a row onto a key another
        // transaction holds uncommitted waits for it, as an INSERT does.
        // Measured with two sessions, A inserting (2, 20) and holding,
        // B running `UPDATE uw SET k = 20 WHERE id = 1`:
        //   PG 18.6   B waits 1.1 s, then 23505; both rows survive
        //   SPG       B updates at once, A's COMMIT fails with 40001
        let mut changed_cols: hashbrown::HashSet<usize> = hashbrown::HashSet::new();
        for (_pos, old_vals, new_vals) in &plan_with_old {
            for (i, (o, n)) in old_vals.iter().zip(new_vals.iter()).enumerate() {
                if o != n {
                    changed_cols.insert(i);
                }
            }
        }
        self.wait_for_uncommitted_unique_keys(table_name, &new_rows, Some(&changed_cols))?;
        // v7.38 (read01 U1) — UNIQUE / PRIMARY KEY + unique-index
        // enforcement on UPDATE. The pre-image of each updated row is
        // excluded from the existing-key set (see enforce_unique_updates),
        // and only keys whose columns actually changed are scanned.
        {
            let deferred = self.uniques_deferred_now(table_name);
            enforce_unique_updates(
                self.active_catalog(),
                table_name,
                planned,
                &changed_cols,
                &deferred,
                self.sess().speaks_mysql,
                &self.check_snapshot(),
            )?;
            // v7.39 (round 210) — EXCLUDE constraints on the post-update rows;
            // each updated row's pre-image is excluded from the scan.
            let exclusions = self
                .active_catalog()
                .get_written(table_name, qualified)
                .map(|t| t.schema().exclusion_constraints.clone())
                .unwrap_or_default();
            crate::constraints::enforce_exclusion_updates(
                self.active_catalog(),
                table_name,
                &exclusions,
                planned,
                &self.check_snapshot(),
            )?;
        }
        // v7.6.6 — Stage 2b: inbound FK check. For every row that
        // changed value in a column that *some other table* uses as
        // a FK parent column, react per `on_update` action.
        let child_plan = match plan_fk_parent_updates(
            self.active_catalog(),
            table_name,
            &plan_with_old,
            &self.check_snapshot(),
        )? {
            crate::constraints::ChildPlan::Steps(steps, removes) => {
                self.remove_fk_keys(removes)?;
                steps
            }
            crate::constraints::ChildPlan::Wait(w) => return Err(self.waiting_for(&w.0)),
        };
        // Stage 3a — apply each child-side action.
        for step in &child_plan {
            apply_fk_child_step(self.active_catalog_mut(), step)?;
        }
        Ok(plan_with_old)
    }

    /// 9.1.1 — the floor below which a deleted row version is invisible to
    /// every reader that exists or can yet begin, for a statement about to
    /// append row versions. `0` (prune nothing) with in-place MVCC off,
    /// where a delete removes the row physically and no dead versions
    /// exist.
    ///
    /// Round 493 taught the versioned insert to drop a key's dead index
    /// entries while it already holds that key's posting list — and only
    /// INSERT ever published a floor for it to use. UPDATE and MERGE, which
    /// append a version on every row they touch, left it at 0, so a row
    /// updated over and over grew one index entry per version under the
    /// same key until autovacuum rebuilt the index. Measured on a
    /// one-row `UPDATE … WHERE id = $1` with autovacuum off: 4,868 tps in
    /// the first five seconds, 1,223 by the eighth, with 82,347 dead
    /// versions behind the key — every lookup walked them all.
    ///
    /// The floor is vacuum's own (`vacuum_oldest_active`), and it only
    /// rises over time, so a table that keeps an older value is merely
    /// more conservative.
    pub(crate) fn version_prune_horizon(&self) -> u64 {
        if self.mvcc_inplace() {
            self.vacuum_oldest_active()
        } else {
            0
        }
    }

    fn exec_update_cancel_inner(
        &mut self,
        stmt: &spg_sql::ast::UpdateStatement,
        view_check: Option<ViewCheck>,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        let mysql_dialect = self.sess().speaks_mysql;
        // v7.37.43-T4.4 — writable CTE outer body (UPDATE).
        if !stmt.ctes.is_empty() {
            return self.exec_update_with_ctes(stmt.clone(), cancel);
        }
        // v7.39 (RLS) Phase 2 — UPDATE USING visibility: AND the policy's USING
        // predicate into WHERE so a policy-subject session only updates rows it
        // can see (a hidden row is silently skipped). None for superuser / non-
        // RLS tables (no clone).
        let rls_upd;
        let stmt = match self.rls_write_using_predicate(&stmt.table, spg_storage::PolicyCmd::Update)
        {
            Some(pred) => {
                let mut s = stmt.clone();
                s.where_ = and_optional_predicates(s.where_.take(), Some(pred));
                rls_upd = s;
                &rls_upd
            }
            None => stmt,
        };
        // v7.39 (round 139/141) — DO INSTEAD NOTHING rules narrow the UPDATE.
        // Unconditional → AND a constant FALSE. Conditional (WHERE over NEW/OLD)
        // → AND `COALESCE(NOT(cond), TRUE)` with `NEW.col` rewritten to the SET
        // expression, so the predicate — evaluated against the pre-image row —
        // reproduces the rule's post-image test. RETURNING on a fully suppressed
        // statement is rejected as PG does.
        // v7.39 (round 333, V59) — the statement as the caller wrote it: a
        // conditional instead-command rule's action runs against THESE rows.
        let unnarrowed_upd = stmt;
        let rule_blocked_upd;
        let upd_block = if self.rule_blocks_statement(&stmt.table, "UPDATE") {
            if stmt.returning.is_some() {
                return Err(crate::rules::rule_returning_error("UPDATE", &stmt.table));
            }
            Some(spg_sql::ast::Expr::Literal(spg_sql::ast::Literal::Bool(
                false,
            )))
        } else {
            self.conditional_block_predicate(&stmt.table, "UPDATE", &stmt.assignments)?
        };
        let stmt = if let Some(pred) = upd_block {
            let mut s = stmt.clone();
            s.where_ = and_optional_predicates(s.where_.take(), Some(pred));
            rule_blocked_upd = s;
            &rule_blocked_upd
        } else {
            stmt
        };
        // v7.39 (round 140/142) — rule-command forms. DO INSTEAD <command>
        // replaces the UPDATE (original op never runs, tag `UPDATE 0`); DO ALSO
        // runs the real update first, then the commands. Both bind OLD + derived
        // NEW per matching row. The guard bounds a rule → update cycle.
        if !self.rule_rewrite_active {
            let instead_upd = self.instead_command_rules(&stmt.table, "UPDATE");
            // v7.39 (round 333, V59) — an UNCONDITIONAL instead-command rule
            // replaces the statement; a CONDITIONAL one only claims the rows
            // its WHERE holds for, and the rest still run the original (the
            // block predicate above has already removed them from it).
            let (uncond, cond): (Vec<_>, Vec<_>) = instead_upd
                .into_iter()
                .partition(|r| r.when_condition.is_empty());
            if !uncond.is_empty() {
                let mut all = uncond;
                all.extend(cond);
                return self.exec_update_instead_command(unnarrowed_upd, all, cancel);
            }
            if !cond.is_empty() {
                // The actions must see the rows the CALLER asked for, not the
                // narrowed set — those are exactly the rows they replace.
                self.run_update_instead_actions(unnarrowed_upd, &cond, cancel)?;
            }
            let also_upd = self.also_rules(&stmt.table, "UPDATE");
            if !also_upd.is_empty() {
                return self.exec_update_with_also(stmt, also_upd, view_check, cancel);
            }
        }
        // v7.39 (round 137, Phase 2) — INSTEAD OF UPDATE trigger on the target
        // view fires per matching view row instead of the auto-updatable
        // redirect. Takes precedence.
        let iof_upd = self.snapshot_row_triggers(&stmt.table, "UPDATE", "INSTEAD OF");
        if !iof_upd.is_empty() {
            return self.exec_update_view_instead_of(stmt, iof_upd, cancel);
        }
        // v7.37.19 (19.13) — auto-updatable view redirect. v7.38 (P6.46) — a
        // view WHERE is AND-ed onto the caller's so only rows visible through
        // the view are updated.
        // v7.39 (round 267) — the view exists but is not auto-updatable.
        // Without this the write fell through to the base-table lookup and
        // reported `relation "<view>" does not exist`, which is not merely
        // the wrong wording — it denies the existence of an object the
        // catalog plainly has.
        if let Err(reason) = view_redirect_checked(self.active_catalog(), &stmt.table) {
            if self.active_catalog().has_view(&stmt.table) {
                return Err(view_not_updatable_error(
                    &stmt.table,
                    &UPDATE_VERB,
                    reason,
                    false,
                ));
            }
        }
        if let Some(vr) = view_redirect_to_simple_base(self.active_catalog(), &stmt.table) {
            let ViewRedirect {
                base,
                where_at_base,
                col_map,
                computed,
                view_cols,
                check_chain,
            } = vr;
            // v7.39 (round 154) — a computed view column is never a write
            // target (PG: the view stays updatable, the column doesn't).
            for (target, _) in &stmt.assignments {
                if let Some(cc) = computed.iter().find(|c| c.name == *target) {
                    return Err(view_computed_col_write_err(
                        "update",
                        &cc.origin_col,
                        &cc.origin_view,
                    ));
                }
            }
            // v7.39 (round 132/136) — WITH CHECK OPTION: the updated row must
            // still satisfy the view chain's quals. The written (outermost)
            // view's own option drives the cascade.
            let written_opt = self
                .active_catalog()
                .views_all()
                .get(&stmt.table)
                .map_or(0, |v| v.check_option);
            // v7.39 (round 152) — a lower view carrying its OWN check
            // option enforces even when the written view has none (PG,
            // r152 probe P6; enforce_view_check already walks the chain
            // that way — the gate here just failed to arm it).
            let check = if written_opt != 0 || check_chain.iter().any(|(_, _, o)| *o != 0) {
                Some(ViewCheck {
                    written_opt,
                    chain: check_chain,
                })
            } else {
                None
            };
            let mut rewritten = stmt.clone();
            // v7.39 (round 133) — a column-renamed view: rewrite SET targets and
            // WHERE / assignment expressions from view columns to base columns
            // before AND-ing the (base-column) view WHERE. Round 154 — a
            // computed column READ substitutes its defining expression.
            if !col_map.is_empty() || !computed.is_empty() {
                let map: alloc::collections::BTreeMap<String, String> =
                    col_map.iter().cloned().collect();
                let cmap: alloc::collections::BTreeMap<String, Expr> = computed
                    .iter()
                    .map(|c| (c.name.clone(), c.def.clone()))
                    .collect();
                for (target, e) in &mut rewritten.assignments {
                    if let Some(b) = map.get(target) {
                        *target = b.clone();
                    }
                    rewrite_view_refs_to_base(e, &map, &cmap, None);
                }
                if let Some(w) = &mut rewritten.where_ {
                    rewrite_view_refs_to_base(w, &map, &cmap, None);
                }
                // v7.39 (round 134) — rewrite RETURNING view cols → base cols.
                if let Some(ret) = &rewritten.returning {
                    rewritten.returning = Some(rewrite_view_returning_items(
                        ret, &col_map, &computed, &view_cols,
                    ));
                }
            }
            rewritten.table = base;
            rewritten.where_ = and_optional_predicates(where_at_base, rewritten.where_);
            return self.exec_update_cancel_inner(&rewritten, check, cancel);
        }
        // v7.37 D.47 (partial) — UPDATE on a partition parent fans out to every
        // child (the parent holds no rows of its own, so a parent-targeted UPDATE
        // would otherwise affect nothing). An UPDATE whose SET list touches the
        // partition-key column may move a row across a partition boundary, which
        // needs row movement (delete-from-source + reinsert-through-routing) — a
        // focused follow-up. Until then, reject a key-touching parent UPDATE
        // honestly rather than fan it out in place and leave a row in the wrong
        // partition (silent-wrong). A non-key UPDATE is always safe to fan out.
        // v7.39 (round 646) — an INHERITANCE parent fans out to its
        // children AND to itself; see the DELETE twin for why `only` is
        // what makes the parent expressible without recursing. There is
        // no partition key here, so the row-movement branch below cannot
        // apply: nothing moves between an inheritance parent and a child.
        // The extra test lives INSIDE the branch, not beside it. Round
        // 646 first wrote `let inherit_fanout = …` at the top of this
        // function — one statement, evaluated on every UPDATE and DELETE
        // — and `SELECT count(*) FROM d WHERE g BETWEEN 10 AND 20` went
        // 5.9 ms to 97 ms, reproduced outside the panel. Nothing about
        // that query comes near here. Rounds 641, 643 and 644 met the
        // same wall from their own directions; what a function's BODY
        // holds is a codegen decision, and the cold side of a branch is
        // not the body.
        if !stmt.only
            && (crate::partition::is_partition_parent(self.active_catalog(), &stmt.table)
                || crate::partition::has_inheritance_children(self.active_catalog(), &stmt.table))
        {
            let inherit_fanout =
                !crate::partition::is_partition_parent(self.active_catalog(), &stmt.table);
            let key_cols: Vec<String> = {
                let parent = self
                    .active_catalog()
                    .get_written(&stmt.table, stmt.table_qualified)
                    .ok_or_else(|| {
                        EngineError::Storage(StorageError::TableNotFound {
                            name: stmt.table.clone(),
                        })
                    })?;
                match &parent.schema().partition_role {
                    Some(spg_storage::PartitionRole::Parent {
                        key_column_positions,
                        ..
                    }) => key_column_positions
                        .iter()
                        .filter_map(|&p| parent.schema().columns.get(p).map(|c| c.name.clone()))
                        .collect(),
                    _ => Vec::new(),
                }
            };
            let touches_key = stmt
                .assignments
                .iter()
                .any(|(col, _)| key_cols.iter().any(|k| k.eq_ignore_ascii_case(col)));
            if touches_key {
                // v7.39 (round 621) — row movement. A key-touching parent
                // UPDATE used to be refused (the honest stand-in: fanning it
                // out in place leaves a row in the wrong partition, which is
                // silent-wrong). PG moves the row, so an ordinary
                // `UPDATE pm SET v = 120` — measured: the row lands in the
                // partition its new key belongs to, and a key no partition
                // takes raises `no partition of relation … found for row`.
                //
                // Implemented as capture + reinsert, through machinery that
                // already exists: each child's victims are taken with
                // `DELETE … RETURNING *` (one statement, so the pre-image and
                // the removal cannot disagree), the SET list is evaluated
                // against the PRE-image (PG's rule — `SET v = v + 100` reads
                // the old v), and the post-images go back through the
                // parent's own INSERT routing, which places each row or
                // raises PG's error. If that insert fails, the pre-images are
                // put back into the child they came from before the error
                // propagates, so a failed statement does not eat rows.
                return self.exec_partition_key_update(stmt, &key_cols, cancel);
            }
            let mut children =
                crate::partition::children_of_parent(self.active_catalog(), &stmt.table);
            if inherit_fanout {
                children.push(stmt.table.clone());
            }
            let mut total_affected = 0usize;
            let mut ret_columns: Option<Vec<ColumnSchema>> = None;
            let mut ret_rows: Vec<Row<'static>> = Vec::new();
            for child in children {
                let mut child_stmt = stmt.clone();
                // The parent's own term carries ONLY, which is what
                // stops the recursive call re-entering this fan-out.
                child_stmt.only = child == stmt.table;
                child_stmt.table = child;
                match self.exec_update_cancel(&child_stmt, cancel)? {
                    QueryResult::CommandOk { affected, .. } => total_affected += affected,
                    QueryResult::Rows { columns, rows } => {
                        total_affected += rows.len();
                        ret_columns = Some(columns);
                        ret_rows.extend(rows);
                    }
                }
            }
            return Ok(match ret_columns {
                Some(columns) => QueryResult::Rows {
                    columns,
                    rows: ret_rows,
                },
                None => QueryResult::CommandOk {
                    affected: total_affected,
                    modified_catalog: true,
                },
            });
        }
        // v7.12.5 — snapshot BEFORE/AFTER UPDATE row triggers + the
        // session FTS config before the table mut-borrow opens (the
        // INSERT path uses the same pattern). Empty vecs are the
        // common "no triggers on this table" fast path.
        // v7.13.0 — UPDATE triggers carry an optional `UPDATE OF
        // cols` filter. The filter is paired with each function so
        // the per-row fire loop can skip when no listed column
        // actually differs between OLD and NEW.
        let before_update_triggers = self.snapshot_update_row_triggers(&stmt.table, "BEFORE");
        let after_update_triggers = self.snapshot_update_row_triggers(&stmt.table, "AFTER");
        let trigger_session_cfg: Option<String> = self
            .sess()
            .session_params
            .get("default_text_search_config")
            .cloned();
        // v5.2.3: if the WHERE is a PK equality and matches a cold-
        // tier row, promote it back to the hot tier *before* the
        // hot-row walk. The promote pushes the row to the end of
        // `table.rows`, where the upcoming SET-evaluation loop will
        // pick it up and apply the assignments. Lookups for the key
        // never observe a gap because `promote_cold_row` inserts the
        // hot row before retiring the cold locator.
        // 9.2.0 — only a table that has cold rows: the promote finds
        // nothing in any other, and asking cost the table's mutable
        // borrow (a copy of it when shared, and a write a statement next
        // to readers may not make).
        let has_cold_rows = self
            .active_catalog()
            .get_written(&stmt.table, stmt.table_qualified)
            .is_some_and(spg_storage::Table::has_cold_rows_fast);
        if has_cold_rows && let Some(w) = &stmt.where_ {
            let schema_cols = self
                .active_catalog()
                .get_written(&stmt.table, stmt.table_qualified)
                .ok_or_else(|| {
                    EngineError::Storage(StorageError::TableNotFound {
                        name: stmt.table.clone(),
                    })
                })?
                .schema()
                .columns
                .clone();
            if let Some((col_pos, key)) = try_pk_predicate(
                w,
                &schema_cols,
                stmt.table.as_str(),
                self.sess().speaks_mysql,
                // v7.38.18 (S2) — this table's database collation.
                self.active_catalog()
                    .get_written(stmt.table.as_str(), stmt.table_qualified)
                    .map_or("C", spg_storage::Table::db_collation),
            ) && let Some(idx_name) = self
                .active_catalog()
                .get_written(&stmt.table, stmt.table_qualified)
                .and_then(|t| t.index_on(col_pos).map(|i| i.name.clone()))
            {
                // Promote may be a no-op (key is hot-only or absent);
                // we don't care about the return value here — the
                // subsequent hot walk will either match or not.
                let _ = self
                    .active_catalog_mut()
                    .promote_cold_row(&stmt.table, &idx_name, &key);
            } else {
                // v7.36 (cold-tier coverage) — UPDATE with a non-PK
                // WHERE on a cold-bearing table previously missed
                // cold-tier matching rows because the candidate walk
                // only iterates `(0..table.row_count())` (hot). Walk
                // each cold row, eval WHERE against it, and promote
                // every match to the hot tier so the regular SET
                // loop below picks it up. Costs one segment-page
                // read + decode per cold row scanned — bounded by
                // the table's cold-row count.
                let pre_promote_keys: Vec<spg_storage::IndexKey> = {
                    let mut keys = Vec::new();
                    // v7.39 (round 456) — `has_cold_rows_fast()` first.
                    //
                    // A profile of a range-predicated DELETE put 57.8% of
                    // self-time in `count_cold_locators`, which walks every
                    // (key, locator) pair of every BTree index — O(table) —
                    // to answer a question that is only ever asked as
                    // "> 0". That is the whole of this shape's cost scaling
                    // with table size: a one-row range DELETE costs 0.024 ms
                    // at 10k rows and 1.220 ms at 200k, while the same
                    // delete by equality (which never reaches here) stays at
                    // 0.006 ms.
                    //
                    // `has_cold_rows_fast` is the O(1) predicate v7.36 added
                    // for exactly this, and its own doc comment says the
                    // O(N) walk is "unsuitable per join stage". It is
                    // conservative — true when the cached count is stale —
                    // so it short-circuits rather than replaces: the exact
                    // walk still runs whenever cold rows might exist, and
                    // the answer is unchanged.
                    if let Some(t) = self
                        .active_catalog()
                        .get_written(&stmt.table, stmt.table_qualified)
                        && t.has_cold_rows_fast()
                        && t.count_cold_locators() > 0
                    {
                        // v7.39 (round 524) — the cold-row scan evaluates the
                        // same predicate as the hot path and must read the
                        // same session.
                        let cold_sess = self.dml_session();
                        let ctx = eval::EvalContext::new(
                            &schema_cols,
                            Some(stmt.alias.as_deref().unwrap_or(stmt.table.as_str())),
                        )
                        .with_session(&cold_sess);
                        for (key, row) in
                            crate::constraints::iter_cold_rows_with_pk_key(self.active_catalog(), t)
                        {
                            let cond = eval::eval_expr(w, &row, &ctx).map_err(EngineError::Eval)?;
                            if crate::eval::predicate_is_true(&cond, "WHERE", ctx.mysql_dialect)? {
                                keys.push(key);
                            }
                        }
                    }
                    keys
                };
                if !pre_promote_keys.is_empty()
                    && let Some(idx_name) = self
                        .active_catalog()
                        .get_written(&stmt.table, stmt.table_qualified)
                        .and_then(crate::constraints::pk_btree_index_name)
                {
                    for key in pre_promote_keys {
                        let _ = self.active_catalog_mut().promote_cold_row(
                            &stmt.table,
                            &idx_name,
                            &key,
                        );
                    }
                }
            }
        }

        // v7.12.1 — cache session FTS config before the table
        // mut-borrow (same reason as exec_delete).
        let ts_cfg: Option<String> = self
            .session_param("default_text_search_config")
            .map(String::from);
        // v7.17.0 Phase 2.1 — snapshot the clock pointer before
        // we hold the catalog mutably so ON UPDATE runtime
        // overrides see the engine wall clock.
        let clock_for_on_update = self.default_now_micros();
        // v7.31 (mailrs round-28) — the candidate-gathering phase
        // below is READ-ONLY (it builds `planned`; the mutation
        // happens after `let _ = table`). Borrow the catalog
        // SHARED here so a correlated scalar subquery in SET / WHERE
        // can re-enter the engine read path (`eval_expr_with_correlated`
        // also takes `&self`) with the target row as its outer
        // context. The apply phase re-acquires `active_catalog_mut()`.
        let table = self
            .active_catalog()
            .get_written(&stmt.table, stmt.table_qualified)
            .ok_or_else(|| {
                EngineError::Storage(StorageError::TableNotFound {
                    name: stmt.table.clone(),
                })
            })?;
        let schema = table.schema_shared();
        let schema_cols: &[ColumnSchema] = &schema.columns;
        // v7.39 (round 533) — finish the `UPDATE … FROM` lowering the
        // parser could only start. It classifies a QUALIFIED leaf and
        // leaves everything else in the target's scope, because deciding
        // an unqualified name needs both column lists:
        //
        //   UPDATE a SET v = v + d FROM b WHERE a.id = b.id
        //   PG18  110, 20      SPG  column "d" does not exist
        //
        // And where the name is in BOTH, PG refuses it while SPG quietly
        // took the target's:
        //
        //   UPDATE a SET v = shared FROM b …
        //   PG18  ERROR: column reference "shared" is ambiguous
        //   SPG   wrote the target's own value
        //
        // Before `targets` below, which borrows the assignments.
        let resolved = self.resolve_update_from_leaves(stmt, schema_cols)?;
        let stmt = resolved.as_ref().unwrap_or(stmt);
        let table = self
            .active_catalog()
            .get_written(&stmt.table, stmt.table_qualified)
            .ok_or_else(|| {
                EngineError::Storage(StorageError::TableNotFound {
                    name: stmt.table.clone(),
                })
            })?;
        // Resolve each SET target to a column position once, validate
        // up front so a typo'd column doesn't leave a partial mutation
        // behind.
        let mut targets: Vec<(usize, &Expr)> = Vec::with_capacity(stmt.assignments.len());
        for (col, expr) in &stmt.assignments {
            let pos = schema_cols
                .iter()
                .position(|c| c.name == *col)
                .ok_or_else(|| {
                    EngineError::Eval(EvalError::ColumnNotFound {
                        token: spg_sql::ast::SrcToken::NONE,
                        name: col.clone(),
                    })
                })?;
            targets.push((pos, expr));
        }
        // v7.17.0 Phase 2.1 — for every column with an
        // `ON UPDATE CURRENT_TIMESTAMP` binding that the caller
        // did NOT explicitly set, schedule an automatic override.
        // Reuses `eval_runtime_default_free` so the same
        // canonical runtime-expression whitelist (now /
        // current_timestamp / current_date / …) governs both
        // DEFAULT and ON UPDATE.
        let mut on_update_overrides: Vec<(usize, String)> = Vec::new();
        for (i, col) in schema_cols.iter().enumerate() {
            if targets.iter().any(|(p, _)| *p == i) {
                continue;
            }
            if let Some(src) = &col.on_update_runtime {
                on_update_overrides.push((i, src.clone()));
            }
        }
        // v7.39 (read01 round 54) — carry the catalog. Without it an
        // `m = 'happy'::mood` (or ::regclass / composite / domain) in an
        // UPDATE / DELETE WHERE failed outright with "unsupported cast target
        // `::mood`" — the same SELECT worked. The clone shares the tables
        // (Arc bumps) and sidesteps the &mut self borrow; it is dropped
        // before the write, which would otherwise copy the shared table.
        let cat_for_ctx = self.active_catalog().clone();
        // v7.39 (round 512) — `UPDATE … WHERE ctid …`, the same hook the
        // DELETE path takes: the value is the candidate's own position, and
        // the column joins the schema only when the predicate names it.
        let wants_ctid = stmt
            .where_
            .as_ref()
            .is_some_and(crate::select::expr_references_ctid);
        let with_ctid: Vec<ColumnSchema>;
        let schema_cols: &[ColumnSchema] = if wants_ctid {
            with_ctid = schema_cols
                .iter()
                .cloned()
                .chain([ColumnSchema::new(
                    alloc::string::String::from(crate::select::CTID_COLUMN),
                    spg_storage::DataType::Text,
                    false,
                )])
                .collect();
            &with_ctid
        } else {
            schema_cols
        };
        // v7.39 (round 533) — finish the `UPDATE … FROM` lowering the
        // parser could only start. It classifies a QUALIFIED leaf and
        // leaves everything else in the target's scope, because deciding
        // an unqualified name needs both column lists:
        //
        //   UPDATE a SET v = v + d FROM b WHERE a.id = b.id
        //   PG18  110, 20      SPG  column "d" does not exist
        //
        // And where the name is in BOTH, PG refuses it while SPG quietly
        // took the target's:
        //
        //   UPDATE a SET v = shared FROM b …
        //   PG18  ERROR: column reference "shared" is ambiguous
        //   SPG   wrote the target's own value
        // v7.39 (round 524) — with the SESSION. This context was bare, so
        // every expression in an UPDATE's SET and WHERE was evaluated by
        // an engine that knew nothing about the connection:
        //
        //   SELECT current_user                        -> unmei
        //   UPDATE w SET a = current_user              -> writes `admin`
        //   UPDATE w SET b = current_setting('app…')   -> writes empty
        //   UPDATE w SET … WHERE current_setting(…)=x  -> matches nothing
        //
        // The last one is the worst: an update gated on a request-context
        // GUC — the shape RLS policies and multi-tenant code are written
        // in — silently updated zero rows. Nothing errored in any of them.
        //
        // Cloned rather than borrowed because the row loop below needs
        // `self` mutably; a session bag is small and this is once per
        // statement.
        let sess = self.dml_session();
        let ctx = EvalContext::new(
            schema_cols,
            Some(stmt.alias.as_deref().unwrap_or(stmt.table.as_str())),
        )
        .with_default_text_search_config(ts_cfg.as_deref())
        .with_catalog(&cat_for_ctx)
        .with_session(&sess);
        // Walk candidate rows, evaluate WHERE then SET
        // expressions. We gather (position, new_values) tuples
        // first and apply them afterwards so the WHERE/RHS
        // evaluation reads the original row state — matches PG
        // semantics (UPDATE doesn't see its own writes).
        //
        // v7.20 P4 — index seek: a single-column equality WHERE
        // on an indexed column narrows the walk from
        // O(table.rows()) to O(matches). The full WHERE still
        // re-evaluates per candidate (the seek may be an
        // over-approximation under AND-composites), so semantics
        // are unchanged. profile: the bench's `UPDATE … WHERE
        // id = $1` on a 5 000-row table was a ~1.3 ms full scan
        // per statement; with the seek it's ~2 µs.
        // v7.39 (round 490) — taken BEFORE the seek: the seek now drops
        // versions this snapshot cannot see, and the loop below skips on
        // exactly the same test, so the two must agree.
        let scan_snapshot = self.current_snapshot();
        let seek_positions: Option<Vec<usize>> = stmt.where_.as_ref().and_then(|w| {
            try_index_seek_positions(
                w,
                schema_cols,
                table,
                stmt.table.as_str(),
                &scan_snapshot,
                self.sess().speaks_mysql,
            )
        });
        let mut planned: Vec<(usize, Vec<Value<'static>>)> = Vec::new();
        let candidate_positions: Vec<usize> = match &seek_positions {
            Some(list) => list.clone(),
            None => {
                // v7.39 (round 455) — a mutation that finds no usable index
                // walks the table, and PG counts those tuples: its
                // `pg_stat_user_tables.seq_tup_read` covers DML, not just
                // SELECT. SPG only reported from `scan_visible`, which the
                // mutation paths do not use, so an UPDATE or DELETE that
                // scanned every row reported reading none — measured in
                // round 454 with a deliberately unindexed predicate over
                // 50k rows, which came back 0.
                //
                // Silently-wrong monitoring for any write workload, and the
                // instrument the round-452 investigation needs to tell a
                // range mutation's seek from a scan.
                table.note_seq_scan();
                (0..table.row_count()).collect()
            }
        };
        // v7.37.16 (gate-on inventory) — MVCC visibility gate for the
        // UPDATE target scan. Without it, a tombstoned old version
        // matched the WHERE again and entered `planned` alongside its
        // live successor — the whole gate-on UPDATE e2e fail cluster
        // (double-apply → spurious UNIQUE violations, double triggers,
        // doubled affected counts / redo). A no-op under the default
        // gate-off: every hot row is visible.
        for (loop_n, &i) in candidate_positions.iter().enumerate() {
            // v4.5: cooperative cancel checkpoint every 256 rows so
            // a runaway UPDATE without WHERE doesn't drag past the
            // server's query-timeout watchdog.
            if loop_n.is_multiple_of(256) {
                cancel.check()?;
            }
            if !table.is_row_visible(i, &scan_snapshot) {
                continue;
            }
            let Some(row) = table.rows().get(i) else {
                continue;
            };
            // The extended row is for the PREDICATE only. The SET
            // expressions and the new-row construction below build a row of
            // the table's own arity, and handing them a row with an extra
            // column made an `UPDATE … WHERE ctid = …` die on "row arity
            // mismatch: expected 1 columns, got 2".
            let with_ctid;
            let where_row = if wants_ctid {
                let mut vals = row.values.clone();
                vals.push(Value::Tid(0, i as u32 + 1));
                with_ctid = spg_storage::Row::new(vals);
                &with_ctid
            } else {
                row
            };
            if let Some(w) = &stmt.where_ {
                // v7.31 (round-28) — correlated subqueries in the
                // UPDATE WHERE bind to the candidate row, like the
                // SELECT path; plain predicates keep the cheap
                // interpreter.
                let cond = if expr_has_subquery(w) {
                    self.eval_expr_with_correlated(w, where_row, &ctx, cancel, None)?
                } else {
                    eval::eval_expr(w, where_row, &ctx)?
                };
                if !crate::eval::predicate_is_true(&cond, "WHERE", ctx.mysql_dialect)? {
                    continue;
                }
            }
            let mut new_vals = row.values.clone();
            for (pos, expr) in &targets {
                // `SET col = DEFAULT` — the parser's marker call;
                // resolve the column's declared default here.
                if matches!(expr, Expr::FunctionCall { name, args, ..}
                    if name == "__column_default" && args.is_empty())
                {
                    let v = resolve_column_default_free(
                        &schema_cols[*pos],
                        self.default_now_micros(),
                        Some(&sess),
                    )?;
                    new_vals[*pos] = v;
                    continue;
                }
                // v7.31 (round-28) — correlated scalar subquery in
                // SET (`SET c = (SELECT … WHERE x = target.col)`)
                // binds the target row as its outer context. The
                // non-correlated case was materialised up front by
                // resolve_expr_subqueries at the UPDATE entry.
                let v = if expr_has_subquery(expr) {
                    self.eval_expr_with_correlated(expr, row, &ctx, cancel, None)?
                } else {
                    eval::eval_expr(expr, row, &ctx)?
                };
                let v = crate::conversions::normalize_composite_for_column(
                    v,
                    &schema_cols[*pos],
                    Some(&cat_for_ctx),
                )?;
                // v7.39 (round 524) — an UPDATE assigns under the same
                // session rules an INSERT does: an ambiguous date is read
                // in the session's order, and a naive value bound for a
                // timestamptz column is a wall-clock reading in the
                // session zone. Round 523 gave INSERT both and left this
                // path measuring the same way it always had.
                let sc = crate::eval::SessionCoercion::from_ctx(&ctx);
                let col = &schema_cols[*pos];
                let v = crate::eval::session_read_temporal_text(v, col.ty, sc.as_ref());
                let coerced = coerce_value(v, col.ty, &col.name, *pos)?;
                let src_instant = source_names_an_instant(
                    expr,
                    ctx.columns,
                    Some(&cat_for_ctx),
                    sc.as_ref().map_or(crate::eval::DateOrder::Mdy, |c| c.order),
                );
                let coerced = localize_assignment_to_tstz(coerced, col, src_instant, sc.as_ref());
                let coerced = naive_assignment_from_tstz(coerced, col, src_instant, sc.as_ref());
                let coerced = crate::conversions::truncate_to_column_fsp(coerced, col);
                let coerced = crate::conversions::round_to_column_float_md(coerced, col)?;
                check_unsigned_range(&coerced, col, *pos)?;
                new_vals[*pos] = coerced;
            }
            // v7.17.0 Phase 2.1 — apply ON UPDATE overrides for
            // any column the SET clause didn't touch.
            for (pos, src) in &on_update_overrides {
                let v = eval_runtime_default_free(
                    src,
                    schema_cols[*pos].ty,
                    clock_for_on_update,
                    Some(&sess),
                )?;
                new_vals[*pos] = v;
            }
            planned.push((i, new_vals));
        }
        // v7.39 (round 413) — MySQL `UPDATE … ORDER BY … LIMIT n`. Sort the
        // matched rows by the ORDER BY keys (evaluated on the pre-image row),
        // truncate to the LIMIT, then restore position order so the FK /
        // trigger / apply passes below see the ascending-row invariant.
        // UPDATE's ctx above does not thread the engine (a long-standing site,
        // not touched here), so read the dialect straight off the session.
        if self.sess().speaks_mysql
            && let Some(ol) = stmt.order_limit.as_deref()
        {
            if !ol.order_by.is_empty() {
                let mut tagged: Vec<(Vec<Value<'static>>, usize, Vec<Value<'static>>)> = planned
                    .into_iter()
                    .map(|(pos, new_vals)| {
                        let row = table
                            .rows()
                            .get(pos)
                            .expect("planned position was visible under scan_snapshot");
                        let keys: Vec<Value<'static>> = ol
                            .order_by
                            .iter()
                            .map(|o| eval::eval_expr(&o.expr, row, &ctx))
                            .collect::<Result<_, _>>()?;
                        Ok::<_, EngineError>((keys, pos, new_vals))
                    })
                    .collect::<Result<_, _>>()?;
                tagged.sort_by(|a, b| {
                    for (k, o) in ol.order_by.iter().enumerate() {
                        let cmp = crate::order_by_value_cmp_in(
                            o.desc,
                            o.nulls_first,
                            &a.0[k],
                            &b.0[k],
                            true,
                        );
                        if cmp != core::cmp::Ordering::Equal {
                            return cmp;
                        }
                    }
                    core::cmp::Ordering::Equal
                });
                planned = tagged.into_iter().map(|(_, i, v)| (i, v)).collect();
            }
            if let Some(n) = ol.limit {
                planned.truncate(n as usize);
            }
        }
        // planned must stay position-sorted: downstream passes
        // (FK pairing, trigger walks, the apply loop) iterate it
        // assuming ascending row order, which the full-scan path
        // guaranteed implicitly.
        planned.sort_by_key(|(i, _)| *i);
        // 9.2.0 — a run after a wait keeps only the rows its first run
        // matched, at their newest version (`epq`).
        if self.epq_rows().is_some()
            && let Some(t) = self
                .active_catalog()
                .get_written(&stmt.table, stmt.table_qualified)
        {
            self.epq_retain(t, &mut planned, |(p, _)| *p);
        }
        let plan_with_old = self.check_update_plan(
            &stmt.table,
            stmt.table_qualified,
            schema_cols,
            &mut planned,
            &sess,
            view_check.as_ref(),
        )?;
        // 9.2.0 — released before the table is written. The copy shares
        // every table with the catalog it came from, so while it lived the
        // write below found the table shared and copied all of it — schema
        // and every index — to write one row (sentori's ingest: two of its
        // three UPDATEs did this, 1.8% of the transaction).
        drop(cat_for_ctx);
        // v7.37.15 (Phase C.3, step 4b) — read the in-place kill switch
        // and the writer version BEFORE the table mut borrow. When on,
        // UPDATE tombstones the old row version (xmax = v) and appends
        // the new version (xmin = v) instead of an in-place replace; the
        // now-uniformly-gated readers hide the old version and show the
        // new one, vacuum reclaims the old later. Default OFF → legacy
        // in-place update_row, byte-for-byte unchanged.
        let inplace = self.mvcc_inplace();
        let v = self.writer_version_for_current_stmt();
        // v7.39 (round 426) — read the dialect BEFORE the table mut-borrow
        // opens; the affected-count rule below needs it.
        let mysql_changed_count = self.sess().speaks_mysql;
        // 7.38.1 S2.1 (MATRIX #20) — tuple locks on the UPDATE targets
        // BEFORE anything mutates. PG's RC serialises same-row writers
        // here; a conflict surfaces as LockWouldBlock and the server
        // retries outside the engine guard, so no partial apply ever
        // happens. Skip-gate: an autocommit writer with an empty lock
        // table has nobody to conflict with — zero cost on the
        // uncontended hot path.
        let dml_in_tx = self
            .current_tx
            .is_some_and(|tx| self.tx_catalogs.contains_key(&tx));
        if (dml_in_tx || self.shared.locks.lock().locked_row_count() > 0) && !planned.is_empty() {
            let (rel, rids): (
                spg_storage::row_header::RelId,
                Vec<spg_storage::row_header::RowId>,
            ) = {
                let t = self
                    .active_catalog()
                    .get_written(&stmt.table, stmt.table_qualified)
                    .ok_or_else(|| {
                        EngineError::Storage(StorageError::TableNotFound {
                            name: stmt.table.clone(),
                        })
                    })?;
                (
                    t.rel_id(),
                    planned
                        .iter()
                        .filter_map(|(pos, _)| t.rowids().get(*pos).copied())
                        .collect(),
                )
            };
            let who = self.lock_identity(v);
            if let Err(e) = self.lock_dml_rows(rel, &rids, crate::locks::LockMode::NoKeyUpdate, who)
            {
                // A failed AUTOCOMMIT statement is a failed implicit tx:
                // drop everything it acquired (and its wait edges) — unless
                // it waits, when it keeps them (see `lock_waits`).
                if !dml_in_tx && !matches!(e, EngineError::LockWouldBlock) {
                    self.shared.locks.lock().release_all(who);
                }
                self.note_epq_rows(
                    &stmt.table,
                    stmt.table_qualified,
                    planned.iter().map(|(pos, _)| *pos),
                    &e,
                );
                return Err(e);
            }
        }
        if inplace
            && let Err(e) = self.targets_unstamped(
                &stmt.table,
                stmt.table_qualified,
                planned.iter().map(|(pos, _)| *pos),
                v,
            )
        {
            self.note_epq_rows(
                &stmt.table,
                stmt.table_qualified,
                planned.iter().map(|(pos, _)| *pos),
                &e,
            );
            return Err(e);
        }
        // 9.0.3 — the function scope an expression index may call, read
        // before the table is borrowed for the apply; see
        // `ExprKeyPlan::row_keys`.
        let key_functions =
            crate::expr_index::function_scope(self.active_catalog(), Some(&stmt.table));
        // 9.1.1 — see `version_prune_horizon`. Read before the mutable
        // borrow below, which it cannot share.
        let prune_horizon = self.version_prune_horizon();
        // 9.2.0 (L1) — run next to readers (an in-place transaction's
        // update of rows it can stamp): everything above read under the
        // snapshot; only the write below takes the table, briefly. See
        // `latched_update`.
        #[cfg(feature = "std")]
        if self.world.is_shared() && self.own_tx_in_place() {
            let table = self
                .active_catalog()
                .get_written(&stmt.table, stmt.table_qualified)
                .ok_or_else(|| {
                    EngineError::Storage(StorageError::TableNotFound {
                        name: stmt.table.clone(),
                    })
                })?;
            let key = table.schema().name.clone();
            let latched = inplace
                && before_update_triggers.is_empty()
                && after_update_triggers.is_empty()
                && self.update_checks_hold_later(table, &plan_with_old);
            let pairs = if latched {
                self.write_update_latched(
                    &key,
                    &plan_with_old,
                    v,
                    prune_horizon,
                    key_functions.as_ref(),
                )?
            } else {
                None
            };
            let Some(pairs) = pairs else {
                return Err(EngineError::NeedsRowSection(alloc::vec![key]));
            };
            self.record_update_pairs(&stmt.table, pairs);
            let affected = plan_with_old.len();
            if let Some(items) = &stmt.returning {
                let (old, new): (Vec<_>, Vec<_>) = plan_with_old
                    .into_iter()
                    .map(|(_pos, old, new)| (old, new))
                    .unzip();
                return self.build_returning_rows_old_new(
                    &stmt.table,
                    stmt.alias.as_deref(),
                    items,
                    new.clone(),
                    Some(old),
                    Some(new),
                    Some(alloc::vec![0i64; affected]),
                );
            }
            return Ok(QueryResult::CommandOk {
                affected,
                modified_catalog: self.catalog_change_is_committed(),
            });
        }
        // Stage 3b — apply the original UPDATE.
        let table = self
            .active_catalog_mut()
            .get_written_mut(&stmt.table, stmt.table_qualified)
            .ok_or_else(|| {
                EngineError::Storage(StorageError::TableNotFound {
                    name: stmt.table.clone(),
                })
            })?;
        table.set_prune_horizon(prune_horizon);
        let expr_plan = crate::expr_index::ExprKeyPlan::for_table(table)?;
        let key_columns = expr_plan.as_ref().map(|_| table.schema_shared());
        // v7.12.5 — fire BEFORE/AFTER UPDATE row-level triggers
        // around the apply loop. BEFORE sees NEW=candidate +
        // OLD=current; may rewrite NEW or RETURN NULL to skip.
        // AFTER sees NEW=post-write + OLD=pre-write (both read-
        // only).
        //
        // Filter `planned` through the BEFORE pass first so the
        // RETURNING snapshot reflects what actually got written
        // (triggers may rewrite cells, including a cancellation).
        let mut applied_after_before: Vec<(usize, Row, Row)> = Vec::with_capacity(planned.len());
        // v7.12.7 — embedded SQL queue.
        let mut deferred_embedded: Vec<triggers::DeferredEmbeddedStmt> = Vec::new();
        let mut raised_notices: Vec<(crate::NoticeSeverity, alloc::string::String)> = Vec::new();
        for (pos, new_vals) in &planned {
            let old_row = table.rows()[*pos].clone();
            let mut new_row = Row::new(new_vals.clone());
            let mut skip = false;
            for (fd, filter, when, tgname) in &before_update_triggers {
                // v7.13.0 — `UPDATE OF cols` filter (mailrs round-5
                // G7). Skip this trigger when the filter is set and
                // no listed column actually differs between OLD and
                // NEW for this row.
                if !filter.is_empty()
                    && !any_column_changed(filter, schema_cols, &old_row, &new_row)
                {
                    continue;
                }
                // v7.39 (round 138) — WHEN filter over OLD / NEW.
                if !triggers::trigger_when_holds(when, Some(&new_row), Some(&old_row), schema_cols)?
                {
                    continue;
                }
                let raise_sink = triggers::NoticeSink::default();
                let fired = triggers::fire_row_trigger(
                    fd,
                    Some(new_row.clone()),
                    Some(&old_row),
                    &stmt.table,
                    schema_cols,
                    &[],
                    trigger_session_cfg.as_deref(),
                    false,
                    &triggers::TgMeta {
                        op: "UPDATE",
                        name: tgname,
                        level: "ROW",
                    },
                    Some(&raise_sink),
                );
                raised_notices.extend(raise_sink.into_inner());
                let (outcome, deferred) =
                    fired.map_err(|e| crate::triggers::trigger_error_to_engine(e))?;
                deferred_embedded.extend(deferred);
                match outcome {
                    triggers::TriggerOutcome::Row(r) => new_row = r,
                    triggers::TriggerOutcome::Skip => {
                        skip = true;
                        break;
                    }
                }
            }
            if !skip {
                // v7.39 (read01 round 82) — recompute stored generated columns
                // over the BEFORE trigger's OUTPUT. The pre-loop pass above ran
                // before the triggers, so a `w GENERATED AS (v*2)` kept the value
                // for the pre-trigger `v` when a BEFORE UPDATE trigger changed
                // `NEW.v`. PG's order is BEFORE trigger → generated → write.
                if !before_update_triggers.is_empty() {
                    let mut one = [core::mem::take(&mut new_row.values)];
                    apply_generated_stored_columns(schema_cols, &mut one, mysql_dialect)?;
                    new_row.values = core::mem::take(&mut one[0]);
                }
                applied_after_before.push((*pos, new_row, old_row));
            }
        }
        // v7.9.4 — snapshot post-update values for RETURNING (post-
        // BEFORE-trigger because triggers can rewrite cells).
        let updated_for_returning: Vec<Vec<Value<'static>>> = if stmt.returning.is_some() {
            applied_after_before
                .iter()
                .map(|(_pos, new_row, _old)| new_row.values.clone())
                .collect()
        } else {
            Vec::new()
        };
        // v7.39 (read01 round 126) — pre-update snapshot for RETURNING OLD.*.
        let old_for_returning: Vec<Vec<Value<'static>>> = if stmt.returning.is_some() {
            applied_after_before
                .iter()
                .map(|(_pos, _new, old_row)| old_row.values.clone())
                .collect()
        } else {
            Vec::new()
        };
        // v7.39 (round 426) — MySQL reports rows CHANGED, not rows matched:
        // `UPDATE t SET v = v` over three rows answers `Rows matched: 3
        // Changed: 0`, and ROW_COUNT() reads the 0. PG's UPDATE tag counts
        // every matched row (each gets a new row version), so this is
        // dialect-gated. The comparison is against the pre-image the apply
        // loop already carries — no extra read.
        let affected = if mysql_changed_count {
            applied_after_before
                .iter()
                .filter(|(_pos, new_row, old_row)| new_row.values != old_row.values)
                .count()
        } else {
            applied_after_before.len()
        };
        // Apply, then fire AFTER triggers per row. AFTER runs read-
        // only against the freshly-written row; v7.12.4-shape
        // assignment errors with a clear message.
        // v7.37.17 (Phase E4 fix) — collect (old, new) RowId pairs for
        // the in-place UPDATEs so the RC rebase keeps each UPDATE's
        // tombstone+insert atomic under write-write conflicts.
        let mut update_rid_pairs: Vec<(
            spg_storage::row_header::RowId,
            spg_storage::row_header::RowId,
        )> = Vec::new();
        for (pos, new_row, old_row) in applied_after_before {
            if inplace {
                // MVCC: tombstone the old version (xmax = v) + append the
                // new version (xmin = v). Appending does not shift earlier
                // physical positions, so later `pos` values stay valid.
                let old_rid = table.rowids().get(pos).copied();
                not_updated_concurrently(table, pos, v)?;
                let _ = table.mark_row_deleted(pos, v);
                let keys = match (&expr_plan, &key_columns) {
                    (Some(plan), Some(cols)) => Some(plan.row_keys(
                        &cols.columns,
                        &new_row.values,
                        key_functions.as_ref(),
                    )?),
                    _ => None,
                };
                table
                    .insert_with_xmin_keyed(Row::new(new_row.values.clone()), v, keys.as_deref())
                    .map_err(EngineError::Storage)?;
                if let (Some(o), Some(n)) = (
                    old_rid,
                    table
                        .rowids()
                        .get(table.rowids().len().wrapping_sub(1))
                        .copied(),
                ) {
                    update_rid_pairs.push((o, n));
                }
            } else {
                table.update_row(pos, new_row.values.clone())?;
            }
            for (fd, filter, when, tgname) in &after_update_triggers {
                if !filter.is_empty()
                    && !any_column_changed(filter, schema_cols, &old_row, &new_row)
                {
                    continue;
                }
                // v7.39 (round 138) — WHEN filter over OLD / NEW.
                if !triggers::trigger_when_holds(when, Some(&new_row), Some(&old_row), schema_cols)?
                {
                    continue;
                }
                let raise_sink = triggers::NoticeSink::default();
                let fired = triggers::fire_row_trigger(
                    fd,
                    Some(new_row.clone()),
                    Some(&old_row),
                    &stmt.table,
                    schema_cols,
                    &[],
                    trigger_session_cfg.as_deref(),
                    true,
                    &triggers::TgMeta {
                        op: "UPDATE",
                        name: tgname,
                        level: "ROW",
                    },
                    Some(&raise_sink),
                );
                raised_notices.extend(raise_sink.into_inner());
                let (_outcome, deferred) =
                    fired.map_err(|e| crate::triggers::trigger_error_to_engine(e))?;
                deferred_embedded.extend(deferred);
            }
        }
        let _ = table;
        // v7.37.17 (Phase E4 fix) — persist the UPDATE pairs on the
        // open tx (no-op in autocommit).
        self.record_update_pairs(&stmt.table, update_rid_pairs);
        // v7.12.7 — drain trigger-emitted embedded SQL for this UPDATE.
        self.queue_raised(raised_notices);
        self.execute_deferred_trigger_stmts(deferred_embedded, cancel)?;
        // v6.2.1 — auto-analyze modified-row tracking for UPDATE.
        // This connection's slot, not the engine-wide predicate: with a
        // shared engine the global one is true while ANY connection has a
        // transaction open, and an autocommit write then went uncounted.
        // The table never crosses the analyze threshold, its statistics
        // stay stale, and the planner keeps choosing from them — measured
        // in round 796, 200 autocommit inserts counted as none.
        if self.catalog_change_is_committed() && affected > 0 {
            self.world
                .statistics
                .record_modifications(&stmt.table, affected as u64);
        }
        // v7.37.16 — autovacuum trigger: an in-place UPDATE tombstones
        // the pre-update versions; reclaim when the dead-row meter
        // crosses the threshold (no-op gate-off / in-tx / below it).
        if affected > 0 {
            self.maybe_autovacuum(&stmt.table);
        }
        // v7.9.4 — RETURNING projection. v7.39 (round 126) — UPDATE exposes both
        // OLD (pre-update) and NEW (post-update = the default row).
        if let Some(items) = &stmt.returning {
            let new_for_returning = updated_for_returning.clone();
            // PG18 anchor: UPDATE RETURNING projects the NEW tuple, whose
            // xmax is 0.
            let xmax_rows = alloc::vec![0i64; updated_for_returning.len()];
            return self.build_returning_rows_old_new(
                &stmt.table,
                stmt.alias.as_deref(),
                items,
                updated_for_returning,
                Some(old_for_returning),
                Some(new_for_returning),
                Some(xmax_rows),
            );
        }
        Ok(QueryResult::CommandOk {
            affected,
            modified_catalog: self.catalog_change_is_committed(),
        })
    }

    /// v4.4 `DELETE FROM <table> [WHERE cond]`. Collects matching
    /// positions then delegates to `Table::delete_rows` (single index
    /// rebuild for the batch).
    /// v7.17.0 Phase 3.P0-42 — SQL:2003 / PG 15+ `MERGE` execution.
    ///
    /// Semantics:
    ///   * Resolve `target` and `source` tables (catalog reads).
    ///   * Build a combined `(target_alias.col, source_alias.col)`
    ///     schema so the ON / WHEN AND / SET / VALUES expressions
    ///     resolve through the standard qualifier-aware resolver.
    ///   * Pass 1: walk every source row × every target hot row,
    ///     evaluate ON, then pick the first WHEN clause that fits
    ///     (`Matched` if any target row matched, `NotMatched`
    ///     otherwise; AND-condition must hold). Collect the action
    ///     plan as `(deletes, updates, inserts)` so the apply pass
    ///     reads the original target row state.
    ///   * Pass 2: apply the plan against the target's mutable row
    ///     vector. Deletes execute by index in descending order so
    ///     earlier indices remain stable; updates next; inserts
    ///     last (matching PG's "INSERT branch sees the post-delete
    ///     state" behaviour for the common upsert shape).
    ///
    /// v7.17 simplifications (documented limitations):
    ///   * No triggers / WAL plumbing (MVP); MERGE rows don't fire
    ///     INSERT / UPDATE / DELETE row triggers in v7.17.
    ///   * No cardinality check (PG-canonical: "MERGE command
    ///     cannot affect row a second time" — SPG silently applies
    ///     the last action for a target row covered twice).
    ///   * Source must be a catalog-resolvable table (no subquery
    ///     source); RETURNING / BY SOURCE / BY TARGET unsupported.
    pub(crate) fn exec_merge_cancel(
        &mut self,
        stmt: &spg_sql::ast::MergeStatement,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        // v7.39 (round 149) — writable CTE outer body (MERGE): PG 15
        // allows `WITH <ctes> MERGE INTO …`; each CTE materialises
        // first and its alias resolves as a source relation.
        if !stmt.ctes.is_empty() {
            return self.exec_merge_with_ctes(stmt.clone(), cancel);
        }
        // v7.39 (round 148, PG17) — MERGE INTO an auto-updatable view rewrites
        // to the base table: column names map view → base (qualified by the
        // view's alias), the view's WHERE narrows which target rows the merge
        // can see, and a positional INSERT follows the VIEW's column order.
        // v7.39 (round 267) — as above; MERGE reports the verb of its
        // FIRST WHEN clause (measured on PG 18.4) and names MERGE in the
        // HINT instead of offering a rewrite rule.
        if let Err(reason) = view_redirect_checked(self.active_catalog(), &stmt.target) {
            if self.active_catalog().has_view(&stmt.target) {
                let verb = stmt
                    .clauses
                    .iter()
                    .find_map(|c| match c.action {
                        spg_sql::ast::MergeAction::Insert { .. } => Some(&INSERT_VERB),
                        spg_sql::ast::MergeAction::Update { .. } => Some(&UPDATE_VERB),
                        spg_sql::ast::MergeAction::Delete => Some(&DELETE_VERB),
                        _ => None,
                    })
                    .unwrap_or(&INSERT_VERB);
                return Err(view_not_updatable_error(&stmt.target, verb, reason, true));
            }
        }
        if let Some(vr) = view_redirect_to_simple_base(self.active_catalog(), &stmt.target) {
            let mut s = stmt.clone();
            let alias = s.target_alias.clone().unwrap_or_else(|| s.target.clone());
            // Keep resolving `<view>.col` references: the view name stays the
            // target's alias while the storage target becomes the base table.
            s.target_alias = Some(alias.clone());
            s.target = vr.base.clone();
            if !vr.col_map.is_empty() || !vr.computed.is_empty() {
                let map: alloc::collections::BTreeMap<String, String> =
                    vr.col_map.iter().cloned().collect();
                let cmap: alloc::collections::BTreeMap<String, Expr> = vr
                    .computed
                    .iter()
                    .map(|c| (c.name.clone(), c.def.clone()))
                    .collect();
                let rw = |e: &mut Expr| {
                    rewrite_view_refs_to_base(e, &map, &cmap, Some(&alias));
                };
                rw(&mut s.on);
                for cl in &mut s.clauses {
                    if let Some(cond) = &mut cl.condition {
                        rw(cond);
                    }
                    match &mut cl.action {
                        spg_sql::ast::MergeAction::Update { assignments } => {
                            for (col, e) in assignments {
                                // v7.39 (round 154) — a computed view column
                                // is never a write target.
                                if let Some(cc) = vr.computed.iter().find(|cc| cc.name == *col) {
                                    return Err(view_computed_col_write_err(
                                        "merge into",
                                        &cc.origin_col,
                                        &cc.origin_view,
                                    ));
                                }
                                if let Some(b) = map.get(col) {
                                    *col = b.clone();
                                }
                                rw(e);
                            }
                        }
                        spg_sql::ast::MergeAction::Insert { columns, values } => {
                            if columns.is_empty() {
                                // Positional tuples follow the VIEW's column
                                // order; make that explicit as base columns.
                                // Round 154 — with computed columns present
                                // the order comes from `view_cols`; a tuple
                                // value landing on a computed slot errors.
                                if vr.computed.is_empty() {
                                    *columns = vr.col_map.iter().map(|(_, b)| b.clone()).collect();
                                } else {
                                    let n = values.len();
                                    let mut cols: Vec<String> = Vec::with_capacity(n);
                                    for (view_col, base_col) in vr.view_cols.iter().take(n) {
                                        match base_col {
                                            Some(b) => cols.push(b.clone()),
                                            None => {
                                                let cc = vr
                                                    .computed
                                                    .iter()
                                                    .find(|cc| cc.name == *view_col)
                                                    .expect("computed slot has an entry");
                                                return Err(view_computed_col_write_err(
                                                    "merge into",
                                                    &cc.origin_col,
                                                    &cc.origin_view,
                                                ));
                                            }
                                        }
                                    }
                                    *columns = cols;
                                }
                            } else {
                                for c in columns.iter_mut() {
                                    if let Some(cc) = vr.computed.iter().find(|cc| cc.name == *c) {
                                        return Err(view_computed_col_write_err(
                                            "merge into",
                                            &cc.origin_col,
                                            &cc.origin_view,
                                        ));
                                    }
                                    if let Some(b) = map.get(c) {
                                        *c = b.clone();
                                    }
                                }
                            }
                            for e in values {
                                rw(e);
                            }
                        }
                        _ => {}
                    }
                }
                // v7.39 (round 152) — RETURNING through a column-renamed
                // view: rewrite view-column references to base columns
                // while keeping the VIEW name as the output name (PG).
                // Qualifier-aware: bare refs and refs qualified by the
                // view alias / OLD / NEW remap; source-alias refs don't.
                if let Some(items) = &mut s.returning {
                    // Round 154 — an OLD./NEW.-qualified reference to a
                    // COMPUTED view column would need the expression
                    // evaluated on the pre-/post-image specifically; the
                    // substitution below is post-image only. Honest error
                    // instead of a silently-wrong value.
                    for it in items.iter() {
                        if let spg_sql::ast::SelectItem::Expr { expr, .. } = it {
                            let mut bad = false;
                            crate::expr_analysis::rewrite_nodes_mut(&mut expr.clone(), &mut |n| {
                                if let Expr::Column(c) = n {
                                    if c.qualifier.as_deref().is_some_and(|q| {
                                        q.eq_ignore_ascii_case("old")
                                            || q.eq_ignore_ascii_case("new")
                                    }) && vr.computed.iter().any(|cc| cc.name == c.name)
                                    {
                                        bad = true;
                                    }
                                    return true;
                                }
                                false
                            });
                            if bad {
                                return Err(EngineError::Unsupported(alloc::format!(
                                    "OLD/NEW references to computed view column of view \"{}\" in MERGE RETURNING are not supported",
                                    stmt.target
                                )));
                            }
                        }
                    }
                    let is_target_q = |q: &Option<String>| match q.as_deref() {
                        None => true,
                        Some(x) => {
                            x.eq_ignore_ascii_case(&alias)
                                || x.eq_ignore_ascii_case("old")
                                || x.eq_ignore_ascii_case("new")
                        }
                    };
                    let mut out: alloc::vec::Vec<spg_sql::ast::SelectItem> =
                        alloc::vec::Vec::with_capacity(items.len());
                    let push_view_cols = |out: &mut alloc::vec::Vec<spg_sql::ast::SelectItem>| {
                        // Round 154 — `view_cols` carries the order when
                        // computed columns exist; a computed column
                        // projects its (target-qualified) expression.
                        if vr.view_cols.is_empty() {
                            for (view_col, base_col) in &vr.col_map {
                                out.push(spg_sql::ast::SelectItem::Expr {
                                    expr: Expr::Column(spg_sql::ast::ColumnName {
                                        token: spg_sql::ast::SrcToken::NONE,
                                        qualifier: Some(alias.clone()),
                                        name: base_col.clone(),
                                    }),
                                    alias: Some(view_col.clone()),
                                });
                            }
                        } else {
                            for (view_col, base_col) in &vr.view_cols {
                                let expr = match base_col {
                                    Some(b) => Expr::Column(spg_sql::ast::ColumnName {
                                        token: spg_sql::ast::SrcToken::NONE,
                                        qualifier: Some(alias.clone()),
                                        name: b.clone(),
                                    }),
                                    None => {
                                        let mut e = Expr::Column(spg_sql::ast::ColumnName {
                                            token: spg_sql::ast::SrcToken::NONE,
                                            qualifier: None,
                                            name: view_col.clone(),
                                        });
                                        rewrite_view_refs_to_base(
                                            &mut e,
                                            &map,
                                            &cmap,
                                            Some(&alias),
                                        );
                                        e
                                    }
                                };
                                out.push(spg_sql::ast::SelectItem::Expr {
                                    expr,
                                    alias: Some(view_col.clone()),
                                });
                            }
                        }
                    };
                    for it in items.iter() {
                        match it {
                            spg_sql::ast::SelectItem::QualifiedWildcard(q)
                                if q.eq_ignore_ascii_case(&alias) =>
                            {
                                // `v.*` → the view's columns: base value,
                                // view-name output.
                                push_view_cols(&mut out);
                            }
                            // Bare `*` keeps PG's MERGE range-table order —
                            // source columns first, then the view's columns
                            // under their VIEW names.
                            spg_sql::ast::SelectItem::Wildcard => {
                                let src =
                                    s.source_alias.clone().unwrap_or_else(|| s.source.clone());
                                out.push(spg_sql::ast::SelectItem::QualifiedWildcard(src));
                                push_view_cols(&mut out);
                            }
                            spg_sql::ast::SelectItem::Expr { expr, alias: a } => {
                                let out_alias = if a.is_some() {
                                    a.clone()
                                } else if let Expr::Column(c) = expr
                                    && is_target_q(&c.qualifier)
                                    && (map.contains_key(&c.name) || cmap.contains_key(&c.name))
                                {
                                    Some(c.name.clone())
                                } else {
                                    a.clone()
                                };
                                let mut e = expr.clone();
                                crate::expr_analysis::rewrite_nodes_mut(&mut e, &mut |n| {
                                    if let Expr::Column(c) = n {
                                        if is_target_q(&c.qualifier) {
                                            if let Some(b) = map.get(&c.name) {
                                                c.name = b.clone();
                                            } else if cmap.contains_key(&c.name) {
                                                // Substitute the computed
                                                // column's expression,
                                                // target-qualified.
                                                let mut sub =
                                                    Expr::Column(spg_sql::ast::ColumnName {
                                                        token: spg_sql::ast::SrcToken::NONE,
                                                        qualifier: None,
                                                        name: c.name.clone(),
                                                    });
                                                rewrite_view_refs_to_base(
                                                    &mut sub,
                                                    &map,
                                                    &cmap,
                                                    Some(&alias),
                                                );
                                                *n = sub;
                                            }
                                        }
                                        return true;
                                    }
                                    false
                                });
                                out.push(spg_sql::ast::SelectItem::Expr {
                                    expr: e,
                                    alias: out_alias,
                                });
                            }
                            other => out.push(other.clone()),
                        }
                    }
                    *items = out;
                }
            }
            // v7.39 (round 152) — WITH CHECK OPTION rides the merge: the
            // outermost (written) view's own option drives the cascade,
            // and any lower view carrying its OWN option enforces
            // regardless of it (PG, probe P6).
            let written_opt = self
                .active_catalog()
                .views_all()
                .get(&stmt.target)
                .map_or(0, |v| v.check_option);
            let check = if written_opt != 0 || vr.check_chain.iter().any(|(_, _, o)| *o != 0) {
                Some(ViewCheck {
                    written_opt,
                    chain: vr.check_chain,
                })
            } else {
                None
            };
            return self.exec_merge_filtered(&s, vr.where_at_base, check, cancel);
        }
        self.exec_merge_filtered(stmt, None, None, cancel)
    }

    /// The MERGE executor proper. `target_filter` (the view's WHERE, over bare
    /// base columns) narrows which target rows the merge can see — rows outside
    /// it are neither matched nor eligible for a BY SOURCE clause, as in PG.
    fn exec_merge_filtered(
        &mut self,
        stmt: &spg_sql::ast::MergeStatement,
        target_filter: Option<Expr>,
        view_check: Option<ViewCheck>,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        // v7.39 (round 525) — MERGE's clauses read the session too.
        let merge_sess = self.dml_session();
        let target_alias = stmt
            .target_alias
            .clone()
            .unwrap_or_else(|| stmt.target.clone());
        let source_alias = stmt
            .source_alias
            .clone()
            .unwrap_or_else(|| stmt.source.clone());
        // v7.36 (cold-tier coverage) — MERGE mutates target rows in
        // place by hot row index. Cold-tier target rows can't be
        // mutated by this path (cold-row mutation is a v7.37 item),
        // so MATCHED clauses would silently skip them — losing the
        // INSERT-or-update semantic. PG and MariaDB never half-apply
        // a MERGE; surface the gap explicitly.
        // v7.39 (round 456) — O(1) predicate first; see the DELETE path.
        if let Some(t) = self.active_catalog().get(&stmt.target)
            && t.has_cold_rows_fast()
            && t.count_cold_locators() > 0
        {
            return Err(EngineError::Unsupported(alloc::format!(
                "MERGE INTO {:?}: cold-tier rows exist on target; \
                 cold-tier mutation by MERGE is a v7.37 candidate. \
                 Run COMPACT and retry.",
                stmt.target
            )));
        }
        let (target_cols, target_rows_snapshot) = {
            let t = self.active_catalog().get(&stmt.target).ok_or_else(|| {
                EngineError::Storage(StorageError::TableNotFound {
                    name: stmt.target.clone(),
                })
            })?;
            // v7.37.15 Phase B — MERGE target snapshot consults
            // visibility so an in-flight delete on the target table
            // is not merged against. Phase B's `current_snapshot()`
            // returns unbounded (every row visible) — behaviour
            // matches pre-v7.37.15 exactly.
            // v7.39 (round 146) — keep each visible row's TRUE storage
            // position. The apply phase feeds update_row / delete_rows
            // storage positions; using the snapshot ordinal instead
            // mutated the wrong rows once dead versions (any prior MVCC
            // update/delete) preceded a target row.
            let snap = self.current_snapshot();
            let cols = t.schema().columns.clone();
            // v7.39 (round 148) — a view-redirected merge only sees the target
            // rows satisfying the view's WHERE (bare base-column predicate).
            let filter_ctx = EvalContext::new(&cols, None).with_session(&merge_sess);
            let mut rows: Vec<(usize, Row<'static>)> = Vec::new();
            for (pos, r) in t.scan_visible(&snap) {
                if let Some(f) = &target_filter
                    && !matches!(eval::eval_expr(f, r, &filter_ctx), Ok(Value::Bool(true)))
                {
                    continue;
                }
                rows.push((pos, r.clone()));
            }
            (cols, rows)
        };
        let (source_cols, source_rows) = if let Some(sub) = &stmt.source_select {
            // v7.37 D.44 — `USING (SELECT …) alias` subquery source: materialise
            // the SELECT and use its result columns/rows as the merge input.
            let QueryResult::Rows { mut columns, rows } = self.exec_select_cancel(sub, cancel)?
            else {
                return Err(EngineError::Unsupported(alloc::format!(
                    "MERGE USING subquery did not return rows"
                )));
            };
            // v7.39 (round 768, F31-D5) — `s(id, v)` renames the source
            // columns positionally (PG's rule; the VALUES lowering names
            // them column1..columnN otherwise).
            for (i, new_name) in stmt.source_column_aliases.iter().enumerate() {
                if let Some(c) = columns.get_mut(i) {
                    c.name = new_name.clone();
                }
            }
            (columns, rows)
        } else {
            let s = self.active_catalog().get(&stmt.source).ok_or_else(|| {
                EngineError::Storage(StorageError::TableNotFound {
                    name: stmt.source.clone(),
                })
            })?;
            // v7.36 — also fold cold-tier source rows into the merge
            // input. Source rows are read-only inputs (we never
            // mutate the source) so this is the same shape as
            // `materialise_table_ref`'s v7.35.1 cold-aware lift.
            // v7.37.15 Phase B — visibility-gated source scan.
            let snap = self.current_snapshot();
            let mut rows: Vec<Row<'static>> =
                s.scan_visible(&snap).map(|(_, r)| r.clone()).collect();
            rows.extend(crate::constraints::iter_cold_rows_of_parent(
                self.active_catalog(),
                s,
            ));
            (s.schema().columns.clone(), rows)
        };
        // Composite schema: target_alias.col ... source_alias.col ...
        let mut combined_schema: Vec<ColumnSchema> = Vec::new();
        for col in &target_cols {
            combined_schema.push(ColumnSchema::new(
                alloc::format!("{target_alias}.{}", col.name),
                col.ty,
                col.nullable,
            ));
        }
        for col in &source_cols {
            combined_schema.push(ColumnSchema::new(
                alloc::format!("{source_alias}.{}", col.name),
                col.ty,
                col.nullable,
            ));
        }
        // v7.39 (round 525) — MERGE's clauses read the session too: a
        // `WHEN MATCHED THEN UPDATE SET v = current_setting(…)` failed.
        let combined_ctx = EvalContext::new(&combined_schema, None).with_session(&merge_sess);
        // Source-only context for WHEN NOT MATCHED actions (no
        // matched target row exists — the source-side qualified
        // columns must still resolve).
        let mut source_only_schema: Vec<ColumnSchema> = Vec::new();
        for col in &target_cols {
            source_only_schema.push(ColumnSchema::new(
                alloc::format!("{target_alias}.{}", col.name),
                col.ty,
                col.nullable,
            ));
        }
        for col in &source_cols {
            source_only_schema.push(ColumnSchema::new(
                alloc::format!("{source_alias}.{}", col.name),
                col.ty,
                col.nullable,
            ));
        }
        let source_only_ctx = EvalContext::new(&source_only_schema, None).with_session(&merge_sess);
        let target_arity = target_cols.len();
        let source_arity = source_cols.len();

        // Resolve INSERT column positions once (validate names).
        // For each clause that's an INSERT, map column names → target positions.
        let mut delete_indices: Vec<usize> = Vec::new();
        // 9.0.3 — the rows a DELETE action removes, for its AFTER triggers.
        let mut deleted_old_rows: Vec<(usize, Row)> = Vec::new();
        let mut updates: Vec<(usize, Vec<Value<'static>>)> = Vec::new();
        // 9.0.3 — an INSERT action carries the columns it WROTE, because
        // it is applied as an INSERT: the ones it leaves out take their
        // defaults, as they do in PostgreSQL, and every check an INSERT
        // makes is made here too. Writing the row straight to storage
        // skipped all of it — a table with a `serial` id could not be
        // MERGE-inserted at all (`null value in column "id"`), and a
        // UNIQUE column took a duplicate without a word.
        // `(written positions, the row so far, index into ret_records)`.
        let mut inserts: Vec<(Vec<usize>, Vec<Value<'static>>, Option<usize>)> = Vec::new();
        let mut affected: usize = 0;
        // v7.39 (round 130) — RETURNING records, collected only when the
        // statement has a RETURNING clause.
        let want_returning = stmt.returning.is_some();
        let mut ret_records: Vec<MergeRetRecord> = Vec::new();
        // v7.39 (round 146, PG17) — target rows matched by ANY source row,
        // for the WHEN NOT MATCHED BY SOURCE pass below.
        let has_by_source = stmt
            .clauses
            .iter()
            .any(|c| matches!(c.matched, spg_sql::ast::MergeMatched::NotMatchedBySource));
        let mut ever_matched: alloc::collections::BTreeSet<usize> =
            alloc::collections::BTreeSet::new();

        for (src_idx, src_row) in source_rows.iter().enumerate() {
            if src_idx.is_multiple_of(256) {
                cancel.check()?;
            }
            // Find every matched target index (per the ON predicate).
            let mut matched_targets: Vec<usize> = Vec::new();
            for (t_idx, (_, t_row)) in target_rows_snapshot.iter().enumerate() {
                let mut combined_vals = t_row.values.clone();
                combined_vals.extend(src_row.values.iter().cloned());
                let combined_row = Row::new(combined_vals);
                let cond = eval::eval_expr(&stmt.on, &combined_row, &combined_ctx)?;
                if crate::eval::predicate_is_true(&cond, "JOIN/ON", combined_ctx.mysql_dialect)? {
                    matched_targets.push(t_idx);
                }
            }
            let is_matched = !matched_targets.is_empty();
            ever_matched.extend(matched_targets.iter().copied());
            // Pick the first WHEN clause whose kind agrees with
            // `is_matched` and whose AND condition (if any) holds.
            // AND condition for MATCHED: evaluated against the
            // first matched target row × source. For NOT MATCHED:
            // evaluated with target side NULL-padded.
            let fired_clause = stmt.clauses.iter().find(|c| {
                let kind_ok = match c.matched {
                    spg_sql::ast::MergeMatched::Matched => is_matched,
                    spg_sql::ast::MergeMatched::NotMatched => !is_matched,
                    // Fires from the target-side pass below, never per source row.
                    spg_sql::ast::MergeMatched::NotMatchedBySource => false,
                };
                if !kind_ok {
                    return false;
                }
                let Some(cond_expr) = &c.condition else {
                    return true;
                };
                let row = if is_matched {
                    let t = &target_rows_snapshot[matched_targets[0]].1;
                    let mut vals = t.values.clone();
                    vals.extend(src_row.values.iter().cloned());
                    Row::new(vals)
                } else {
                    let mut vals: Vec<Value<'static>> =
                        (0..target_arity).map(|_| Value::Null).collect();
                    vals.extend(src_row.values.iter().cloned());
                    Row::new(vals)
                };
                let ctx_ref = if is_matched {
                    &combined_ctx
                } else {
                    &source_only_ctx
                };
                matches!(
                    eval::eval_expr(cond_expr, &row, ctx_ref),
                    Ok(Value::Bool(true))
                )
            });
            let Some(clause) = fired_clause else { continue };
            match &clause.action {
                spg_sql::ast::MergeAction::DoNothing => {}
                spg_sql::ast::MergeAction::Delete => {
                    for &t_idx in &matched_targets {
                        let pos = target_rows_snapshot[t_idx].0;
                        if !delete_indices.contains(&pos) {
                            delete_indices.push(pos);
                            affected += 1;
                            if want_returning {
                                let t_row = &target_rows_snapshot[t_idx].1;
                                ret_records.push(MergeRetRecord {
                                    action: "DELETE",
                                    target_final: t_row.values.clone(),
                                    old: Some(t_row.values.clone()),
                                    new: None,
                                    source: src_row.values.clone(),
                                });
                            }
                        }
                    }
                }
                spg_sql::ast::MergeAction::Update { assignments } => {
                    // Pre-resolve SET targets to target column positions.
                    let mut planned_sets: Vec<(usize, &Expr)> =
                        Vec::with_capacity(assignments.len());
                    for (col, expr) in assignments {
                        let pos =
                            target_cols
                                .iter()
                                .position(|c| c.name == *col)
                                .ok_or_else(|| {
                                    EngineError::Eval(EvalError::ColumnNotFound {
                                        token: spg_sql::ast::SrcToken::NONE,
                                        name: col.clone(),
                                    })
                                })?;
                        planned_sets.push((pos, expr));
                    }
                    for &t_idx in &matched_targets {
                        let (t_pos, t_row) = &target_rows_snapshot[t_idx];
                        let mut new_values = t_row.values.clone();
                        let mut combined_vals = t_row.values.clone();
                        combined_vals.extend(src_row.values.iter().cloned());
                        let combined_row = Row::new(combined_vals);
                        for (pos, expr) in &planned_sets {
                            let raw = eval::eval_expr(expr, &combined_row, &combined_ctx)?;
                            let coerced = coerce_value(
                                raw,
                                target_cols[*pos].ty,
                                &target_cols[*pos].name,
                                *pos,
                            )?;
                            new_values[*pos] = coerced;
                        }
                        if want_returning {
                            ret_records.push(MergeRetRecord {
                                action: "UPDATE",
                                target_final: new_values.clone(),
                                old: Some(t_row.values.clone()),
                                new: Some(new_values.clone()),
                                source: src_row.values.clone(),
                            });
                        }
                        updates.push((*t_pos, new_values));
                        affected += 1;
                    }
                }
                spg_sql::ast::MergeAction::Insert { columns, values } => {
                    // For INSERT NOT MATCHED, target side is NULL-padded.
                    let mut vals: Vec<Value<'static>> =
                        (0..target_arity).map(|_| Value::Null).collect();
                    vals.extend(src_row.values.iter().cloned());
                    let synth_row = Row::new(vals);
                    let mut new_row_values: Vec<Value<'static>> =
                        (0..target_arity).map(|_| Value::Null).collect();
                    let mut written: Vec<usize> = Vec::new();
                    // v7.39 (read01 round 123) — an omitted column list (`INSERT
                    // VALUES (…)`) maps the values positionally to every column
                    // in declaration order, like a plain INSERT.
                    if columns.is_empty() {
                        if values.len() > target_arity {
                            return Err(EngineError::Unsupported(alloc::format!(
                                "MERGE INSERT has more expressions ({}) than target columns ({target_arity})",
                                values.len()
                            )));
                        }
                        for (pos, expr) in values.iter().enumerate() {
                            let raw = eval::eval_expr(expr, &synth_row, &source_only_ctx)?;
                            let coerced = coerce_value(
                                raw,
                                target_cols[pos].ty,
                                &target_cols[pos].name,
                                pos,
                            )?;
                            new_row_values[pos] = coerced;
                            written.push(pos);
                        }
                    } else {
                        for (col, expr) in columns.iter().zip(values.iter()) {
                            let pos = target_cols.iter().position(|c| c.name == *col).ok_or_else(
                                || {
                                    EngineError::Eval(EvalError::ColumnNotFound {
                                        token: spg_sql::ast::SrcToken::NONE,
                                        name: col.clone(),
                                    })
                                },
                            )?;
                            let raw = eval::eval_expr(expr, &synth_row, &source_only_ctx)?;
                            let coerced = coerce_value(
                                raw,
                                target_cols[pos].ty,
                                &target_cols[pos].name,
                                pos,
                            )?;
                            new_row_values[pos] = coerced;
                            written.push(pos);
                        }
                    }
                    if want_returning {
                        ret_records.push(MergeRetRecord {
                            action: "INSERT",
                            target_final: new_row_values.clone(),
                            old: None,
                            new: Some(new_row_values.clone()),
                            source: src_row.values.clone(),
                        });
                    }
                    let ret_slot = want_returning.then(|| ret_records.len() - 1);
                    inserts.push((written, new_row_values, ret_slot));
                    affected += 1;
                }
            }
        }
        // v7.39 (round 146, PG17) — WHEN NOT MATCHED BY SOURCE: a second pass
        // over the TARGET rows no source row matched. The source side does not
        // exist for these rows, so a source-alias column reference anywhere in
        // the clause is PG's "invalid reference" error, the eval row NULL-pads
        // the source columns, and the RETURNING record carries a NULL source.
        if has_by_source {
            for c in &stmt.clauses {
                if !matches!(c.matched, spg_sql::ast::MergeMatched::NotMatchedBySource) {
                    continue;
                }
                let mut quals: Vec<&str> = Vec::new();
                let mut all_q = true;
                if let Some(cond) = &c.condition {
                    crate::expr_analysis::collect_column_qualifiers(cond, &mut quals, &mut all_q);
                }
                if let spg_sql::ast::MergeAction::Update { assignments } = &c.action {
                    for (_, e) in assignments {
                        crate::expr_analysis::collect_column_qualifiers(e, &mut quals, &mut all_q);
                    }
                }
                if quals.iter().any(|q| q.eq_ignore_ascii_case(&source_alias)) {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "invalid reference to FROM-clause entry for table \"{source_alias}\" \
                         DETAIL: There is an entry for table \"{source_alias}\", but it cannot \
                         be referenced from this part of the query."
                    )));
                }
            }
            for (t_idx, (t_pos, t_row)) in target_rows_snapshot.iter().enumerate() {
                if ever_matched.contains(&t_idx) {
                    continue;
                }
                // Eval row: target values + NULL-padded source side.
                let mut vals = t_row.values.clone();
                vals.extend((0..source_arity).map(|_| Value::Null));
                let eval_row = Row::new(vals);
                let fired = stmt.clauses.iter().find(|c| {
                    if !matches!(c.matched, spg_sql::ast::MergeMatched::NotMatchedBySource) {
                        return false;
                    }
                    let Some(cond) = &c.condition else {
                        return true;
                    };
                    matches!(
                        eval::eval_expr(cond, &eval_row, &combined_ctx),
                        Ok(Value::Bool(true))
                    )
                });
                let Some(clause) = fired else { continue };
                let null_source: Vec<Value<'static>> =
                    (0..source_arity).map(|_| Value::Null).collect();
                match &clause.action {
                    spg_sql::ast::MergeAction::DoNothing => {}
                    spg_sql::ast::MergeAction::Delete => {
                        if !delete_indices.contains(t_pos) {
                            delete_indices.push(*t_pos);
                            affected += 1;
                            if want_returning {
                                ret_records.push(MergeRetRecord {
                                    action: "DELETE",
                                    target_final: t_row.values.clone(),
                                    old: Some(t_row.values.clone()),
                                    new: None,
                                    source: null_source,
                                });
                            }
                        }
                    }
                    spg_sql::ast::MergeAction::Update { assignments } => {
                        let mut new_values = t_row.values.clone();
                        for (col, expr) in assignments {
                            let pos = target_cols.iter().position(|c| c.name == *col).ok_or_else(
                                || {
                                    EngineError::Eval(EvalError::ColumnNotFound {
                                        token: spg_sql::ast::SrcToken::NONE,
                                        name: col.clone(),
                                    })
                                },
                            )?;
                            let raw = eval::eval_expr(expr, &eval_row, &combined_ctx)?;
                            let coerced = coerce_value(
                                raw,
                                target_cols[pos].ty,
                                &target_cols[pos].name,
                                pos,
                            )?;
                            new_values[pos] = coerced;
                        }
                        if want_returning {
                            ret_records.push(MergeRetRecord {
                                action: "UPDATE",
                                target_final: new_values.clone(),
                                old: Some(t_row.values.clone()),
                                new: Some(new_values.clone()),
                                source: null_source,
                            });
                        }
                        updates.push((*t_pos, new_values));
                        affected += 1;
                    }
                    // The parser has no INSERT production under BY SOURCE.
                    spg_sql::ast::MergeAction::Insert { .. } => unreachable!(),
                }
            }
        }
        let _ = source_arity; // captured for symmetry; cancellation cost negligible.

        // v7.39 (round 152) — WITH CHECK OPTION through a MERGE: every
        // row an UPDATE or INSERT action produces must still satisfy
        // the view chain's quals (DELETE is exempt, as in PG). Checked
        // before anything applies so a violation leaves the table
        // untouched — PG never half-applies a MERGE.
        if let Some(check) = &view_check {
            let mut pending: alloc::vec::Vec<alloc::vec::Vec<Value<'static>>> =
                alloc::vec::Vec::with_capacity(updates.len() + inserts.len());
            for (_, new_vals) in &updates {
                pending.push(new_vals.clone());
            }
            for (_, vals, _) in &inserts {
                pending.push(vals.clone());
            }
            self.enforce_view_check(check, &pending, &target_cols, &stmt.target)?;
        }
        // v7.37.15 Phase C — fetch the writer version BEFORE
        // taking the table mut borrow (so we don't double-mut
        // self). Shared across MERGE INSERT / UPDATE / DELETE so
        // the whole statement commits atomically.
        let xmin = self.writer_version_for_current_stmt();
        // v7.37.15 (Phase C.3, step 4b) — in-place kill switch, read
        // before the table mut borrow (mirrors DELETE/UPDATE). When on,
        // MERGE UPDATE tombstones the matched old version + appends the
        // new version (both stamped with the shared `xmin`) instead of
        // an in-place replace. Default OFF → legacy update_row.
        let inplace = self.mvcc_inplace();
        // 9.0.3 — MERGE's UPDATE action makes every check an UPDATE
        // makes. It made none: `WHEN MATCHED THEN UPDATE SET v = -1`
        // stored -1 through a `CHECK (v >= 0)`, and a key change through
        // a UNIQUE. The WITH CHECK OPTION pass above already covered the
        // view, so it is not repeated here.
        let mut updates = updates;
        if !updates.is_empty() {
            let cols = target_cols.clone();
            self.check_update_plan(&stmt.target, false, &cols, &mut updates, &merge_sess, None)?;
        }
        // 9.0.3 — and MERGE fires the row triggers of the action it took,
        // as PostgreSQL 18.6 does. It fired none: an audit trigger saw a
        // MERGE's UPDATE and DELETE as if they had not happened.
        let mut merge_deferred: Vec<triggers::DeferredEmbeddedStmt> = Vec::new();
        let mut merge_notices: Vec<(crate::NoticeSeverity, alloc::string::String)> = Vec::new();
        let merge_trigger_cfg: Option<String> = self
            .sess()
            .session_params
            .get("default_text_search_config")
            .cloned();
        let (before_update_trg, after_update_trg) = (
            self.snapshot_update_row_triggers(&stmt.target, "BEFORE"),
            self.snapshot_update_row_triggers(&stmt.target, "AFTER"),
        );
        // A DELETE trigger has no `UPDATE OF` column filter; the shared
        // firing loop takes one list shape.
        let delete_trg = |e: &mut Self, timing: &str| {
            e.snapshot_row_triggers(&stmt.target, "DELETE", timing)
                .into_iter()
                .map(|(fd, when, name)| (fd, Vec::new(), when, name))
                .collect::<Vec<_>>()
        };
        let (before_delete_trg, after_delete_trg) =
            (delete_trg(self, "BEFORE"), delete_trg(self, "AFTER"));
        let mut update_old_rows: Vec<Row> = Vec::new();
        if !before_update_trg.is_empty() || !after_update_trg.is_empty() {
            let cols = target_cols.clone();
            let olds: Vec<Row> = {
                let t = self.active_catalog().get(&stmt.target).ok_or_else(|| {
                    EngineError::Storage(StorageError::TableNotFound {
                        name: stmt.target.clone(),
                    })
                })?;
                updates
                    .iter()
                    .map(|(pos, _)| t.rows()[*pos].clone())
                    .collect()
            };
            let mut kept: Vec<(usize, Vec<Value<'static>>)> = Vec::with_capacity(updates.len());
            let mut kept_olds: Vec<Row> = Vec::with_capacity(updates.len());
            for ((pos, new_vals), old_row) in updates.iter().zip(olds.iter()) {
                let fired = self.fire_row_trigger_list(
                    &stmt.target,
                    &cols,
                    &before_update_trg,
                    "UPDATE",
                    false,
                    Some(Row::new(new_vals.clone())),
                    Some(old_row),
                    merge_trigger_cfg.as_deref(),
                    &mut merge_deferred,
                    &mut merge_notices,
                )?;
                if let Some(row) = fired {
                    kept.push((*pos, row.values));
                    kept_olds.push(old_row.clone());
                }
            }
            affected -= updates.len() - kept.len();
            updates = kept;
            update_old_rows = kept_olds;
        }
        if !before_delete_trg.is_empty() || !after_delete_trg.is_empty() {
            let cols = target_cols.clone();
            let olds: Vec<(usize, Row)> = {
                let t = self.active_catalog().get(&stmt.target).ok_or_else(|| {
                    EngineError::Storage(StorageError::TableNotFound {
                        name: stmt.target.clone(),
                    })
                })?;
                delete_indices
                    .iter()
                    .map(|pos| (*pos, t.rows()[*pos].clone()))
                    .collect()
            };
            let mut kept: Vec<usize> = Vec::with_capacity(olds.len());
            for (pos, old_row) in &olds {
                let fired = self.fire_row_trigger_list(
                    &stmt.target,
                    &cols,
                    &before_delete_trg,
                    "DELETE",
                    false,
                    None,
                    Some(old_row),
                    merge_trigger_cfg.as_deref(),
                    &mut merge_deferred,
                    &mut merge_notices,
                )?;
                if fired.is_some() || before_delete_trg.is_empty() {
                    kept.push(*pos);
                }
            }
            affected -= delete_indices.len() - kept.len();
            delete_indices = kept;
            deleted_old_rows = olds;
        }
        // 9.0.3 — see `ExprKeyPlan::row_keys`: every row MERGE writes
        // carries the keys of the indexes storage cannot key itself.
        let key_functions =
            crate::expr_index::function_scope(self.active_catalog(), Some(&stmt.target));
        // 9.1.1 — see `version_prune_horizon`.
        let prune_horizon = self.version_prune_horizon();
        // 9.2.0 — see `targets_not_updated_concurrently`.
        if inplace && let Some(t) = self.active_catalog().get(&stmt.target) {
            targets_not_updated_concurrently(
                t,
                updates
                    .iter()
                    .map(|(idx, _)| *idx)
                    .chain(delete_indices.iter().copied()),
                xmin,
                self.stamped_answer(),
            )?;
        }
        // Apply the plan to the target table.
        let table = self
            .active_catalog_mut()
            .get_mut(&stmt.target)
            .ok_or_else(|| {
                EngineError::Storage(StorageError::TableNotFound {
                    name: stmt.target.clone(),
                })
            })?;
        table.set_prune_horizon(prune_horizon);
        let expr_plan = crate::expr_index::ExprKeyPlan::for_table(table)?;
        let key_columns = expr_plan.as_ref().map(|_| table.schema_shared());
        let row_keys =
            |vals: &[Value<'static>]| -> Result<Option<Vec<Option<Value<'static>>>>, EngineError> {
                match (&expr_plan, &key_columns) {
                    (Some(plan), Some(cols)) => Ok(Some(plan.row_keys(
                        &cols.columns,
                        vals,
                        key_functions.as_ref(),
                    )?)),
                    _ => Ok(None),
                }
            };
        // Apply updates first (in-place), then deletes (one batch),
        // then inserts. The storage API uses `update_row(pos,
        // new_values)`, `delete_rows(&[positions])`, and `insert(row)`.
        for (idx, new_vals) in &updates {
            if inplace {
                // MVCC: tombstone old version (xmax = xmin) + append new
                // version (xmin). Appending keeps earlier positions valid,
                // so the remaining `idx` values in this loop stay correct.
                not_updated_concurrently(table, *idx, xmin)?;
                let _ = table.mark_row_deleted(*idx, xmin);
                let keys = row_keys(new_vals)?;
                table
                    .insert_with_xmin_keyed(Row::new(new_vals.clone()), xmin, keys.as_deref())
                    .map_err(EngineError::Storage)?;
            } else {
                table
                    .update_row(*idx, new_vals.clone())
                    .map_err(EngineError::Storage)?;
            }
        }
        if !delete_indices.is_empty() {
            if inplace {
                // 9.2.0 — tombstoned, as a DELETE's rows are. Removed
                // outright, the rows left the snapshot of every reader
                // sharing the committed tables: a REPEATABLE READ reader
                // counted 5 rows, a MERGE deleted 2 and committed, and the
                // reader's second count said 3 where PostgreSQL 18 says 5.
                for &idx in &delete_indices {
                    not_updated_concurrently(table, idx, xmin)?;
                    let _ = table.mark_row_deleted(idx, xmin);
                }
            } else {
                table.delete_rows(&delete_indices);
            }
        }
        let _ = table; // drop the mut borrow before the INSERTs and RETURNING.
        // 9.0.3 — the AFTER triggers of the rows this MERGE changed, now
        // that they are written. (An INSERT action's fire inside the
        // INSERT executor below.)
        if !after_update_trg.is_empty() {
            let cols = target_cols.clone();
            for ((_, new_vals), old_row) in updates.iter().zip(update_old_rows.iter()) {
                self.fire_row_trigger_list(
                    &stmt.target,
                    &cols,
                    &after_update_trg,
                    "UPDATE",
                    true,
                    Some(Row::new(new_vals.clone())),
                    Some(old_row),
                    merge_trigger_cfg.as_deref(),
                    &mut merge_deferred,
                    &mut merge_notices,
                )?;
            }
        }
        if !after_delete_trg.is_empty() {
            let cols = target_cols.clone();
            for (pos, old_row) in &deleted_old_rows {
                if !delete_indices.contains(pos) {
                    continue;
                }
                self.fire_row_trigger_list(
                    &stmt.target,
                    &cols,
                    &after_delete_trg,
                    "DELETE",
                    true,
                    None,
                    Some(old_row),
                    merge_trigger_cfg.as_deref(),
                    &mut merge_deferred,
                    &mut merge_notices,
                )?;
            }
        }
        self.queue_raised(merge_notices);
        self.execute_deferred_trigger_stmts(merge_deferred, cancel)?;
        // 9.0.3 — the INSERT actions, through the INSERT executor: their
        // omitted columns take defaults (including a `serial`'s next id
        // and a STORED generated column), and every constraint and
        // trigger an INSERT fires fires here. They were written straight
        // to storage, which checked only NOT NULL and the column types.
        for (written, vals, ret_slot) in inserts {
            let columns: Vec<String> = written
                .iter()
                .filter_map(|&p| target_cols.get(p).map(|c| c.name.clone()))
                .collect();
            let row: Vec<Expr> = written
                .iter()
                .map(|&p| Expr::Literal(crate::clock::value_to_literal(vals[p].clone())))
                .collect();
            let insert = spg_sql::ast::InsertStatement {
                ctes: Vec::new(),
                table: stmt.target.clone(),
                table_qualified: false,
                alias: None,
                columns: (!columns.is_empty()).then_some(columns),
                rows: alloc::vec![row],
                select_source: None,
                on_conflict: None,
                // Its RETURNING is the record MERGE's own RETURNING reads.
                returning: ret_slot.map(|_| alloc::vec![spg_sql::ast::SelectItem::Wildcard]),
                overriding: spg_sql::ast::Overriding::None,
                mysql_ignore: false,
            };
            let done = self.exec_insert_inner(insert)?;
            // PostgreSQL's MERGE … RETURNING shows the row as stored, so
            // the record carries what the INSERT made of it.
            if let Some(slot) = ret_slot
                && let QueryResult::Rows { rows, .. } = done
                && let Some(stored) = rows.first()
            {
                ret_records[slot].target_final = stored.values.clone();
                ret_records[slot].new = Some(stored.values.clone());
            }
        }
        if let Some(items) = &stmt.returning {
            return self.build_merge_returning(
                &target_alias,
                &source_alias,
                &target_cols,
                &source_cols,
                ret_records,
                items,
            );
        }
        Ok(QueryResult::CommandOk {
            affected,
            modified_catalog: affected > 0,
        })
    }

    /// v7.39 (round 130) — project a MERGE's `RETURNING` list over the actions
    /// it took. Each `MergeRetRecord` is flattened into a synthetic row whose
    /// columns cover the target alias (`t.col` = post-image), the source alias
    /// (`s.col`), the bare target names, `OLD.*`/`NEW.*` blocks, and a
    /// `__merge_action` cell; RETURNING expressions are rewritten onto those
    /// names (`merge_action()` → `__merge_action`, `OLD.c`/`NEW.c` → the block
    /// cells) and evaluated. Matches PG18 byte-identical.
    fn build_merge_returning(
        &self,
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
            let mut vals: Vec<Value<'static>> = Vec::with_capacity(syn.len());
            vals.extend(rec.target_final.iter().cloned()); // t.col
            vals.extend(rec.source.iter().cloned()); // s.col
            vals.extend(rec.target_final.iter().cloned()); // bare target col
            vals.extend(rec.old.clone().unwrap_or_else(null_block)); // __ret_old_
            vals.extend(rec.new.clone().unwrap_or_else(null_block)); // __ret_new_
            vals.push(Value::Text(rec.action.into())); // __merge_action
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

    pub(crate) fn exec_delete_cancel(
        &mut self,
        stmt: &spg_sql::ast::DeleteStatement,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        let r = self.exec_delete_cancel_inner(stmt, cancel);
        // v7.38.16 — see the UPDATE path: a DELETE compacts `rows`, so
        // every position an expression index holds is stale and only an
        // evaluator can rebuild it.
        if r.is_ok() {
            let name = stmt.table.clone();
            crate::expr_index::refresh_named(self.active_catalog_mut(), &name)?;
        }
        // 7.38.1 S2.1 — see exec_update_cancel: autocommit tuple locks
        // end with their statement.
        self.release_autocommit_stmt_locks();
        r
    }

    fn exec_delete_cancel_inner(
        &mut self,
        stmt: &spg_sql::ast::DeleteStatement,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        // v7.37.43-T4.4 — writable CTE outer body (DELETE).
        if !stmt.ctes.is_empty() {
            return self.exec_delete_with_ctes(stmt.clone(), cancel);
        }
        self.bump_table_change(&stmt.table);
        // v7.39 (RLS) Phase 2 — DELETE USING visibility: only delete rows the
        // policy-subject session can see (a hidden row is silently skipped).
        let rls_del;
        let stmt = match self.rls_write_using_predicate(&stmt.table, spg_storage::PolicyCmd::Delete)
        {
            Some(pred) => {
                let mut s = stmt.clone();
                s.where_ = and_optional_predicates(s.where_.take(), Some(pred));
                rls_del = s;
                &rls_del
            }
            None => stmt,
        };
        // v7.39 (round 139/141) — DO INSTEAD NOTHING rules narrow the DELETE.
        // Unconditional → AND a constant FALSE (deletes nothing). Conditional
        // (WHERE over OLD) → AND `COALESCE(NOT(cond), TRUE)` so only rows the
        // rule does not block are deleted. Either way the normal path runs so the
        // `DELETE n` tag / RETURNING stay byte-identical. A RETURNING on a fully
        // (unconditionally) suppressed statement is rejected as PG does.
        // v7.39 (round 333, V59) — as the caller wrote it; the conditional
        // instead-command action runs against THESE rows.
        let unnarrowed_del = stmt;
        let rule_blocked_del;
        let del_block = if self.rule_blocks_statement(&stmt.table, "DELETE") {
            if stmt.returning.is_some() {
                return Err(crate::rules::rule_returning_error("DELETE", &stmt.table));
            }
            Some(spg_sql::ast::Expr::Literal(spg_sql::ast::Literal::Bool(
                false,
            )))
        } else {
            self.conditional_block_predicate(&stmt.table, "DELETE", &[])?
        };
        let stmt = if let Some(pred) = del_block {
            let mut s = stmt.clone();
            s.where_ = and_optional_predicates(s.where_.take(), Some(pred));
            rule_blocked_del = s;
            &rule_blocked_del
        } else {
            stmt
        };
        // v7.39 (round 140/142) — rule-command forms. DO INSTEAD <command>
        // replaces the DELETE (original op never runs, tag `DELETE 0`); DO ALSO
        // runs the real delete first, then the commands. Both bind OLD per
        // matching row. The guard bounds a rule → delete cycle.
        if !self.rule_rewrite_active {
            let instead_del = self.instead_command_rules(&stmt.table, "DELETE");
            // v7.39 (round 333, V59) — see the UPDATE path: unconditional
            // replaces the statement, conditional only claims its own rows.
            let (uncond, cond): (Vec<_>, Vec<_>) = instead_del
                .into_iter()
                .partition(|r| r.when_condition.is_empty());
            if !uncond.is_empty() {
                let mut all = uncond;
                all.extend(cond);
                return self.exec_delete_instead_command(unnarrowed_del, all, cancel);
            }
            if !cond.is_empty() {
                let (columns, old_rows) =
                    self.scan_relation_rows(&unnarrowed_del.table, &unnarrowed_del.where_, cancel)?;
                let rows: Vec<(Option<Row<'static>>, Option<Row<'static>>)> =
                    old_rows.into_iter().map(|r| (None, Some(r))).collect();
                self.run_also_rules(&cond, &columns, &rows, cancel)?;
            }
            let also_del = self.also_rules(&stmt.table, "DELETE");
            if !also_del.is_empty() {
                return self.exec_delete_with_also(stmt, also_del, cancel);
            }
        }
        // v7.39 (round 137, Phase 2) — INSTEAD OF DELETE trigger on the target
        // view fires per matching view row instead of the auto-updatable
        // redirect.
        let iof_del = self.snapshot_row_triggers(&stmt.table, "DELETE", "INSTEAD OF");
        if !iof_del.is_empty() {
            return self.exec_delete_view_instead_of(stmt, iof_del, cancel);
        }
        // v7.37.19 (19.13) — auto-updatable view redirect. v7.38 (P6.46) — a
        // view WHERE is AND-ed onto the caller's so only rows visible through
        // the view are deleted.
        // v7.39 (round 267) — the view exists but is not auto-updatable.
        // Without this the write fell through to the base-table lookup and
        // reported `relation "<view>" does not exist`, which is not merely
        // the wrong wording — it denies the existence of an object the
        // catalog plainly has.
        if let Err(reason) = view_redirect_checked(self.active_catalog(), &stmt.table) {
            if self.active_catalog().has_view(&stmt.table) {
                return Err(view_not_updatable_error(
                    &stmt.table,
                    &DELETE_VERB,
                    reason,
                    false,
                ));
            }
        }
        if let Some(vr) = view_redirect_to_simple_base(self.active_catalog(), &stmt.table) {
            // DELETE removes rows; there is no post-image to check, so
            // WITH CHECK OPTION does not apply. The composed WHERE (all nested
            // levels AND-ed) still restricts which base rows are visible.
            let mut rewritten = stmt.clone();
            // v7.39 (round 133) — column-renamed view: rewrite the WHERE's view
            // columns to base columns before AND-ing the view WHERE. Round 154
            // — a computed column READ substitutes its defining expression.
            if !vr.col_map.is_empty() || !vr.computed.is_empty() {
                let map: alloc::collections::BTreeMap<String, String> =
                    vr.col_map.iter().cloned().collect();
                let cmap: alloc::collections::BTreeMap<String, Expr> = vr
                    .computed
                    .iter()
                    .map(|c| (c.name.clone(), c.def.clone()))
                    .collect();
                if let Some(w) = &mut rewritten.where_ {
                    rewrite_view_refs_to_base(w, &map, &cmap, None);
                }
                // v7.39 (round 134) — rewrite RETURNING view cols → base cols.
                if let Some(ret) = &rewritten.returning {
                    rewritten.returning = Some(rewrite_view_returning_items(
                        ret,
                        &vr.col_map,
                        &vr.computed,
                        &vr.view_cols,
                    ));
                }
            }
            rewritten.table = vr.base;
            rewritten.where_ = and_optional_predicates(vr.where_at_base, rewritten.where_);
            return self.exec_delete_cancel(&rewritten, cancel);
        }
        // v7.37 D.46 — DELETE on a partition parent fans out to every child;
        // the parent table holds no rows of its own, so a parent-targeted DELETE
        // would otherwise silently affect nothing. Each child DELETE re-evaluates
        // the same WHERE against that child's rows (and recurses for sub-partitions,
        // since a child is not itself a parent unless further partitioned).
        // v7.39 (round 646) — an INHERITANCE parent fans out the same way,
        // plus itself. Round 645 refused this rather than answer half of
        // it; what makes the parent expressible as a term is `only`,
        // which arrived with this round — without it, running the
        // statement on the parent re-enters this fan-out forever.
        //
        // `ONLY` on the incoming statement means the caller asked for
        // the parent alone, so neither parent descends.
        // The extra test lives INSIDE the branch, not beside it. Round
        // 646 first wrote `let inherit_fanout = …` at the top of this
        // function — one statement, evaluated on every UPDATE and DELETE
        // — and `SELECT count(*) FROM d WHERE g BETWEEN 10 AND 20` went
        // 5.9 ms to 97 ms, reproduced outside the panel. Nothing about
        // that query comes near here. Rounds 641, 643 and 644 met the
        // same wall from their own directions; what a function's BODY
        // holds is a codegen decision, and the cold side of a branch is
        // not the body.
        if !stmt.only
            && (crate::partition::is_partition_parent(self.active_catalog(), &stmt.table)
                || crate::partition::has_inheritance_children(self.active_catalog(), &stmt.table))
        {
            let inherit_fanout =
                !crate::partition::is_partition_parent(self.active_catalog(), &stmt.table);
            let mut children =
                crate::partition::children_of_parent(self.active_catalog(), &stmt.table);
            if inherit_fanout {
                // The parent's own rows are a term too — as ONLY, so the
                // recursive call stops here.
                children.push(stmt.table.clone());
            }
            let mut total_affected = 0usize;
            let mut ret_columns: Option<Vec<ColumnSchema>> = None;
            let mut ret_rows: Vec<Row<'static>> = Vec::new();
            for child in children {
                let mut child_stmt = stmt.clone();
                child_stmt.only = child == stmt.table;
                child_stmt.table = child;
                match self.exec_delete_cancel(&child_stmt, cancel)? {
                    QueryResult::CommandOk { affected, .. } => total_affected += affected,
                    QueryResult::Rows { columns, rows } => {
                        total_affected += rows.len();
                        ret_columns = Some(columns);
                        ret_rows.extend(rows);
                    }
                }
            }
            return Ok(match ret_columns {
                // DELETE … RETURNING: merge every child's returned rows.
                Some(columns) => QueryResult::Rows {
                    columns,
                    rows: ret_rows,
                },
                None => QueryResult::CommandOk {
                    affected: total_affected,
                    modified_catalog: true,
                },
            });
        }
        // v7.12.5 — snapshot BEFORE/AFTER DELETE row triggers + the
        // session FTS config before the mut borrow (same shape as
        // INSERT / UPDATE).
        let before_delete_triggers = self.snapshot_row_triggers(&stmt.table, "DELETE", "BEFORE");
        let after_delete_triggers = self.snapshot_row_triggers(&stmt.table, "DELETE", "AFTER");
        let trigger_session_cfg: Option<String> = self
            .sess()
            .session_params
            .get("default_text_search_config")
            .cloned();
        // v5.2.3: PK-targeted DELETE → first retire any cold-tier
        // locator for the key. The cold row body stays in the
        // segment (becoming shadowed garbage that a future
        // compaction pass reclaims) but the index no longer
        // resolves it. The shadow count contributes to the
        // affected total; the subsequent hot walk handles any hot
        // rows for the same key.
        let mut cold_shadow_count: usize = 0;
        if let Some(w) = &stmt.where_ {
            let schema_cols = self
                .active_catalog()
                .get_written(&stmt.table, stmt.table_qualified)
                .ok_or_else(|| {
                    EngineError::Storage(StorageError::TableNotFound {
                        name: stmt.table.clone(),
                    })
                })?
                .schema()
                .columns
                .clone();
            if let Some((col_pos, key)) = try_pk_predicate(
                w,
                &schema_cols,
                stmt.table.as_str(),
                self.sess().speaks_mysql,
                // v7.38.18 (S2) — this table's database collation.
                self.active_catalog()
                    .get_written(stmt.table.as_str(), stmt.table_qualified)
                    .map_or("C", spg_storage::Table::db_collation),
            ) && let Some(idx_name) = self
                .active_catalog()
                .get_written(&stmt.table, stmt.table_qualified)
                .and_then(|t| t.index_on(col_pos).map(|i| i.name.clone()))
            {
                cold_shadow_count = self
                    .active_catalog_mut()
                    .shadow_cold_row(&stmt.table, &idx_name, &key)
                    .unwrap_or(0);
            } else {
                // v7.36 (cold-tier coverage) — DELETE with a non-PK
                // WHERE on a cold-bearing table previously missed
                // cold-tier matching rows. Walk each cold row, eval
                // WHERE against it, and shadow the matching PK keys
                // (retiring the cold-tier index entries; the row
                // body becomes shadowed garbage that compaction
                // reclaims).
                let pre_shadow_keys: Vec<spg_storage::IndexKey> = {
                    let mut keys = Vec::new();
                    // v7.39 (round 456) — `has_cold_rows_fast()` first.
                    //
                    // A profile of a range-predicated DELETE put 57.8% of
                    // self-time in `count_cold_locators`, which walks every
                    // (key, locator) pair of every BTree index — O(table) —
                    // to answer a question that is only ever asked as
                    // "> 0". That is the whole of this shape's cost scaling
                    // with table size: a one-row range DELETE costs 0.024 ms
                    // at 10k rows and 1.220 ms at 200k, while the same
                    // delete by equality (which never reaches here) stays at
                    // 0.006 ms.
                    //
                    // `has_cold_rows_fast` is the O(1) predicate v7.36 added
                    // for exactly this, and its own doc comment says the
                    // O(N) walk is "unsuitable per join stage". It is
                    // conservative — true when the cached count is stale —
                    // so it short-circuits rather than replaces: the exact
                    // walk still runs whenever cold rows might exist, and
                    // the answer is unchanged.
                    if let Some(t) = self
                        .active_catalog()
                        .get_written(&stmt.table, stmt.table_qualified)
                        && t.has_cold_rows_fast()
                        && t.count_cold_locators() > 0
                    {
                        // v7.39 (round 524) — the cold-row scan evaluates the
                        // same predicate as the hot path and must read the
                        // same session.
                        let cold_sess = self.dml_session();
                        let ctx = eval::EvalContext::new(
                            &schema_cols,
                            Some(stmt.alias.as_deref().unwrap_or(stmt.table.as_str())),
                        )
                        .with_session(&cold_sess);
                        for (key, row) in
                            crate::constraints::iter_cold_rows_with_pk_key(self.active_catalog(), t)
                        {
                            let cond = eval::eval_expr(w, &row, &ctx).map_err(EngineError::Eval)?;
                            if crate::eval::predicate_is_true(&cond, "WHERE", ctx.mysql_dialect)? {
                                keys.push(key);
                            }
                        }
                    }
                    keys
                };
                if !pre_shadow_keys.is_empty()
                    && let Some(idx_name) = self
                        .active_catalog()
                        .get_written(&stmt.table, stmt.table_qualified)
                        .and_then(crate::constraints::pk_btree_index_name)
                {
                    for key in pre_shadow_keys {
                        cold_shadow_count += self
                            .active_catalog_mut()
                            .shadow_cold_row(&stmt.table, &idx_name, &key)
                            .unwrap_or(0);
                    }
                }
            }
        }

        // v7.37.17 (Phase E2) — a cold-tier shadow is a PHYSICAL index
        // edit inside the tx's shadow catalog, not a versioned row
        // write; the RC rebase cannot re-express it. Poison the rebase
        // so this tx keeps its frozen view (never loses the shadow).
        if cold_shadow_count > 0 && self.own_open_tx().is_some() {
            self.poison_tx_rebase();
        }
        // v7.12.1 — cache the session FTS config as an owned
        // String before the mutable table borrow below; the
        // ctx-builder then references it via `as_deref` so the
        // immutable read of `session_params` doesn't conflict
        // with the mut borrow chain.
        let ts_cfg: Option<String> = self
            .session_param("default_text_search_config")
            .map(String::from);
        // A WHERE containing subqueries (DELETE … USING lowers to
        // EXISTS) cannot evaluate inside the &mut walk below — the
        // correlated resolver re-enters the engine read path.
        // Resolve the matching hot positions up front, immutably.
        let subquery_hits: Option<Vec<usize>> = if stmt
            .where_
            .as_ref()
            .is_some_and(|w| crate::subquery::expr_has_subquery(w))
        {
            let w = stmt.where_.as_ref().expect("guarded above");
            let table = self
                .active_catalog()
                .get_written(&stmt.table, stmt.table_qualified)
                .ok_or_else(|| {
                    EngineError::Storage(StorageError::TableNotFound {
                        name: stmt.table.clone(),
                    })
                })?;
            let schema_cols: Vec<ColumnSchema> = table.schema().columns.clone();
            // v7.39 (read01 round 54) — carry the catalog (see above).
            let cat_for_ctx = self.active_catalog().clone();
            // v7.39 (round 524) — with the session, like UPDATE's.
            let sess = self.dml_session();
            let ctx = EvalContext::new(
                &schema_cols,
                Some(stmt.alias.as_deref().unwrap_or(stmt.table.as_str())),
            )
            .with_default_text_search_config(ts_cfg.as_deref())
            .with_catalog(&cat_for_ctx)
            .with_session(&sess);
            // v7.37.16 (gate-on inventory) — visibility gate, same as
            // the main walk below: a tombstoned version must not be
            // re-targeted. No-op under gate-off.
            let snap = self.current_snapshot();
            let mut hits: Vec<usize> = Vec::new();
            for i in 0..table.row_count() {
                if i.is_multiple_of(256) {
                    cancel.check()?;
                }
                if !table.is_row_visible(i, &snap) {
                    continue;
                }
                let Some(row) = table.rows().get(i) else {
                    continue;
                };
                let cond = self.eval_expr_with_correlated(w, row, &ctx, cancel, None)?;
                if crate::eval::predicate_is_true(&cond, "WHERE", ctx.mysql_dialect)? {
                    hits.push(i);
                }
            }
            Some(hits)
        } else {
            None
        };
        // v7.37.16 — snapshot for the DELETE target walk, taken BEFORE
        // the &mut table borrow below (current_snapshot needs &self).
        let scan_snapshot = self.current_snapshot();
        // v7.37.16 — old-row snapshot need, decided before the &mut
        // borrow too (reads the catalog): FK children, row triggers, or
        // RETURNING are the only consumers of `to_delete_rows`.
        let need_old_rows = !before_delete_triggers.is_empty()
            || !after_delete_triggers.is_empty()
            || stmt.returning.is_some()
            || crate::constraints::any_fk_child_references(self.active_catalog(), &stmt.table);
        // v7.39 (read01 round 54) — carry the catalog. Without it an
        // `m = 'happy'::mood` (or ::regclass / composite / domain) in an
        // UPDATE / DELETE WHERE failed outright with "unsupported cast target
        // `::mood`" — the same SELECT worked. The clone shares the tables
        // (Arc bumps); taken BEFORE the &mut borrow below and dropped
        // before the write, which would otherwise copy the shared table.
        let cat_for_ctx = self.active_catalog().clone();
        // v7.39 (round 432) — MySQL `DELETE … ORDER BY … [LIMIT n]`. Read the
        // session dialect BEFORE the &mut catalog borrow below, which makes
        // `self` unreachable for the rest of the scan. (DELETE's ctx, like
        // UPDATE's, does not thread the engine — a long-standing site.)
        let mysql_order_limit = if self.sess().speaks_mysql {
            stmt.order_limit.as_deref()
        } else {
            None
        };
        // 9.2.0 — the rows a first run matched, if this is a run after a
        // wait (`epq`); put back once the scan below lets go of `self`.
        let epq = self.take_epq_rows();
        // v7.39 (round 524) — with the session: `DELETE … WHERE
        // current_setting('app.tenant') = …` matched nothing.
        let sess = self.dml_session();
        let mysql_dialect = self.sess().speaks_mysql;
        let table = self
            .active_catalog_mut()
            .get_written_mut(&stmt.table, stmt.table_qualified)
            .ok_or_else(|| {
                EngineError::Storage(StorageError::TableNotFound {
                    name: stmt.table.clone(),
                })
            })?;
        // v7.39 (round 512) — `DELETE … WHERE ctid …`, the half of the dedup
        // idiom round 511 left out. The value comes from the candidate's own
        // position, which this loop already has; the column joins the schema
        // only when the predicate names it.
        let wants_ctid = stmt
            .where_
            .as_ref()
            .is_some_and(crate::select::expr_references_ctid);
        let mut schema_cols: Vec<ColumnSchema> = table.schema().columns.clone();
        if wants_ctid {
            schema_cols.push(ColumnSchema::new(
                alloc::string::String::from(crate::select::CTID_COLUMN),
                spg_storage::DataType::Text,
                false,
            ));
        }
        let schema_cols = schema_cols;
        let ctx = EvalContext::new(
            &schema_cols,
            Some(stmt.alias.as_deref().unwrap_or(stmt.table.as_str())),
        )
        .with_default_text_search_config(ts_cfg.as_deref())
        .with_catalog(&cat_for_ctx)
        .with_session(&sess);
        let mut positions: Vec<usize> = Vec::new();
        // v7.6.3 — collect every to-delete row's full Value tuple
        // alongside its position, so the FK enforcement pass can
        // run after the mut borrow drops.
        // v7.37.16 — only when `need_old_rows` (see above): a plain
        // DELETE on an unreferenced, trigger-free table skips ~1 ms of
        // per-row clones on a 10k-row delete; plan_fk_parent_deletions
        // early-returns on the empty rows slice.
        let mut to_delete_rows: Vec<Vec<Value<'static>>> = Vec::new();
        // v7.20 P4 — index seek (same shape as exec_update_cancel):
        // an equality WHERE on an indexed column narrows the walk
        // to the matching hot positions; the full WHERE still
        // re-evaluates per candidate. Downstream passes assume
        // ascending position order, so the seek result is sorted.
        let seek_positions: Option<Vec<usize>> = stmt.where_.as_ref().and_then(|w| {
            try_index_seek_positions(
                w,
                &schema_cols,
                table,
                stmt.table.as_str(),
                &scan_snapshot,
                mysql_dialect,
            )
        });
        let candidate_positions: Vec<usize> = match seek_positions {
            Some(mut list) => {
                list.sort_unstable();
                list
            }
            None => {
                // v7.39 (round 455) — a mutation that finds no usable index
                // walks the table, and PG counts those tuples: its
                // `pg_stat_user_tables.seq_tup_read` covers DML, not just
                // SELECT. SPG only reported from `scan_visible`, which the
                // mutation paths do not use, so an UPDATE or DELETE that
                // scanned every row reported reading none — measured in
                // round 454 with a deliberately unindexed predicate over
                // 50k rows, which came back 0.
                //
                // Silently-wrong monitoring for any write workload, and the
                // instrument the round-452 investigation needs to tell a
                // range mutation's seek from a scan.
                table.note_seq_scan();
                (0..table.row_count()).collect()
            }
        };
        // 9.2.0 — a run after a wait keeps only the rows its first run
        // matched, at their newest version (`epq`).
        let mut candidate_positions = candidate_positions;
        if let Some(epq) = &epq {
            epq.retain(table, &mut candidate_positions, |p| *p);
        }
        for (loop_n, &i) in candidate_positions.iter().enumerate() {
            if loop_n.is_multiple_of(256) {
                cancel.check()?;
            }
            // v7.37.16 (gate-on inventory) — a DELETE must not re-target
            // a tombstoned version (double-delete / doubled affected
            // counts under gate-on). No-op under gate-off.
            if !table.is_row_visible(i, &scan_snapshot) {
                continue;
            }
            let Some(row) = table.rows().get(i) else {
                continue;
            };
            // The extended row is for the PREDICATE only — `to_delete_rows`
            // below feeds RETURNING and the trigger walks, which expect the
            // table's own arity.
            let with_ctid;
            let where_row = if wants_ctid {
                let mut vals = row.values.clone();
                vals.push(Value::Tid(0, i as u32 + 1));
                with_ctid = spg_storage::Row::new(vals);
                &with_ctid
            } else {
                row
            };
            let keep = if let Some(hits) = &subquery_hits {
                hits.binary_search(&i).is_err()
            } else if let Some(w) = &stmt.where_ {
                let cond = eval::eval_expr(w, where_row, &ctx)?;
                !crate::eval::predicate_is_true(&cond, "WHERE", ctx.mysql_dialect)?
            } else {
                false
            };
            if !keep {
                positions.push(i);
                if need_old_rows {
                    to_delete_rows.push(row.values.clone());
                }
            }
        }
        // v7.39 (round 432) — MySQL `DELETE … ORDER BY … LIMIT n`: order the
        // MATCHED rows by the ORDER BY keys (evaluated on the pre-delete row),
        // keep the first `limit`, then restore position order — every pass
        // below (FK pairing, trigger walks, the apply loop) reads `positions`
        // assuming ascending row order. `to_delete_rows` is parallel to
        // `positions` when it is populated at all, so it moves in lockstep.
        if let Some(ol) = mysql_order_limit {
            if !ol.order_by.is_empty() {
                let mut keyed: Vec<(Vec<Value<'static>>, usize)> = positions
                    .iter()
                    .map(|&pos| {
                        let row = table
                            .rows()
                            .get(pos)
                            .expect("matched position was visible under scan_snapshot");
                        let keys: Vec<Value<'static>> = ol
                            .order_by
                            .iter()
                            .map(|o| eval::eval_expr(&o.expr, row, &ctx))
                            .collect::<Result<_, _>>()?;
                        Ok::<_, EngineError>((keys, pos))
                    })
                    .collect::<Result<_, _>>()?;
                keyed.sort_by(|a, b| {
                    for (k, o) in ol.order_by.iter().enumerate() {
                        let cmp = crate::order_by_value_cmp_in(
                            o.desc,
                            o.nulls_first,
                            &a.0[k],
                            &b.0[k],
                            true,
                        );
                        if cmp != core::cmp::Ordering::Equal {
                            return cmp;
                        }
                    }
                    core::cmp::Ordering::Equal
                });
                positions = keyed.into_iter().map(|(_, pos)| pos).collect();
            }
            if let Some(n) = ol.limit {
                positions.truncate(n as usize);
            }
            positions.sort_unstable();
            if need_old_rows {
                let kept: Vec<Vec<Value<'static>>> = positions
                    .iter()
                    .map(|&pos| {
                        table
                            .rows()
                            .get(pos)
                            .expect("kept position was matched above")
                            .values
                            .clone()
                    })
                    .collect();
                to_delete_rows = kept;
            }
        }
        // v7.6.3 / v7.6.4 — Stage 2: FK enforcement on the immutable
        // catalog. Release the mut borrow and run reverse-scan
        // against every child table whose FK targets this table.
        // RESTRICT / NoAction raise an error; CASCADE returns a
        // cascade plan that stage 3 applies after the primary delete.
        // SET NULL / SET DEFAULT remain Unsupported until v7.6.5.
        let _ = table;
        self.put_epq_rows(epq);
        // v7.12.5 — BEFORE DELETE row-level triggers. Each fires
        // with NEW=None / OLD=pre-delete row; RETURN OLD (or NEW)
        // = proceed, RETURN NULL = skip the row entirely. The
        // filter must run BEFORE the FK cascade plan so cascaded
        // child rows track the trigger's skip-decision on the
        // parent.
        // v7.12.7 — embedded SQL queue.
        let mut deferred_embedded: Vec<triggers::DeferredEmbeddedStmt> = Vec::new();
        let mut raised_notices: Vec<(crate::NoticeSeverity, alloc::string::String)> = Vec::new();
        if !before_delete_triggers.is_empty() {
            let mut filtered_positions: Vec<usize> = Vec::with_capacity(positions.len());
            let mut filtered_old_rows: Vec<Vec<Value<'static>>> =
                Vec::with_capacity(to_delete_rows.len());
            for (pos, old_vals) in positions.iter().zip(to_delete_rows.iter()) {
                let old_row = Row::new(old_vals.clone());
                let mut cancel_this = false;
                for (fd, when, tgname) in &before_delete_triggers {
                    if !triggers::trigger_when_holds(when, None, Some(&old_row), &schema_cols)? {
                        continue;
                    }
                    let raise_sink = triggers::NoticeSink::default();
                    let fired = triggers::fire_row_trigger(
                        fd,
                        None,
                        Some(&old_row),
                        &stmt.table,
                        &schema_cols,
                        &[],
                        trigger_session_cfg.as_deref(),
                        false,
                        &triggers::TgMeta {
                            op: "DELETE",
                            name: tgname,
                            level: "ROW",
                        },
                        Some(&raise_sink),
                    );
                    raised_notices.extend(raise_sink.into_inner());
                    let (outcome, deferred) =
                        fired.map_err(|e| crate::triggers::trigger_error_to_engine(e))?;
                    deferred_embedded.extend(deferred);
                    if matches!(outcome, triggers::TriggerOutcome::Skip) {
                        cancel_this = true;
                        break;
                    }
                }
                if !cancel_this {
                    filtered_positions.push(*pos);
                    filtered_old_rows.push(old_vals.clone());
                }
            }
            positions = filtered_positions;
            to_delete_rows = filtered_old_rows;
        }
        // 9.2.0 — released before the table is written. The copy shares
        // every table with the catalog it came from, so while it lived the
        // write below found the table shared and copied all of it — schema
        // and every index — to write one row (sentori's ingest: two of its
        // three UPDATEs did this on the UPDATE path, 1.8% of the transaction).
        drop(cat_for_ctx);
        let cascade_plan = match plan_fk_parent_deletions(
            self.active_catalog(),
            &stmt.table,
            &positions,
            &to_delete_rows,
            &self.check_snapshot(),
        )? {
            crate::constraints::ChildPlan::Steps(steps, removes) => {
                self.remove_fk_keys(removes)?;
                steps
            }
            crate::constraints::ChildPlan::Wait(w) => return Err(self.waiting_for(&w.0)),
        };
        // Stage 3a — apply each FK child step (SET NULL / SET
        // DEFAULT / CASCADE delete) before deleting the parent.
        // The plan is already ordered: nulls/defaults first, then
        // cascade deletes (so a row mutated and later deleted
        // surfaces as deleted — though v7.6.5 doesn't produce
        // that overlap today).
        for step in &cascade_plan {
            apply_fk_child_step(self.active_catalog_mut(), step)?;
        }
        // Stage 3b — actually delete the original target rows.
        // v7.37.15 Phase C — stamp xmax on each row's header with
        // the enclosing tx's version BEFORE the physical removal.
        // Fetch the version BEFORE the table mut borrow so we
        // don't double-mut self. Shared across the whole DELETE
        // statement so all tombstones commit atomically.
        let xmax = self.writer_version_for_current_stmt();
        let _ = xmax; // pre-fetched; consumed below
        // v7.37.15 (Phase C.3, step 4a) — read the in-place kill switch
        // before the table mut borrow. When on, DELETE tombstones the
        // rows (xmax stamped, kept physically present) instead of
        // physically removing them: the now-uniformly-gated readers
        // skip them and vacuum reclaims later, giving concurrent
        // snapshots a consistent view. Default OFF → legacy physical
        // delete, byte-for-byte unchanged.
        //
        // KNOWN follow-ups before this gate can flip in production
        // (see plan appendix B): (6) WAL redo capture for the tombstone
        // — `mark_row_deleted` does not record a RowChange, so gate-on
        // is in-memory-only until Epic W wires tombstone redo; (1)
        // unique/FK constraint checks must adopt MVCC/dirty-snapshot
        // semantics so a re-insert of a tombstoned key succeeds; (8)
        // cold-tier tombstoning via the cold overlay (step 6).
        let inplace = self.mvcc_inplace();
        // 7.38.1 S2.1 (MATRIX #20) — tuple locks on the DELETE targets
        // before anything mutates; same seam and same skip-gate as the
        // UPDATE side (see exec_update_cancel_inner).
        let dml_in_tx = self
            .current_tx
            .is_some_and(|tx| self.tx_catalogs.contains_key(&tx));
        if (dml_in_tx || self.shared.locks.lock().locked_row_count() > 0) && !positions.is_empty() {
            let (rel, rids): (
                spg_storage::row_header::RelId,
                Vec<spg_storage::row_header::RowId>,
            ) = {
                let t = self
                    .active_catalog()
                    .get_written(&stmt.table, stmt.table_qualified)
                    .ok_or_else(|| {
                        EngineError::Storage(StorageError::TableNotFound {
                            name: stmt.table.clone(),
                        })
                    })?;
                (
                    t.rel_id(),
                    positions
                        .iter()
                        .filter_map(|pos| t.rowids().get(*pos).copied())
                        .collect(),
                )
            };
            let who = self.lock_identity(xmax);
            if let Err(e) = self.lock_dml_rows(rel, &rids, crate::locks::LockMode::Exclusive, who) {
                if !dml_in_tx && !matches!(e, EngineError::LockWouldBlock) {
                    self.shared.locks.lock().release_all(who);
                }
                self.note_epq_rows(
                    &stmt.table,
                    stmt.table_qualified,
                    positions.iter().copied(),
                    &e,
                );
                return Err(e);
            }
        }
        if inplace
            && let Err(e) = self.targets_unstamped(
                &stmt.table,
                stmt.table_qualified,
                positions.iter().copied(),
                xmax,
            )
        {
            self.note_epq_rows(
                &stmt.table,
                stmt.table_qualified,
                positions.iter().copied(),
                &e,
            );
            return Err(e);
        }
        let table = self
            .active_catalog_mut()
            .get_written_mut(&stmt.table, stmt.table_qualified)
            .ok_or_else(|| {
                EngineError::Storage(StorageError::TableNotFound {
                    name: stmt.table.clone(),
                })
            })?;
        let affected = if inplace {
            // v7.37.15 (Epic W durable-tombstone slice) — stamp xmax
            // ONLY on the in-place path; the gate-off path below removes
            // the rows via `delete_rows` (which records
            // `RowChange::Delete`), so tombstoning there too would
            // double-log the deletion.
            // v7.37.16 — BATCH tombstone: one pass, ONE multi-rowid
            // `RowChange::Tombstone` redo record instead of one per row
            // (~800 ns/row on a 10k-row DELETE). The return value counts
            // rows NEWLY tombstoned — positions come from the
            // visibility-gated WHERE scan above, so every entry is a
            // live, visible row and the count equals the distinct
            // position count the per-row loop used to compute.
            for &pos in &positions {
                not_updated_concurrently(table, pos, xmax)?;
            }
            table.mark_rows_deleted(&positions, xmax) + cold_shadow_count
        } else {
            table.delete_rows(&positions) + cold_shadow_count
        };
        let _ = table;
        // v7.12.5 — AFTER DELETE row-level triggers fire post-write
        // with NEW=None / OLD=pre-delete row (each from the
        // already-snapshotted to_delete_rows). Return value is
        // ignored (matches PG AFTER semantics).
        if !after_delete_triggers.is_empty() {
            for old_vals in &to_delete_rows {
                let old_row = Row::new(old_vals.clone());
                for (fd, when, tgname) in &after_delete_triggers {
                    if !triggers::trigger_when_holds(when, None, Some(&old_row), &schema_cols)? {
                        continue;
                    }
                    let raise_sink = triggers::NoticeSink::default();
                    let fired = triggers::fire_row_trigger(
                        fd,
                        None,
                        Some(&old_row),
                        &stmt.table,
                        &schema_cols,
                        &[],
                        trigger_session_cfg.as_deref(),
                        true,
                        &triggers::TgMeta {
                            op: "DELETE",
                            name: tgname,
                            level: "ROW",
                        },
                        Some(&raise_sink),
                    );
                    raised_notices.extend(raise_sink.into_inner());
                    let (_outcome, deferred) =
                        fired.map_err(|e| crate::triggers::trigger_error_to_engine(e))?;
                    deferred_embedded.extend(deferred);
                }
            }
        }
        // v7.12.7 — drain trigger-emitted embedded SQL for this DELETE.
        self.queue_raised(raised_notices);
        self.execute_deferred_trigger_stmts(deferred_embedded, cancel)?;
        // v6.2.1 — auto-analyze modified-row tracking for DELETE.
        // This connection's slot, not the engine-wide predicate: with a
        // shared engine the global one is true while ANY connection has a
        // transaction open, and an autocommit write then went uncounted.
        // The table never crosses the analyze threshold, its statistics
        // stay stale, and the planner keeps choosing from them — measured
        // in round 796, 200 autocommit inserts counted as none.
        if self.catalog_change_is_committed() && affected > 0 {
            self.world
                .statistics
                .record_modifications(&stmt.table, affected as u64);
        }
        // v7.37.16 — autovacuum trigger (no-op gate-off / in-tx /
        // below the dead-row threshold).
        if affected > 0 {
            self.maybe_autovacuum(&stmt.table);
        }
        // v7.9.4 — RETURNING projection over the soon-to-be-gone
        // rows. `to_delete_rows` was snapshotted in stage 1 before
        // mutation, so the projection sees the pre-delete state
        // (matches PG semantics: DELETE RETURNING returns the row
        // as it was just before removal).
        if let Some(items) = &stmt.returning {
            // v7.39 (round 126) — DELETE: OLD = the deleted row (= default),
            // NEW = NULL (the row no longer exists).
            let old_for_returning = to_delete_rows.clone();
            // PG18 anchor: DELETE RETURNING projects the OLD tuple, whose
            // xmax is the deleting transaction — nonzero.
            let del_xmax = self.writer_version_for_current_stmt() as i64;
            let xmax_rows = alloc::vec![del_xmax; to_delete_rows.len()];
            return self.build_returning_rows_old_new(
                &stmt.table,
                stmt.alias.as_deref(),
                items,
                to_delete_rows,
                Some(old_for_returning),
                None,
                Some(xmax_rows),
            );
        }
        Ok(QueryResult::CommandOk {
            affected,
            modified_catalog: self.catalog_change_is_committed(),
        })
    }

    /// Snapshot the per-INSERT catalog state the row loop depends on,
    /// taken while the catalog is still immutably borrowable (before the
    /// `get_mut` window): the clock fn, BEFORE/AFTER row triggers + their
    /// session config, the column ENUM / SET variant lookups, and the
    /// AUTO_INCREMENT sequence floors.
    fn prepare_insert_snapshots(
        &mut self,
        table_name: &str,
    ) -> Result<InsertSnapshots, EngineError> {
        // v7.9.21 — snapshot the clock reading before the mut borrow on
        // the catalog opens; runtime DEFAULT eval needs it inside the
        // row hot loop.
        let clock = self.default_now_micros();
        // v7.12.4 — snapshot row-level triggers + their referenced
        // functions before the mut borrow on the catalog opens.
        // Cloned out so the row hot loop can fire them without
        // re-borrowing the catalog (which would conflict with
        // table.insert's mutable borrow).
        let before_insert_triggers = self.snapshot_row_triggers(table_name, "INSERT", "BEFORE");
        let after_insert_triggers = self.snapshot_row_triggers(table_name, "INSERT", "AFTER");
        let trigger_session_cfg: Option<alloc::string::String> = self
            .sess()
            .session_params
            .get("default_text_search_config")
            .cloned();
        // v7.17.0 Phase 1.4 — the column lookups are read BEFORE the
        // mutable borrow on the table opens: enum_types lives at the
        // catalog level, not the table. 9.2.0 — read from the table in
        // place: every INSERT cloned the whole column list to read these
        // three things from it.
        let (enum_label_lookup, set_variant_lookup, auto_sequences) = {
            let cat = self.active_catalog();
            let table = cat.get(table_name).ok_or_else(|| {
                EngineError::Storage(StorageError::TableNotFound {
                    name: String::from(table_name),
                })
            })?;
            let columns = &table.schema().columns;
            let enum_label_lookup: alloc::collections::BTreeMap<usize, Vec<String>> = columns
                .iter()
                .enumerate()
                .filter_map(|(i, col)| {
                    // v7.17.0 Phase 3.P0-36 — MySQL inline ENUM
                    // variant lists take priority over the PG
                    // catalog enum_types lookup (they're
                    // column-local and authoritative when set).
                    if let Some(inline) = &col.inline_enum_variants {
                        return Some((i, inline.clone()));
                    }
                    col.user_enum_type.as_ref().and_then(|ename| {
                        cat.enum_types().get(ename).map(|e| (i, e.labels.clone()))
                    })
                })
                .collect();
            // v7.17.0 Phase 3.P0-37 — MySQL inline SET variant lists.
            // Distinct from enum_label_lookup: SET validates that
            // every comma-separated token is in the variant list, and
            // canonicalises the cell to definition-order de-duped text.
            let set_variant_lookup: alloc::collections::BTreeMap<usize, Vec<String>> = columns
                .iter()
                .enumerate()
                .filter_map(|(i, col)| col.inline_set_variants.as_ref().map(|vs| (i, vs.clone())))
                .collect();
            // The counter each auto-increment column draws from; the name
            // does not change by creating the implicit sequence it names.
            let auto_sequences: Vec<(usize, String)> = columns
                .iter()
                .enumerate()
                .filter(|(_, col)| col.auto_increment)
                .map(|(i, col)| (i, column_counter_sequence(cat, table_name, col)))
                .collect();
            (enum_label_lookup, set_variant_lookup, auto_sequences)
        };
        // v7.29 (round-23a) - when the column's implicit sequence
        // exists (born on first nextval/setval address), a setval
        // above the table MAX moves the next auto-assigned id:
        // assign from max(table_max + 1, last_value + 1). Tables
        // whose sequence was never addressed keep the bare max+1
        // path (identical pre-7.29 behaviour, no lookup cost
        // beyond one map probe per auto column per statement).
        let mut seq_floors: alloc::collections::BTreeMap<usize, i64> =
            alloc::collections::BTreeMap::new();
        // 9.0.0 — PostgreSQL's nextval is a COUNTER: it does not consult
        // the table, so an explicit id does not move it. Measured on
        // 18.6, `INSERT (v); INSERT (id=50,v); INSERT (v); INSERT (v)`
        // hands out 1, 2, 3 where SPG handed out 1, 51, 52 — SPG derived
        // the next value from the table's MAX. The counter lives in the
        // column's implicit sequence, so it has to EXIST: born here, at
        // the first insert that needs it, seeded from the table's
        // current max so no value the table already holds is handed out
        // again. That one-time catch-up is what keeps an existing
        // database from colliding on the upgrade; after it, the
        // behaviour is PostgreSQL's.
        if !self.sess().speaks_mysql {
            for (_, seq_name) in &auto_sequences {
                self.ensure_implicit_sequence(seq_name);
            }
        }
        for (i, seq_name) in &auto_sequences {
            if let Some(sd) = self.active_catalog().sequence(seq_name) {
                // is_called=false (fresh RESTART / setval(_, false))
                // means the NEXT value is last_value itself.
                let floor = if sd.is_called {
                    sd.last_value + 1
                } else {
                    sd.last_value
                };
                seq_floors.insert(*i, floor);
            }
        }
        Ok(InsertSnapshots {
            clock,
            before_insert_triggers,
            after_insert_triggers,
            trigger_session_cfg,
            enum_label_lookup,
            set_variant_lookup,
            seq_floors,
        })
    }

    /// v7.39 (round 137) — INSERT through a view carrying an INSTEAD OF INSERT
    /// trigger: build a NEW row over the view's columns for each VALUES tuple and
    /// fire the trigger(s). The function body does the real write; no row is
    /// written to the view itself.
    fn exec_insert_view_instead_of(
        &mut self,
        stmt: &spg_sql::ast::InsertStatement,
        triggers_list: Vec<(
            spg_storage::FunctionDef,
            alloc::string::String,
            alloc::string::String,
        )>,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        let view_def = self
            .active_catalog()
            .views_all()
            .get(&stmt.table)
            .cloned()
            .ok_or_else(|| {
                EngineError::Storage(StorageError::TableNotFound {
                    name: stmt.table.clone(),
                })
            })?;
        let body = match spg_sql::parser::parse_statement(&view_def.body) {
            Ok(spg_sql::ast::Statement::Select(b)) => b,
            _ => {
                return Err(EngineError::Unsupported(
                    "INSTEAD OF: view body is not a SELECT".into(),
                ));
            }
        };
        let cols = self.view_output_columns(&body, &view_def.columns)?;
        let col_schemas: Vec<ColumnSchema> = cols
            .iter()
            .map(|(n, t)| ColumnSchema::new(n.clone(), *t, true))
            .collect();
        let trigger_cfg: Option<String> = self
            .sess()
            .session_params
            .get("default_text_search_config")
            .cloned();
        let eval_ctx = self.ev_ctx(&[], None);
        let empty = Row::new(Vec::new());
        let mut deferred_all: Vec<triggers::DeferredEmbeddedStmt> = Vec::new();
        let mut raised_notices: Vec<(crate::NoticeSeverity, alloc::string::String)> = Vec::new();
        let mut returned: Vec<Row<'static>> = Vec::new();
        let mut affected = 0usize;
        for tuple in &stmt.rows {
            let mut new_vals: Vec<Value<'static>> = alloc::vec![Value::Null; col_schemas.len()];
            match &stmt.columns {
                Some(names) => {
                    for (name, expr) in names.iter().zip(tuple) {
                        let pos = col_schemas
                            .iter()
                            .position(|c| &c.name == name)
                            .ok_or_else(|| {
                                EngineError::Eval(EvalError::ColumnNotFound {
                                    token: spg_sql::ast::SrcToken::NONE,
                                    name: name.clone(),
                                })
                            })?;
                        new_vals[pos] =
                            self.eval_expr_with_correlated(expr, &empty, &eval_ctx, cancel, None)?;
                    }
                }
                None => {
                    for (i, expr) in tuple.iter().enumerate() {
                        if let Some(slot) = new_vals.get_mut(i) {
                            *slot = self
                                .eval_expr_with_correlated(expr, &empty, &eval_ctx, cancel, None)?;
                        }
                    }
                }
            }
            // The row RETURNING projects over is the one the trigger returns
            // (chained through multiple INSTEAD OF triggers); RETURN NULL skips.
            let mut current = Row::new(new_vals);
            let mut skipped = false;
            for (fd, _when, tgname) in &triggers_list {
                let raise_sink = triggers::NoticeSink::default();
                let fired = triggers::fire_row_trigger(
                    fd,
                    Some(current.clone()),
                    None,
                    &stmt.table,
                    &col_schemas,
                    &[],
                    trigger_cfg.as_deref(),
                    false,
                    &triggers::TgMeta {
                        op: "INSERT",
                        name: tgname,
                        level: "ROW",
                    },
                    Some(&raise_sink),
                );
                raised_notices.extend(raise_sink.into_inner());
                let (outcome, deferred) =
                    fired.map_err(|e| crate::triggers::trigger_error_to_engine(e))?;
                deferred_all.extend(deferred);
                match outcome {
                    triggers::TriggerOutcome::Row(r) => current = r,
                    triggers::TriggerOutcome::Skip => {
                        skipped = true;
                        break;
                    }
                }
            }
            if !skipped {
                returned.push(current);
                affected += 1;
            }
        }
        self.queue_raised(raised_notices);
        self.execute_deferred_trigger_stmts(deferred_all, cancel)?;
        if let Some(items) = &stmt.returning {
            return self.project_instead_of_returning(items, &stmt.table, &col_schemas, &returned);
        }
        Ok(QueryResult::CommandOk {
            affected,
            modified_catalog: true,
        })
    }

    /// v7.39 (round 137, Phase 3) — project a RETURNING list over the rows an
    /// INSTEAD OF trigger returned (NEW for INSERT/UPDATE, OLD for DELETE). The
    /// items resolve against the view's column schema.
    fn project_instead_of_returning(
        &self,
        items: &[spg_sql::ast::SelectItem],
        view_name: &str,
        col_schemas: &[ColumnSchema],
        returned: &[Row<'static>],
    ) -> Result<QueryResult, EngineError> {
        let columns = self.derive_output_columns(items, col_schemas, view_name);
        let mut out: Vec<Row<'static>> = Vec::with_capacity(returned.len());
        for row in returned {
            out.push(self.project_row_simple(row, items, col_schemas, view_name)?);
        }
        Ok(QueryResult::Rows { columns, rows: out })
    }

    /// v7.39 (round 137/140) — materialise the OLD rows an UPDATE / DELETE
    /// targets: `SELECT * FROM <relation> [WHERE <pred>]`. Used both by the
    /// INSTEAD OF view path and by the DO ALSO rule wrapper (base tables).
    /// Returns the relation's output columns + the matching rows.
    fn scan_relation_rows(
        &self,
        view_name: &str,
        where_: &Option<spg_sql::ast::Expr>,
        cancel: CancelToken<'_>,
    ) -> Result<(Vec<ColumnSchema>, Vec<Row<'static>>), EngineError> {
        let sql = match where_ {
            Some(w) => alloc::format!("SELECT * FROM {view_name} WHERE {w}"),
            None => alloc::format!("SELECT * FROM {view_name}"),
        };
        let scan = match spg_sql::parser::parse_statement(&sql) {
            Ok(spg_sql::ast::Statement::Select(s)) => s,
            _ => {
                return Err(EngineError::Unsupported(
                    "INSTEAD OF: could not build the view scan".into(),
                ));
            }
        };
        match self.exec_select_cancel(&scan, cancel)? {
            QueryResult::Rows { columns, rows } => Ok((columns, rows)),
            _ => Err(EngineError::Unsupported(
                "INSTEAD OF: view scan did not return rows".into(),
            )),
        }
    }

    /// v7.39 (round 142) — a DELETE replaced by DO INSTEAD <command> rules: the
    /// matching rows are scanned only to bind OLD; the delete itself never runs.
    /// PG reports `DELETE 0` and rejects an outer RETURNING. The commands are
    /// full statements (they may themselves hit rules; the trigger-cascade
    /// recursion guard bounds a cycle).
    fn exec_delete_instead_command(
        &mut self,
        stmt: &spg_sql::ast::DeleteStatement,
        rules: Vec<spg_storage::RuleDef>,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        if stmt.returning.is_some() {
            return Err(crate::rules::rule_returning_error("DELETE", &stmt.table));
        }
        let (columns, old_rows) = self.scan_relation_rows(&stmt.table, &stmt.where_, cancel)?;
        let rows: Vec<(Option<Row<'static>>, Option<Row<'static>>)> =
            old_rows.into_iter().map(|r| (None, Some(r))).collect();
        self.run_also_rules(&rules, &columns, &rows, cancel)?;
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: self.catalog_change_is_committed(),
        })
    }

    /// v7.39 (round 142) — an UPDATE replaced by DO INSTEAD <command> rules:
    /// scan the matching rows for OLD, derive NEW from the SET assignments, and
    /// run the commands per row. The update itself never runs; PG reports
    /// `UPDATE 0` and rejects an outer RETURNING.
    fn exec_update_instead_command(
        &mut self,
        stmt: &spg_sql::ast::UpdateStatement,
        rules: Vec<spg_storage::RuleDef>,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        if stmt.returning.is_some() {
            return Err(crate::rules::rule_returning_error("UPDATE", &stmt.table));
        }
        let (columns, old_rows) = self.scan_relation_rows(&stmt.table, &stmt.where_, cancel)?;
        let mut pairs: Vec<(Option<Row<'static>>, Option<Row<'static>>)> =
            Vec::with_capacity(old_rows.len());
        {
            let ctx = self.ev_ctx(&columns, Some(&stmt.table));
            for old in &old_rows {
                let mut new_vals = old.values.clone();
                for (col, expr) in &stmt.assignments {
                    let pos = columns.iter().position(|c| &c.name == col).ok_or_else(|| {
                        EngineError::Eval(EvalError::ColumnNotFound {
                            token: spg_sql::ast::SrcToken::NONE,
                            name: col.clone(),
                        })
                    })?;
                    new_vals[pos] =
                        self.eval_expr_with_correlated(expr, old, &ctx, cancel, None)?;
                }
                pairs.push((Some(Row::new(new_vals)), Some(old.clone())));
            }
        }
        self.run_also_rules(&rules, &columns, &pairs, cancel)?;
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: self.catalog_change_is_committed(),
        })
    }

    /// v7.39 (round 333, V59) — run a conditional `DO INSTEAD <command>`
    /// rule's action for the rows it claims, WITHOUT suppressing the
    /// original statement. `build_also_rule_stmts` applies each rule's own
    /// WHERE per row, so a row the condition misses contributes nothing
    /// here and is left to the (already narrowed) original.
    fn run_update_instead_actions(
        &mut self,
        stmt: &spg_sql::ast::UpdateStatement,
        rules: &[spg_storage::RuleDef],
        cancel: CancelToken<'_>,
    ) -> Result<(), EngineError> {
        let (columns, old_rows) = self.scan_relation_rows(&stmt.table, &stmt.where_, cancel)?;
        let mut pairs: Vec<(Option<Row<'static>>, Option<Row<'static>>)> =
            Vec::with_capacity(old_rows.len());
        {
            let ctx = self.ev_ctx(&columns, Some(&stmt.table));
            for old in &old_rows {
                let mut new_vals = old.values.clone();
                for (col, expr) in &stmt.assignments {
                    let pos = columns.iter().position(|c| &c.name == col).ok_or_else(|| {
                        EngineError::Eval(EvalError::ColumnNotFound {
                            token: spg_sql::ast::SrcToken::NONE,
                            name: col.clone(),
                        })
                    })?;
                    new_vals[pos] =
                        self.eval_expr_with_correlated(expr, old, &ctx, cancel, None)?;
                }
                pairs.push((Some(Row::new(new_vals)), Some(old.clone())));
            }
        }
        self.run_also_rules(rules, &columns, &pairs, cancel)
    }

    /// v7.39 (round 140) — a DELETE carrying DO ALSO rules: capture the OLD rows
    /// first, run the real delete with rule rewrite suppressed, then fire each
    /// rule's command once per deleted row (OLD bound, no NEW).
    fn exec_delete_with_also(
        &mut self,
        stmt: &spg_sql::ast::DeleteStatement,
        also: Vec<spg_storage::RuleDef>,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        let (columns, old_rows) = self.scan_relation_rows(&stmt.table, &stmt.where_, cancel)?;
        self.rule_rewrite_active = true;
        let res = self.exec_delete_cancel(stmt, cancel);
        self.rule_rewrite_active = false;
        let res = res?;
        let rows: Vec<(Option<Row<'static>>, Option<Row<'static>>)> =
            old_rows.into_iter().map(|r| (None, Some(r))).collect();
        self.run_also_rules(&also, &columns, &rows, cancel)?;
        Ok(res)
    }

    /// v7.39 (round 140) — an UPDATE carrying DO ALSO rules: capture OLD, derive
    /// NEW per row by applying the SET assignments (mirroring the INSTEAD OF view
    /// path), run the real update with rule rewrite suppressed, then fire each
    /// rule's command once per updated row (OLD + NEW bound).
    fn exec_update_with_also(
        &mut self,
        stmt: &spg_sql::ast::UpdateStatement,
        also: Vec<spg_storage::RuleDef>,
        view_check: Option<ViewCheck>,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        let (columns, old_rows) = self.scan_relation_rows(&stmt.table, &stmt.where_, cancel)?;
        let mut pairs: Vec<(Option<Row<'static>>, Option<Row<'static>>)> =
            Vec::with_capacity(old_rows.len());
        {
            let ctx = self.ev_ctx(&columns, Some(&stmt.table));
            for old in &old_rows {
                let mut new_vals = old.values.clone();
                for (col, expr) in &stmt.assignments {
                    let pos = columns.iter().position(|c| &c.name == col).ok_or_else(|| {
                        EngineError::Eval(EvalError::ColumnNotFound {
                            token: spg_sql::ast::SrcToken::NONE,
                            name: col.clone(),
                        })
                    })?;
                    new_vals[pos] =
                        self.eval_expr_with_correlated(expr, old, &ctx, cancel, None)?;
                }
                pairs.push((Some(Row::new(new_vals)), Some(old.clone())));
            }
        }
        self.rule_rewrite_active = true;
        let res = self.exec_update_cancel_inner(stmt, view_check, cancel);
        self.rule_rewrite_active = false;
        let res = res?;
        self.run_also_rules(&also, &columns, &pairs, cancel)?;
        Ok(res)
    }

    /// v7.39 (round 137, Phase 2) — UPDATE through a view with an INSTEAD OF
    /// UPDATE trigger: scan the view for matching OLD rows, derive NEW per row by
    /// applying the SET assignments, and fire the trigger(s). The function body
    /// does the real write.
    fn exec_update_view_instead_of(
        &mut self,
        stmt: &spg_sql::ast::UpdateStatement,
        triggers_list: Vec<(
            spg_storage::FunctionDef,
            alloc::string::String,
            alloc::string::String,
        )>,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        let (columns, old_rows) = self.scan_relation_rows(&stmt.table, &stmt.where_, cancel)?;
        let trigger_cfg: Option<String> = self
            .sess()
            .session_params
            .get("default_text_search_config")
            .cloned();
        let mut deferred_all: Vec<triggers::DeferredEmbeddedStmt> = Vec::new();
        let mut raised_notices: Vec<(crate::NoticeSeverity, alloc::string::String)> = Vec::new();
        let mut returned: Vec<Row<'static>> = Vec::new();
        let mut affected = 0usize;
        {
            let ctx = self.ev_ctx(&columns, Some(&stmt.table));
            for old in &old_rows {
                // NEW = OLD with the SET assignments applied (assignments and
                // WHERE reference the view's columns).
                let mut new_vals = old.values.clone();
                for (col, expr) in &stmt.assignments {
                    let pos = columns.iter().position(|c| &c.name == col).ok_or_else(|| {
                        EngineError::Eval(EvalError::ColumnNotFound {
                            token: spg_sql::ast::SrcToken::NONE,
                            name: col.clone(),
                        })
                    })?;
                    new_vals[pos] =
                        self.eval_expr_with_correlated(expr, old, &ctx, cancel, None)?;
                }
                let mut current = Row::new(new_vals);
                let mut skipped = false;
                for (fd, _when, tgname) in &triggers_list {
                    let raise_sink = triggers::NoticeSink::default();
                    let fired = triggers::fire_row_trigger(
                        fd,
                        Some(current.clone()),
                        Some(old),
                        &stmt.table,
                        &columns,
                        &[],
                        trigger_cfg.as_deref(),
                        false,
                        &triggers::TgMeta {
                            op: "UPDATE",
                            name: tgname,
                            level: "ROW",
                        },
                        Some(&raise_sink),
                    );
                    raised_notices.extend(raise_sink.into_inner());
                    let (outcome, deferred) =
                        fired.map_err(|e| crate::triggers::trigger_error_to_engine(e))?;
                    deferred_all.extend(deferred);
                    match outcome {
                        triggers::TriggerOutcome::Row(r) => current = r,
                        triggers::TriggerOutcome::Skip => {
                            skipped = true;
                            break;
                        }
                    }
                }
                if !skipped {
                    returned.push(current);
                    affected += 1;
                }
            }
        }
        self.queue_raised(raised_notices);
        self.execute_deferred_trigger_stmts(deferred_all, cancel)?;
        if let Some(items) = &stmt.returning {
            return self.project_instead_of_returning(items, &stmt.table, &columns, &returned);
        }
        Ok(QueryResult::CommandOk {
            affected,
            modified_catalog: true,
        })
    }

    /// v7.39 (round 137, Phase 2) — DELETE through a view with an INSTEAD OF
    /// DELETE trigger: scan the view for matching OLD rows and fire the
    /// trigger(s) per row (OLD only).
    fn exec_delete_view_instead_of(
        &mut self,
        stmt: &spg_sql::ast::DeleteStatement,
        triggers_list: Vec<(
            spg_storage::FunctionDef,
            alloc::string::String,
            alloc::string::String,
        )>,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        let (columns, old_rows) = self.scan_relation_rows(&stmt.table, &stmt.where_, cancel)?;
        let trigger_cfg: Option<String> = self
            .sess()
            .session_params
            .get("default_text_search_config")
            .cloned();
        let mut deferred_all: Vec<triggers::DeferredEmbeddedStmt> = Vec::new();
        let mut raised_notices: Vec<(crate::NoticeSeverity, alloc::string::String)> = Vec::new();
        let mut returned: Vec<Row<'static>> = Vec::new();
        let mut affected = 0usize;
        for old in &old_rows {
            // RETURNING on DELETE projects the OLD row the trigger returns.
            let mut current = old.clone();
            let mut skipped = false;
            for (fd, _when, tgname) in &triggers_list {
                let raise_sink = triggers::NoticeSink::default();
                let fired = triggers::fire_row_trigger(
                    fd,
                    None,
                    Some(old),
                    &stmt.table,
                    &columns,
                    &[],
                    trigger_cfg.as_deref(),
                    false,
                    &triggers::TgMeta {
                        op: "DELETE",
                        name: tgname,
                        level: "ROW",
                    },
                    Some(&raise_sink),
                );
                raised_notices.extend(raise_sink.into_inner());
                let (outcome, deferred) =
                    fired.map_err(|e| crate::triggers::trigger_error_to_engine(e))?;
                deferred_all.extend(deferred);
                match outcome {
                    triggers::TriggerOutcome::Row(r) => current = r,
                    triggers::TriggerOutcome::Skip => {
                        skipped = true;
                        break;
                    }
                }
            }
            if !skipped {
                returned.push(current);
                affected += 1;
            }
        }
        self.queue_raised(raised_notices);
        self.execute_deferred_trigger_stmts(deferred_all, cancel)?;
        if let Some(items) = &stmt.returning {
            return self.project_instead_of_returning(items, &stmt.table, &columns, &returned);
        }
        Ok(QueryResult::CommandOk {
            affected,
            modified_catalog: true,
        })
    }

    pub(crate) fn exec_insert(
        &mut self,
        stmt: InsertStatement,
    ) -> Result<QueryResult, EngineError> {
        // v7.39 (SQLSTATE fidelity) — qualify a NOT NULL rejection
        // with the relation, PG's full 23502 form (the storage layer
        // that raises it has no table name).
        let table = stmt.table.clone();
        self.bump_table_change(&table);
        self.exec_insert_inner(stmt)
            .map_err(|e| enrich_not_null(e, &table))
    }

    fn exec_insert_inner(&mut self, mut stmt: InsertStatement) -> Result<QueryResult, EngineError> {
        // v7.39.2 — the session's dialect, read once here: the stored
        // generated columns are computed both before the row loop and again
        // inside `insert_parsed_rows`, which is a free fn holding the table's
        // mutable borrow and so cannot reach `self`.
        let insert_mysql_dialect = self.sess().speaks_mysql;
        // v7.37.43-T4.4 — writable CTE outer body: materialise every
        // leading WITH clause first (running any modifying CTE
        // bodies against the active catalog so their writes land
        // in the same transaction as the outer INSERT), then
        // execute the INSERT against an enriched catalog where
        // the CTE alias resolves to the materialised RETURNING
        // rows. Sentori 0065's
        //   WITH new_scopes AS (INSERT … RETURNING id, name)
        //   INSERT INTO org_identity_scopes …
        //     SELECT … FROM orgs o JOIN new_scopes …
        // is the exact shape we exercise here.
        if !stmt.ctes.is_empty() {
            return self.exec_insert_with_ctes(stmt);
        }
        // v7.17.0 Phase 1.1 — pre-resolve any nextval / currval /
        // setval calls against the catalog before the row loop. We
        // walk each tuple expression and replace matching
        // FunctionCall nodes with their concrete Literal. This
        // keeps `literal_expr_to_value` free of `&mut self` and
        // lets multi-row INSERT VALUES (… nextval('seq') …)
        // mint a separate sequence value per row.
        for tuple in &mut stmt.rows {
            for cell in tuple.iter_mut() {
                self.resolve_sequence_calls_in_expr(cell)?;
            }
        }
        // v7.39 (round 139) — unconditional DO INSTEAD NOTHING rule blocks the
        // INSERT. PG rejects a RETURNING on a suppressed statement; otherwise
        // drop every source row so the normal path inserts nothing (the
        // `INSERT 0 0` tag stays byte-identical).
        if self.rule_blocks_statement(&stmt.table, "INSERT") {
            if stmt.returning.is_some() {
                return Err(crate::rules::rule_returning_error("INSERT", &stmt.table));
            }
            stmt.rows.clear();
            stmt.select_source = None;
        }
        // v7.39 (round 137) — INSTEAD OF INSERT trigger on the target view: fire
        // the trigger per row instead of the auto-updatable redirect. The
        // function body does the real write. Takes precedence over redirect.
        let iof_triggers = self.snapshot_row_triggers(&stmt.table, "INSERT", "INSTEAD OF");
        if !iof_triggers.is_empty() {
            return self.exec_insert_view_instead_of(&stmt, iof_triggers, CancelToken::none());
        }
        // v7.37.19 (19.13) — auto-updatable view redirect.
        // INSERT INTO simple_view (cols) VALUES (...) rewrites to
        // INSERT INTO base_table (cols) VALUES (...) when the view
        // is a simple-query shape (SELECT col1, col2, ... FROM base
        // with no joins / WHERE / GROUP BY / aggregates / etc).
        // v7.38 (P6.46) — INSERT into a WHERE-view goes straight to the base;
        // the view's WHERE only filters reads (no WITH CHECK OPTION yet).
        // v7.39 (round 132) — WITH CHECK OPTION: an inserted row must satisfy
        // the view's WHERE. Captured here (view name = the pre-redirect table),
        // enforced below once the full base rows are assembled.
        let mut view_check: Option<ViewCheck> = None;
        // v7.39 (round 267) — the view exists but is not auto-updatable.
        // Without this the write fell through to the base-table lookup and
        // reported `relation "<view>" does not exist`, which is not merely
        // the wrong wording — it denies the existence of an object the
        // catalog plainly has.
        if let Err(reason) = view_redirect_checked(self.active_catalog(), &stmt.table) {
            if self.active_catalog().has_view(&stmt.table) {
                return Err(view_not_updatable_error(
                    &stmt.table,
                    &INSERT_VERB,
                    reason,
                    false,
                ));
            }
        }
        if let Some(vr) = view_redirect_to_simple_base(self.active_catalog(), &stmt.table) {
            let ViewRedirect {
                base,
                where_at_base: _,
                col_map,
                computed,
                view_cols,
                check_chain,
            } = vr;
            // v7.39 (round 154) — a computed view column is never a write
            // target (PG: "cannot insert into column … of view …").
            if let Some(cols) = &stmt.columns {
                for c in cols {
                    if let Some(cc) = computed.iter().find(|cc| cc.name == *c) {
                        return Err(view_computed_col_write_err(
                            "insert into",
                            &cc.origin_col,
                            &cc.origin_view,
                        ));
                    }
                }
            }
            let written_opt = self
                .active_catalog()
                .views_all()
                .get(&stmt.table)
                .map_or(0, |v| v.check_option);
            // v7.39 (round 152) — arm the check whenever any level of the
            // chain carries its own option too (PG, r152 probe P6).
            if written_opt != 0 || check_chain.iter().any(|(_, _, o)| *o != 0) {
                view_check = Some(ViewCheck {
                    written_opt,
                    chain: check_chain,
                });
            }
            // v7.39 (round 133) — column-renamed view: translate the target
            // column list to base columns. An explicit `(a, b)` list maps each
            // name; a positional insert becomes an explicit base-column list in
            // view-column order (so a subset / reordered view lands correctly).
            // Round 154 — with computed columns present the order comes from
            // `view_cols`: the first N view columns cover N positional values
            // (PG takes a short tuple, probe P12) and hitting a computed slot
            // errors.
            if !col_map.is_empty() || !computed.is_empty() {
                let map: alloc::collections::BTreeMap<String, String> =
                    col_map.iter().cloned().collect();
                match &mut stmt.columns {
                    Some(cols) => {
                        for c in cols.iter_mut() {
                            if let Some(b) = map.get(c) {
                                *c = b.clone();
                            }
                        }
                    }
                    None if computed.is_empty() => {
                        stmt.columns = Some(col_map.iter().map(|(_, b)| b.clone()).collect());
                    }
                    None => {
                        let n = stmt.rows.iter().map(Vec::len).max().unwrap_or(0);
                        let mut cols: Vec<String> = Vec::with_capacity(n);
                        for (view_col, base_col) in view_cols.iter().take(n) {
                            match base_col {
                                Some(b) => cols.push(b.clone()),
                                None => {
                                    let cc = computed
                                        .iter()
                                        .find(|cc| cc.name == *view_col)
                                        .expect("computed slot has an entry");
                                    return Err(view_computed_col_write_err(
                                        "insert into",
                                        &cc.origin_col,
                                        &cc.origin_view,
                                    ));
                                }
                            }
                        }
                        stmt.columns = Some(cols);
                    }
                }
                // v7.39 (round 134) — rewrite RETURNING view cols → base cols.
                if let Some(ret) = &stmt.returning {
                    stmt.returning = Some(rewrite_view_returning_items(
                        ret, &col_map, &computed, &view_cols,
                    ));
                }
            }
            stmt.table = base;
        }
        // v7.37.6-B(sentori Epic 2 P0)— route INSERTs that target
        // a partition parent down to the matching child(`Range`
        // half-open hit, fall back to `Default`). Sequence-resolution
        // and INSERT…SELECT desugar above run first so the per-tuple
        // routing sees fully literal expressions.
        if crate::partition::is_partition_parent(self.active_catalog(), &stmt.table)
            && stmt.select_source.is_none()
        {
            return self.exec_insert_route_partition_parent(stmt);
        }
        // v7.13.0 — `INSERT INTO t [(cols)] SELECT …` (mailrs
        // round-5 G4). Execute the inner SELECT first, then route
        // back through the regular VALUES code path with the
        // materialised rows.
        if let Some(select) = stmt.select_source.clone() {
            let select_result = self.exec_select_cancel(&select, CancelToken::none())?;
            let (rows, src_cols) = match select_result {
                QueryResult::Rows { rows, columns } => (rows, columns),
                other => {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "INSERT … SELECT: inner statement produced {other:?} instead of a row set"
                    )));
                }
            };
            let mut materialised: Vec<Vec<Expr>> = Vec::with_capacity(rows.len());
            for row in rows {
                let mut tuple: Vec<Expr> = Vec::with_capacity(row.values.len());
                for (vi, v) in row.values.into_iter().enumerate() {
                    // v7.39.13 — with the type the value came out of. See
                    // `value_to_literal_expr_permissive_typed`: without it
                    // an instant copied between two timestamptz columns
                    // lost its zone on the way through the literal.
                    tuple.push(crate::substitute::value_to_literal_expr_permissive_typed(
                        v,
                        src_cols.get(vi).map(|c| c.ty),
                    )?);
                }
                materialised.push(tuple);
            }
            let recurse = InsertStatement {
                table_qualified: false,
                ctes: Vec::new(),
                table: stmt.table,
                alias: stmt.alias,
                columns: stmt.columns,
                rows: materialised,
                select_source: None,
                on_conflict: stmt.on_conflict,
                returning: stmt.returning,
                overriding: stmt.overriding,
                // The materialised rows are still the IGNORE statement's.
                mysql_ignore: stmt.mysql_ignore,
            };
            return self.exec_insert(recurse);
        }
        // Snapshot everything the row loop needs from the catalog
        // before the mutable borrow below shadows it (clock, triggers,
        // enum/set variant lookups, sequence floors).
        let InsertSnapshots {
            clock,
            before_insert_triggers,
            after_insert_triggers,
            trigger_session_cfg,
            enum_label_lookup,
            set_variant_lookup,
            seq_floors,
        } = self.prepare_insert_snapshots(&stmt.table)?;
        // v7.39 (read01 round 55) — the catalog for user-named casts in VALUES.
        // Taken BEFORE the &mut borrow below (Catalog::clone is an Arc bump).
        let cat_for_insert = self.active_catalog().clone();
        let insert_mysql = self.sess().speaks_mysql;
        // v7.39 (round 470) — read before the &mut borrow below, same
        // reason `cat_for_insert` is.
        let insert_non_strict = insert_mysql && !self.sess().mysql_strict;
        // v7.39 (round 523) — read BEFORE the table borrow: the zone lives
        // in the session params, and `table` borrows self mutably.
        let session_zone = self.session_coercion();
        let insert_sess_bag = self.dml_session();
        // 9.2.0 (L1) — read, not written: the rows are built from the
        // schema; the write below borrows the table again. (Next to
        // readers the statement may not take it mutably at all.)
        let table = self
            .active_catalog()
            .get_written(&stmt.table, stmt.table_qualified)
            .ok_or_else(|| {
                EngineError::Storage(StorageError::TableNotFound {
                    name: stmt.table.clone(),
                })
            })?;
        // The columns outlive the table's borrow: the row loop takes the
        // table mutably while it reads them. 9.2.0 — shared, not copied
        // (see `Table::schema_shared`).
        let schema = table.schema_shared();
        let column_meta: &[ColumnSchema] = &schema.columns;
        let schema_cols_len = column_meta.len();
        let tuple_pos = build_tuple_pos(&stmt.columns, column_meta, &stmt.table)?;
        let expected_tuple_len = stmt.columns.as_ref().map_or(schema_cols_len, Vec::len);
        // v7.6.2 — snapshot this table's FK list before the
        // mutable-borrow window so we can run parent lookups
        // against the immutable catalog after parsing. Empty vec is
        // the no-FK fast path; clone cost is O(fks * arity) which
        // is < 100 ns for typical schemas.
        let fks = table.schema().foreign_keys.clone();
        // Stage 1 — parse + AUTO_INC + coerce all rows under the
        // (immutable) table borrow.
        let overriding = stmt.overriding;
        let mut first_auto: Option<i64> = None;
        // v7.40.11 — the OK packet's key, which includes an explicit one;
        // see `Engine::statement_insert_id`.
        let mut first_auto_key: Option<i64> = None;
        let mut auto_cursors_out: alloc::collections::BTreeMap<usize, i64> =
            alloc::collections::BTreeMap::new();
        // v7.38.18 (C12) — collected here, published to the session
        // after the statement so `SHOW WARNINGS` can read it.
        let mut stmt_warnings: Vec<crate::MysqlWarning> = Vec::new();
        let mut all_values = parse_insert_rows(
            table,
            Some(&cat_for_insert),
            stmt.rows,
            column_meta,
            &tuple_pos,
            expected_tuple_len,
            clock,
            &seq_floors,
            &enum_label_lookup,
            &set_variant_lookup,
            overriding,
            &mut first_auto,
            &mut first_auto_key,
            &mut auto_cursors_out,
            insert_mysql,
            // v7.39 (round 470) — `INSERT IGNORE` bends values, and so does
            // a non-strict `sql_mode`. Same conversion, different trigger.
            insert_mysql && stmt.mysql_ignore,
            insert_non_strict,
            session_zone.as_ref(),
            Some(&insert_sess_bag),
            &mut stmt_warnings,
        )?;
        // Stage 2 — FK enforcement on the immutable catalog.
        // Non-lexical lifetimes release the mutable borrow on
        // `table` here since stage 1 was the last use. The
        // parent-table lookup runs before any row is committed.
        let uniqueness = table.schema().uniqueness_constraints.clone();
        // v7.39 (round 210) — EXCLUDE constraints run alongside uniqueness on
        // the post-ON-CONFLICT row set.
        let exclusions = table.schema().exclusion_constraints.clone();
        let _ = table;
        // v7.39 (round 712) — a constraint that is DEFERRED right now sits
        // out the statement-time check; the COMMIT sweep (or a SET
        // CONSTRAINTS … IMMEDIATE) runs it instead. This is the enforcement
        // half of F08: a transient duplicate healed before COMMIT is a
        // legal PG sequence that used to fail here on the first INSERT.
        // (Placed after `table`'s borrow ends — the filter reads the
        // catalog again for the synthesised constraint name.)
        // v7.38.18 (C12) — into the STATEMENT's area, not the visible
        // one. `dispatch_stmt_inner` swaps it into view when the
        // statement ends, which is what makes a read return the
        // previous statement's warnings the way MySQL 9 does.
        // (Placed once the table borrow above is done.)
        self.sess_mut()
            .mysql_stmt_warnings
            .append(&mut stmt_warnings);
        // 9.2.0 — named through the active catalog: the transaction's copy
        // is empty for one that writes in place, so `SET CONSTRAINTS name`
        // could not find the constraint there.
        let deferred = self.uniques_deferred_now(&stmt.table);
        let uniqueness: Vec<_> = uniqueness
            .into_iter()
            .enumerate()
            .filter(|(i, _)| !deferred.get(*i).copied().unwrap_or(false))
            .map(|(_, uc)| uc)
            .collect();
        // v7.39 (round 347, M2) — MySQL's LAST_INSERT_ID() reports the
        // FIRST value this statement generated, and is left ALONE by a
        // statement that generated none (measured on MariaDB 11: an
        // explicit id, an UPDATE and an insert into a table with no
        // AUTO_INCREMENT column all leave it unchanged). Set once the
        // borrow on `table` is released.
        if let Some(v) = first_auto {
            self.sess()
                .last_insert_id
                .store(v, core::sync::atomic::Ordering::Relaxed);
        }
        if let Some(v) = first_auto_key {
            self.statement_insert_id
                .store(v, core::sync::atomic::Ordering::Relaxed);
        }
        // 9.0.0 — and the counter moves with the values handed out, so
        // the NEXT statement continues where this one stopped. Without
        // it the sequence would answer the same number again: the cursor
        // above is per-statement. MySQL keeps its table-derived rule.
        if !self.sess().speaks_mysql {
            for (i, next) in &auto_cursors_out {
                if let Some(col) = column_meta.get(*i) {
                    let seq_name = column_counter_sequence(self.active_catalog(), &stmt.table, col);
                    if self.active_catalog().has_sequence(&seq_name) {
                        let _ =
                            self.active_catalog_mut()
                                .sequence_set_value(&seq_name, next - 1, true);
                    }
                }
            }
        }
        // v7.37.7(sentori Epic 3 P1)— stored generated-column
        // evaluation runs AFTER ordinary INSERT values are coerced
        // (so the expression sees the materialised row)but BEFORE
        // FK / CHECK / UNIQUE so those guards reason about the
        // computed value the way they would for any literal column.
        apply_generated_stored_columns(column_meta, &mut all_values, insert_mysql_dialect)?;
        // v7.39 (round 141) — conditional DO INSTEAD NOTHING: drop the proposed
        // rows a rule's WHERE (over NEW = the post-default row) blocks, before any
        // constraint check, matching PG's query-rewrite ordering.
        let cond_ins = self.conditional_instead_nothing_rules(&stmt.table, "INSERT");
        // v7.39 (round 333, V59) — a conditional INSTEAD rule that carries a
        // COMMAND runs it for the rows it claims, and those rows are then
        // dropped from the original INSERT by the same filter that serves
        // the NOTHING form. Measured on PG 18.4: with `WHERE new.id < 0 DO
        // INSTEAD INSERT INTO q59 …`, inserting (1, -1, 2, -2) answers
        // `INSERT 0 2`, leaves 1 and 2 in the table and -1 / -2 in q59.
        {
            let cond_cmd: Vec<spg_storage::RuleDef> = cond_ins
                .iter()
                .filter(|r| !r.commands.is_empty())
                .cloned()
                .collect();
            if !cond_cmd.is_empty() {
                if stmt.returning.is_some() {
                    return Err(crate::rules::rule_returning_error("INSERT", &stmt.table));
                }
                // `build_also_rule_stmts` applies each rule's own WHERE per
                // row, so handing it every proposed row fires only the
                // claimed ones.
                let pairs: Vec<(Option<Row<'static>>, Option<Row<'static>>)> = all_values
                    .iter()
                    .map(|v| (Some(Row::new(v.clone())), None))
                    .collect();
                self.run_also_rules(&cond_cmd, column_meta, &pairs, CancelToken::none())?;
            }
        }
        if !cond_ins.is_empty() {
            let mut kept: Vec<Vec<Value<'static>>> = Vec::with_capacity(all_values.len());
            for row in all_values {
                let new_row = Row::new(row.clone());
                let mut blocked = false;
                for r in &cond_ins {
                    if triggers::trigger_when_holds(
                        &r.when_condition,
                        Some(&new_row),
                        None,
                        column_meta,
                    )? {
                        blocked = true;
                        break;
                    }
                }
                if !blocked {
                    kept.push(row);
                }
            }
            all_values = kept;
        }
        // v7.39 (round 142) — DO INSTEAD <command>: the original INSERT is
        // suppressed entirely (no constraint checks against this table — nothing
        // lands in it); the command runs once per proposed row with NEW = the
        // post-default tuple. PG reports the SOURCE row count in the tag
        // (`INSERT 0 n`) and rejects an outer RETURNING.
        let instead_ins: Vec<spg_storage::RuleDef> = self
            .instead_command_rules(&stmt.table, "INSERT")
            .into_iter()
            // v7.39 (round 333, V59) — only the UNCONDITIONAL ones replace
            // the statement; the conditional ones were handled above.
            .filter(|r| r.when_condition.is_empty())
            .collect();
        if !instead_ins.is_empty() {
            if stmt.returning.is_some() {
                return Err(crate::rules::rule_returning_error("INSERT", &stmt.table));
            }
            let n = all_values.len();
            let rows: Vec<(Option<Row<'static>>, Option<Row<'static>>)> = all_values
                .into_iter()
                .map(|v| (Some(Row::new(v)), None))
                .collect();
            self.run_also_rules(&instead_ins, column_meta, &rows, CancelToken::none())?;
            return Ok(QueryResult::CommandOk {
                affected: n,
                modified_catalog: self.catalog_change_is_committed(),
            });
        }
        // v7.39 (read01 round 117) — NOT NULL, checked pre-write over the fully
        // assembled rows so a violation aborts the whole statement (no partial
        // rows) and carries PG's `DETAIL: Failing row contains (...)`. Runs
        // before FK / CHECK, matching PG's not-null-first ordering.
        enforce_not_null(self.active_catalog(), &stmt.table, &all_values)?;
        if !fks.is_empty() {
            // v7.39 (round 288) — same split on the INSERT path.
            let now = self.immediate_fks(&fks);
            self.note_deferred_fk_rows(&stmt.table, &fks, &all_values);
            if !now.is_empty() {
                let found = enforce_fk_inserts(
                    self.active_catalog(),
                    &stmt.table,
                    &now,
                    &all_values,
                    self.sess().speaks_mysql,
                    &self.check_snapshot(),
                )?;
                self.wait_for_versions(&found.waits.0)?;
                self.rely_on_fk_keys(found.relies_on)?;
            }
        }
        // v7.13.0 — CHECK constraint enforcement (mailrs round-5 G3).
        // v7.39 (round 525) — with the session: a CHECK may name one.
        let check_sess = self.dml_session();
        enforce_check_constraints(
            self.active_catalog(),
            &stmt.table,
            &all_values,
            Some(&check_sess),
        )?;
        // v7.39 (RLS) Phase 2 — INSERT WITH CHECK: a policy-subject session's
        // new rows must satisfy the combined WITH CHECK predicate.
        self.rls_check_new_rows(
            &stmt.table,
            spg_storage::PolicyCmd::Insert,
            column_meta,
            &all_values,
        )?;
        // v7.39 (round 132) — WITH CHECK OPTION on the assembled base rows.
        if let Some(check) = &view_check {
            self.enforce_view_check(check, &all_values, column_meta, &stmt.table)?;
        }
        // NOTE (mailrs embed round-12): UNIQUE / PRIMARY KEY and
        // UNIQUE INDEX enforcement moved BELOW the ON CONFLICT
        // resolution pass. Running them first made every
        // `ON CONFLICT … DO UPDATE` upsert fail with a uniqueness
        // violation before the conflict handler could route the row
        // to an UPDATE — PG resolves the conflict action first and
        // only errors on rows no arbiter matched.
        // v7.9.8 / v7.9.9 — ON CONFLICT handling.
        //   - `DO NOTHING` filters `all_values` to non-conflicting
        //     rows + drops within-batch duplicates.
        //   - `DO UPDATE SET …` ALSO filters, but for each
        //     conflicting row it queues an UPDATE on the existing
        //     row using the incoming row's values as `EXCLUDED.*`.
        // 8.0.3 — before arbitrating, wait out any other transaction that
        // holds one of these keys uncommitted. PG gives a key to its first
        // writer; see `unique_wait`.
        self.wait_for_uncommitted_unique_keys(&stmt.table, &all_values, None)?;
        let (pending_updates, skipped_count) = match &stmt.on_conflict {
            Some(clause) => {
                let (kept, pending, skipped) = self.resolve_insert_on_conflict(
                    &stmt.table,
                    stmt.alias.as_deref(),
                    clause,
                    all_values,
                )?;
                all_values = kept;
                (pending, skipped)
            }
            None => (Vec::new(), 0usize),
        };
        // 8.0.3 — the upsert's UPDATE arm is an UPDATE, and it is held to
        // the table's unique rules like one.
        //
        // A plain `UPDATE` runs `enforce_unique_updates` and this arm did
        // not, so `ON CONFLICT (id) DO UPDATE SET k = 10` wrote a value
        // another row's UNIQUE `k` already held and the table ended up
        // violating its own constraint. Reported by sentori; identical on
        // every build back to 7.38.6, measured against PG 18.6:
        //
        //   CREATE TABLE t (id int PRIMARY KEY, k int UNIQUE);
        //   INSERT INTO t VALUES (1, 10), (2, 20);
        //   INSERT INTO t VALUES (2, 0) ON CONFLICT (id) DO UPDATE SET k = 10;
        //     PG 18.6   ERROR: duplicate key … "t_k_key", rows unchanged
        //     SPG       INSERT 0 1, rows (1,10) (2,10)
        //
        // Same check, same exclusion of each row's own pre-image, same
        // restriction to the columns that changed — one rule for both
        // spellings of an update.
        if !pending_updates.is_empty() {
            let mut changed_cols: hashbrown::HashSet<usize> = hashbrown::HashSet::new();
            for (_pos, new_vals, old_vals) in &pending_updates {
                for (i, (o, n)) in old_vals.iter().zip(new_vals.iter()).enumerate() {
                    if o != n {
                        changed_cols.insert(i);
                    }
                }
            }
            let planned: Vec<(usize, Vec<Value<'static>>)> = pending_updates
                .iter()
                .map(|(pos, new_vals, _)| (*pos, new_vals.clone()))
                .collect();
            // 9.2.0 — the DO UPDATE's new versions hold their keys (and
            // wait for a key another transaction holds), as an UPDATE's
            // do in `check_update_plan`. Found by a pin once the holders
            // of uncommitted keys had to claim them.
            let new_rows: Vec<Vec<Value<'static>>> =
                planned.iter().map(|(_, v)| v.clone()).collect();
            self.wait_for_uncommitted_unique_keys(&stmt.table, &new_rows, Some(&changed_cols))?;
            let deferred = self.uniques_deferred_now(&stmt.table);
            enforce_unique_updates(
                self.active_catalog(),
                &stmt.table,
                &planned,
                &changed_cols,
                &deferred,
                self.sess().speaks_mysql,
                &self.check_snapshot(),
            )?;
            let exclusions = self
                .active_catalog()
                .get_written(&stmt.table, stmt.table_qualified)
                .map(|t| t.schema().exclusion_constraints.clone())
                .unwrap_or_default();
            crate::constraints::enforce_exclusion_updates(
                self.active_catalog(),
                &stmt.table,
                &exclusions,
                &planned,
                &self.check_snapshot(),
            )?;
        }
        // v7.9.19 — composite UNIQUE / PRIMARY KEY enforcement.
        // v7.9.29 — CREATE UNIQUE INDEX [WHERE pred] enforcement.
        // Both run on the post-ON-CONFLICT row set: conflicting rows
        // already left `all_values` (DO NOTHING drop / DO UPDATE
        // reroute), so what remains must be genuinely unique.
        let mysql = self.sess().speaks_mysql;
        // v7.39 (round 427) — which MySQL upsert spelling produced the
        // DO UPDATE clause. Both lower onto the same AST; REPLACE is the one
        // whose assignment list is EMPTY (round 419's "take the incoming
        // row"). They charge an unchanged row differently, so the kind has
        // to reach `insert_parsed_rows`.
        let mysql_upsert_kind = if mysql {
            match stmt.on_conflict.as_ref().map(|c| &c.action) {
                Some(spg_sql::ast::OnConflictAction::Update { assignments, .. }) => {
                    Some(if assignments.is_empty() {
                        MysqlUpsertCount::Replace
                    } else {
                        MysqlUpsertCount::OnDuplicate
                    })
                }
                _ => None,
            }
        } else {
            None
        };
        enforce_uniqueness_inserts(
            self.active_catalog(),
            &stmt.table,
            &uniqueness,
            &all_values,
            mysql,
            &self.check_snapshot(),
        )?;
        enforce_unique_index_inserts(
            self.active_catalog(),
            &stmt.table,
            &all_values,
            mysql,
            &self.check_snapshot(),
        )?;
        crate::constraints::enforce_exclusion_inserts(
            self.active_catalog(),
            &stmt.table,
            &exclusions,
            &all_values,
            &self.check_snapshot(),
        )?;
        // v7.39 (round 140) — DO ALSO INSERT rules: capture the post-image rows
        // (RETURNING is forced on so defaults / sequences are reflected) and run
        // each rule's command per inserted row after the write completes.
        let also_ins = self.also_rules(&stmt.table, "INSERT");
        // v7.37.15 Phase C — pre-fetch the writer version BEFORE
        // the table mut borrow; otherwise the call below would
        // need &mut self while `table` already holds it. Shared
        // across every row this statement inserts (atomic commit
        // at the tx boundary).
        let xmin_for_stmt = self.writer_version_for_current_stmt();
        // v7.37.15 (Phase C.3, step 4b) — in-place kill switch for the
        // ON CONFLICT DO UPDATE tombstone+insert path, read before the
        // table mut borrow and threaded into insert_parsed_rows.
        let inplace_for_stmt = self.mvcc_inplace();
        // v7.39 (round 493) — the floor below which a deleted version is
        // invisible to everyone, read before the table mut borrow (it needs
        // `&self`) and published so the insert path can drop this key's dead
        // index entries while it already holds the posting list.
        //
        // Only under in-place MVCC: with the gate off a delete removes the
        // row physically and no dead versions exist to prune.
        let prune_horizon = self.version_prune_horizon();
        let functions = crate::expr_index::function_scope(self.active_catalog(), Some(&stmt.table));
        let mut raised_notices: Vec<(crate::NoticeSeverity, alloc::string::String)> = Vec::new();
        // 9.2.0 (L1c) — worked out next to readers: the rows go in under a
        // short latch on the table. See `latched_update`.
        // 9.2.0 — the rows ON CONFLICT DO UPDATE replaces; checked before
        // the first row is inserted. See `targets_not_updated_concurrently`.
        if inplace_for_stmt && !pending_updates.is_empty() {
            self.targets_unstamped(
                &stmt.table,
                stmt.table_qualified,
                pending_updates.iter().map(|(pos, _, _)| *pos),
                xmin_for_stmt,
            )?;
        }
        #[cfg(feature = "std")]
        if self.world.is_shared() && self.own_tx_in_place() {
            let fits = before_insert_triggers.is_empty()
                && after_insert_triggers.is_empty()
                && also_ins.is_empty()
                && exclusions.is_empty()
                && mysql_upsert_kind.is_none()
                && skipped_count == 0;
            let applied = self.insert_latched(
                &LatchedInsert {
                    table: &stmt.table,
                    qualified: stmt.table_qualified,
                    fits,
                    uniqueness: &uniqueness,
                    mysql,
                    functions: functions.as_ref(),
                    xmin: xmin_for_stmt,
                    inplace: inplace_for_stmt,
                    prune_horizon,
                    column_meta,
                    trigger_session_cfg: trigger_session_cfg.as_deref(),
                    returning: stmt.returning.is_some(),
                    mysql_dialect: insert_mysql_dialect,
                },
                all_values,
                pending_updates,
                &mut raised_notices,
            )?;
            return self.finish_insert(
                InsertTarget {
                    table: &stmt.table,
                    alias: stmt.alias.as_deref(),
                    returning: stmt.returning.as_ref(),
                },
                &also_ins,
                column_meta,
                raised_notices,
                applied,
            );
        }
        let table = self
            .active_catalog_mut()
            .get_written_mut(&stmt.table, stmt.table_qualified)
            .ok_or_else(|| {
                EngineError::Storage(StorageError::TableNotFound {
                    name: stmt.table.clone(),
                })
            })?;
        table.set_prune_horizon(prune_horizon);
        // Stage 3 — insert the surviving rows + fire row triggers under
        // a fresh mutable borrow, then apply queued ON CONFLICT updates.
        let applied = insert_parsed_rows(
            table,
            functions.as_ref(),
            xmin_for_stmt,
            // v7.39 (round 427) — MySQL's upsert row accounting. REPLACE
            // and ON DUPLICATE KEY UPDATE both lower onto the same
            // DO UPDATE clause; the parser distinguishes them by the
            // assignment list, which REPLACE leaves EMPTY ("take the
            // incoming row", round 419). They count an unchanged row
            // differently, so the distinction has to survive to here.
            mysql_upsert_kind,
            inplace_for_stmt,
            all_values,
            pending_updates,
            &before_insert_triggers,
            &after_insert_triggers,
            column_meta,
            &stmt.table,
            trigger_session_cfg.as_deref(),
            stmt.returning.is_some() || !also_ins.is_empty(),
            &mut raised_notices,
            insert_mysql_dialect,
        )?;
        let _ = skipped_count;
        // v7.12.7 — drop the table mut borrow and drain any
        // trigger-emitted embedded SQL queued during this INSERT.
        // The borrow has to release first because each deferred
        // stmt may UPDATE / INSERT / DELETE the same (or another)
        // table — including, in principle, this one.
        let _ = table;
        self.finish_insert(
            InsertTarget {
                table: &stmt.table,
                alias: stmt.alias.as_deref(),
                returning: stmt.returning.as_ref(),
            },
            &also_ins,
            column_meta,
            raised_notices,
            applied,
        )
    }

    /// What an INSERT does once its rows are in the table: the ON
    /// CONFLICT update pairs recorded, trigger SQL and DO ALSO rules run,
    /// RETURNING projected, the modified-row count kept.
    fn finish_insert(
        &mut self,
        stmt: InsertTarget<'_>,
        also_ins: &[spg_storage::RuleDef],
        column_meta: &[ColumnSchema],
        raised_notices: Vec<(crate::NoticeSeverity, alloc::string::String)>,
        applied: InsertApplied,
    ) -> Result<QueryResult, EngineError> {
        let (returning_rows, deferred_embedded, affected, oc_pairs, oc_old_images, oc_xmax) =
            applied;
        // v7.37.17 (E4 r3) — persist ON CONFLICT update pairs on the tx
        // (after the table borrow drops).
        self.record_update_pairs(stmt.table, oc_pairs);
        self.queue_raised(raised_notices);
        self.execute_deferred_trigger_stmts(deferred_embedded, CancelToken::none())?;
        // v7.39 (round 140) — fire DO ALSO INSERT rules per inserted row. NEW is
        // the post-image (defaults / sequences applied); there is no OLD.
        if !also_ins.is_empty() {
            let rows: Vec<(Option<Row<'static>>, Option<Row<'static>>)> = returning_rows
                .iter()
                .map(|v| (Some(Row::new(v.clone())), None))
                .collect();
            self.run_also_rules(also_ins, column_meta, &rows, CancelToken::none())?;
        }
        // v7.9.4/v7.9.9 — RETURNING streams the rows that ended
        // up in the table after this statement (insert or
        // post-update on conflict).
        if let Some(items) = stmt.returning {
            // v7.39 (round 126/129) — INSERT: NEW = the inserted-or-updated row
            // (= default). OLD is all-NULL for a plain insert and the pre-update
            // conflicting row for an ON CONFLICT DO UPDATE (r129 threads the
            // per-row OLD image out of insert_parsed_rows).
            let new_for_returning = returning_rows.clone();
            return self.build_returning_rows_old_new(
                stmt.table,
                stmt.alias,
                items,
                returning_rows,
                Some(oc_old_images),
                Some(new_for_returning),
                Some(oc_xmax),
            );
        }
        // v6.2.1 — auto-analyze: track per-table modified-row
        // counter so the background sweep can decide when to
        // re-ANALYZE. Cheap path on the autocommit-wrap hot loop
        // — one BTreeMap entry update per INSERT batch.
        // This connection's slot, not the engine-wide predicate: with a
        // shared engine the global one is true while ANY connection has a
        // transaction open, and an autocommit write then went uncounted.
        // The table never crosses the analyze threshold, its statistics
        // stay stale, and the planner keeps choosing from them — measured
        // in round 796, 200 autocommit inserts counted as none.
        if self.catalog_change_is_committed() && affected > 0 {
            self.world
                .statistics
                .record_modifications(stmt.table, affected as u64);
        }
        Ok(QueryResult::CommandOk {
            affected,
            modified_catalog: self.catalog_change_is_committed(),
        })
    }

    /// (ON CONFLICT) Resolve a `DO NOTHING` / `DO UPDATE` clause against
    /// the post-parse row set: drop or reroute conflicting rows, queue
    /// updates for the existing rows they collide with, and return the
    /// rows that survive to be inserted plus those queued updates.
    #[allow(clippy::type_complexity)]
    fn resolve_insert_on_conflict(
        &self,
        table_name: &str,
        alias: Option<&str>,
        clause: &spg_sql::ast::OnConflictClause,
        all_values: Vec<Vec<Value<'static>>>,
    ) -> Result<
        (
            Vec<Vec<Value<'static>>>,
            // (target_pos, new_row, old_row) — the pre-update row is the OLD
            // image for `RETURNING OLD.*` on the DO UPDATE path (v7.39 r129).
            Vec<(usize, Vec<Value<'static>>, Vec<Value<'static>>)>,
            usize,
        ),
        EngineError,
    > {
        let mut pending_updates: Vec<(usize, Vec<Value<'static>>, Vec<Value<'static>>)> =
            Vec::new();
        let mut skipped_count = 0usize;
        // v7.37.17 (17.6 siblings) — `ON CONFLICT ON CONSTRAINT
        // <name>` resolves the name to the constraint's columns via
        // the same synthetic naming convention pg_constraint
        // synthesises ({t}_pkey for the primary key, {t}_uniq{i}
        // for the i-th non-PK unique).
        let named_columns: Option<Vec<usize>> = if let Some(cname) = &clause.constraint_name {
            let table = self.active_catalog().get(table_name).ok_or_else(|| {
                spg_storage::StorageError::TableNotFound {
                    name: alloc::string::String::from(table_name),
                }
            })?;
            let schema = table.schema();
            let found = schema.uniqueness_constraints.iter().find(|uc| {
                crate::system_catalog::pg_unique_conname(table, uc, table_name)
                    .eq_ignore_ascii_case(cname)
            });
            Some(
                found
                    .ok_or_else(|| {
                        EngineError::Unsupported(alloc::format!(
                            "ON CONFLICT ON CONSTRAINT: no unique or primary key \
                             constraint named {cname:?} on table {table_name:?}"
                        ))
                    })?
                    .columns
                    .clone(),
            )
        } else {
            None
        };
        // v7.39 (round 240) — DO UPDATE has one row to find, so PG requires
        // an explicit conflict target for it (42601).
        if clause.target.is_empty()
            && named_columns.is_none()
            && !clause.mysql_lowered
            && matches!(clause.action, spg_sql::ast::OnConflictAction::Update { .. })
        {
            return Err(EngineError::Unsupported(
                "ON CONFLICT DO UPDATE requires inference specification or constraint name".into(),
            ));
        }
        let catalog = self.active_catalog();
        let arbiters = crate::constraints::on_conflict_arbiters(
            catalog,
            table_name,
            &clause.target,
            clause.index_where.as_ref(),
            named_columns,
        )?;
        let table =
            catalog
                .get(table_name)
                .ok_or_else(|| spg_storage::StorageError::TableNotFound {
                    name: alloc::string::String::from(table_name),
                })?;
        let mysql = self.in_mysql_dialect();
        // 9.0.0 — an expression-index arbiter reads its key through the
        // uniqueness check's own keyer, parsed once per statement.
        let mut keyers: Vec<
            Option<(
                &spg_storage::Index,
                crate::constraints::UniqueIndexKeyer<'_>,
            )>,
        > = Vec::with_capacity(arbiters.len());
        for a in &arbiters {
            keyers.push(match &a.key {
                crate::constraints::ArbiterKey::Index(name) => {
                    let idx = table
                        .indices()
                        .iter()
                        .find(|i| &i.name == name)
                        .ok_or_else(|| {
                            EngineError::Unsupported(alloc::format!(
                                "ON CONFLICT arbiter index {name:?} disappeared"
                            ))
                        })?;
                    Some((
                        idx,
                        crate::constraints::UniqueIndexKeyer::new(idx, table.schema(), mysql)?,
                    ))
                }
                crate::constraints::ArbiterKey::Columns(_) => None,
            });
        }
        let key_of =
            |ai: usize, values: &[Value<'static>]| -> Result<Vec<Value<'static>>, EngineError> {
                match (&arbiters[ai].key, &keyers[ai]) {
                    (crate::constraints::ArbiterKey::Columns(cols), _) => {
                        Ok(cols.iter().map(|&c| values[c].clone()).collect())
                    }
                    (crate::constraints::ArbiterKey::Index(_), Some((_, keyer))) => {
                        keyer.key_of(values)
                    }
                    (crate::constraints::ArbiterKey::Index(name), None) => {
                        Err(EngineError::Unsupported(alloc::format!(
                            "ON CONFLICT arbiter index {name:?} has no keyer"
                        )))
                    }
                }
            };
        // Is the incoming row in arbiter `ai`'s index at all?
        let in_index = |ai: usize, values: &[Value<'static>]| -> Result<bool, EngineError> {
            if let Some((_, keyer)) = &keyers[ai] {
                return keyer.participates(values);
            }
            Ok(match &arbiters[ai].predicate {
                Some(pred) => crate::constraints::row_satisfies_index_predicate(
                    catalog,
                    table_name,
                    pred,
                    &Row::new(values.to_vec()),
                ),
                None => true,
            })
        };
        let mut kept: Vec<Vec<Value<'static>>> = Vec::with_capacity(all_values.len());
        // Per-arbiter batch-local keys (a bare clause tracks several sets).
        let mut seen_keys: Vec<Vec<Vec<Value<'static>>>> = alloc::vec![Vec::new(); arbiters.len()];
        for values in all_values {
            // SQL spec: NULL in any conflict key part means "no conflict
            // possible" — UNLESS the constraint says NULLS NOT DISTINCT.
            let mut collides_with_table = false;
            let mut collides_with_batch = false;
            // Which arbiter hit, and the row it hit — the DO UPDATE row
            // lookup keys off it (a bare clause can have several).
            let mut hit_arbiter = 0usize;
            let mut hit_row: Option<usize> = None;
            let mut keys: Vec<Option<Vec<Value<'static>>>> = Vec::with_capacity(arbiters.len());
            for (ai, arbiter) in arbiters.iter().enumerate() {
                let kt = key_of(ai, &values)?;
                if (!arbiter.nnd && kt.iter().any(|v| matches!(v, Value::Null)))
                    || !in_index(ai, &values)?
                {
                    keys.push(None);
                    continue;
                }
                let first_hit = !collides_with_table && !collides_with_batch;
                match (&arbiter.key, &keyers[ai]) {
                    (crate::constraints::ArbiterKey::Columns(cols), _) => {
                        let refs: Vec<&Value> = kt.iter().collect();
                        if crate::constraints::on_conflict_keys_exist_where(
                            catalog,
                            table_name,
                            cols,
                            &refs,
                            arbiter.predicate.as_deref(),
                            &self.check_snapshot(),
                        ) {
                            if first_hit {
                                hit_arbiter = ai;
                            }
                            collides_with_table = true;
                        }
                    }
                    (crate::constraints::ArbiterKey::Index(_), Some((idx, keyer))) => {
                        match crate::constraints::index_arbiter_hit(
                            catalog,
                            table,
                            idx,
                            keyer,
                            &kt,
                            mysql,
                            &self.check_snapshot(),
                        )? {
                            crate::constraints::ArbiterHit::None => {}
                            hit => {
                                if first_hit {
                                    hit_arbiter = ai;
                                    if let crate::constraints::ArbiterHit::Hot(r) = hit {
                                        hit_row = Some(r);
                                    }
                                }
                                collides_with_table = true;
                            }
                        }
                    }
                    (crate::constraints::ArbiterKey::Index(_), None) => {}
                }
                if seen_keys[ai].iter().any(|k| k == &kt) {
                    if !collides_with_table && !collides_with_batch {
                        hit_arbiter = ai;
                    }
                    collides_with_batch = true;
                }
                keys.push(Some(kt));
            }
            let collides = collides_with_table || collides_with_batch;
            match (&clause.action, collides) {
                (_, false) => {
                    for (ai, key) in keys.into_iter().enumerate() {
                        if let Some(kt) = key {
                            seen_keys[ai].push(kt);
                        }
                    }
                    kept.push(values);
                }
                (spg_sql::ast::OnConflictAction::Nothing, true) => {
                    skipped_count += 1;
                }
                (
                    spg_sql::ast::OnConflictAction::Update {
                        assignments,
                        where_,
                    },
                    true,
                ) => {
                    // v7.38 (read01 sweep) — PG refuses to touch a row twice in
                    // one command (21000).
                    if collides_with_batch {
                        return Err(EngineError::Unsupported(
                            "ON CONFLICT DO UPDATE command cannot affect row a second time".into(),
                        ));
                    }
                    let key_tuple_owned = key_of(hit_arbiter, &values)?;
                    let target_pos = match (&arbiters[hit_arbiter].key, hit_row) {
                        (crate::constraints::ArbiterKey::Index(_), Some(r)) => Some(r),
                        (crate::constraints::ArbiterKey::Index(_), None) => None,
                        (crate::constraints::ArbiterKey::Columns(cols), _) => {
                            let refs: Vec<&Value> = key_tuple_owned.iter().collect();
                            lookup_row_position_by_keys(
                                catalog,
                                table_name,
                                cols,
                                &refs,
                                &self.check_snapshot(),
                            )
                        }
                    }
                    .ok_or_else(|| {
                        EngineError::Unsupported(
                            "ON CONFLICT DO UPDATE: conflict detected but row \
                                 position could not be resolved (cold-tier row?)"
                                .into(),
                        )
                    })?;
                    // Claim this key so a later duplicate in the same batch is
                    // caught above, on the arbiter that produced the hit.
                    seen_keys[hit_arbiter].push(key_tuple_owned);
                    // Snapshot the pre-update row: PG's `RETURNING OLD.*` on a
                    // DO UPDATE returns the conflicting row as it was BEFORE the
                    // update applied.
                    let old_row_vals: Vec<Value<'static>> = table
                        .rows()
                        .get(target_pos)
                        .map(|r| r.values.clone())
                        .unwrap_or_default();
                    // v7.39 (round 525) — with the session, like every
                    // other write path.
                    let oc_sess = self.dml_session();
                    let updated = apply_on_conflict_assignments(
                        catalog,
                        table_name,
                        alias,
                        target_pos,
                        &values,
                        assignments,
                        where_.as_ref(),
                        Some(&oc_sess),
                    )?;
                    if let Some(new_row) = updated {
                        pending_updates.push((target_pos, new_row, old_row_vals));
                    } else {
                        skipped_count += 1;
                    }
                }
            }
        }
        Ok((kept, pending_updates, skipped_count))
    }

    /// v7.37.6-B(sentori Epic 2 P0)— route an INSERT whose target
    /// is a `PartitionRole::Parent` table down to the matching
    /// children. Each tuple's partition-key value picks one child
    /// (first hit on a `Range` child, else the `Default` child if
    /// any). Tuples land in per-child buckets that are re-issued
    /// through `exec_insert` against the child's name; the parent
    /// table itself never receives rows. Returns the summed
    /// `Modified { affected }` count across all children.
    ///
    /// v7.37.6-B contract caveats:
    ///   * ON CONFLICT / RETURNING on a partition-parent insert are
    ///     not supported(parser still allows them, but the engine
    ///     surfaces `Unsupported` here). PG ≤ 11 had the same
    ///     restriction; sentori doesn't rely on either against the
    ///     `events_partitioned` / `spans` tables.
    ///   * Column lists are honoured: the partition-key column must
    ///     be present in the INSERT column list(or omitted via the
    ///     "full schema order" form), otherwise routing has nothing
    ///     to read.
    pub(crate) fn exec_insert_route_partition_parent(
        &mut self,
        stmt: InsertStatement,
    ) -> Result<QueryResult, EngineError> {
        use spg_storage::PartitionRole;
        // 9.0.0 — `RETURNING` and `ON CONFLICT` used to be refused here
        // ("route through the child explicitly"), which asks the caller
        // to know which partition a row lands in — the one thing
        // routing exists to answer. PostgreSQL 18.6 takes both.
        //
        // They change HOW the rows are routed, not whether: measured,
        // PG returns the RETURNING rows in the statement's ORIGINAL
        // tuple order, interleaved across partitions, and `ON CONFLICT
        // DO NOTHING` returns no row for a tuple it skipped. Bucketing
        // by child loses both — the order and the per-tuple
        // attribution — so those two run a tuple at a time, in order.
        // Everything else keeps the bucketed path, which is one
        // statement per child rather than one per row.
        let per_row = stmt.returning.is_some() || stmt.on_conflict.is_some();
        // Pull what we need from the parent + child catalog state
        // before any mutating call(per-child exec_insert below
        // takes &mut self).
        let parent_name = stmt.table.clone();
        let (parent_columns, key_position, parent_kind): (
            Vec<spg_storage::ColumnSchema>,
            usize,
            spg_storage::PartitionKind,
        ) = {
            let parent = self.active_catalog().get(&parent_name).ok_or_else(|| {
                EngineError::Storage(StorageError::TableNotFound {
                    name: parent_name.clone(),
                })
            })?;
            let cols = parent.schema().columns.clone();
            let (key_position, kind) = match &parent.schema().partition_role {
                Some(PartitionRole::Parent {
                    key_column_positions,
                    kind,
                    ..
                }) => (
                    *key_column_positions.first().ok_or_else(|| {
                        EngineError::Unsupported(alloc::format!(
                            "partition parent {parent_name:?} has empty key column list"
                        ))
                    })?,
                    *kind,
                ),
                _ => {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "INSERT routing: {parent_name:?} is not a partition parent"
                    )));
                }
            };
            (cols, key_position, kind)
        };
        // Map the user's INSERT column list back to a parent-schema
        // position. Missing list means "every column in schema
        // order" — common shape; sentori's
        // INSERT INTO events_partitioned (project_id, received_at,
        //   payload) VALUES (…) takes the explicit branch.
        let tuple_key_index: usize = match &stmt.columns {
            None => key_position,
            Some(col_list) => {
                let key_col_name = parent_columns[key_position].name.as_str();
                col_list
                    .iter()
                    .position(|c| c.as_str().eq_ignore_ascii_case(key_col_name))
                    .ok_or_else(|| {
                        EngineError::Unsupported(alloc::format!(
                            "INSERT INTO {parent_name:?}: partition key column \
                             {key_col_name:?} is not in the INSERT column list, \
                             so the engine cannot route the tuple to a child"
                        ))
                    })?
            }
        };
        // 9.0.0 — `ON CONFLICT DO UPDATE` refuses two tuples that would
        // affect the same row, and the per-row routing above would
        // otherwise turn the second into a legitimate update: each row
        // becomes its own statement, so the batch-local check the
        // single-table path runs never sees the pair.
        //
        // Measured on PostgreSQL 18.6, and SPG's own single-table path
        // already answers it: `ON CONFLICT DO UPDATE command cannot
        // affect row a second time`.
        //
        // Comparing the TARGET's key is enough: a partitioned table's
        // unique constraint must include every partition-key column
        // (PG refuses one that does not, and so does SPG since 9.0.0),
        // so two tuples sharing a key always route to one partition.
        if let Some(clause) = &stmt.on_conflict
            && matches!(clause.action, spg_sql::ast::OnConflictAction::Update { .. })
            && !clause.target.is_empty()
        {
            let positions: Option<Vec<usize>> = clause
                .target
                .iter()
                .map(|e| match &e.expr {
                    Expr::Column(c) if c.qualifier.is_none() => match &stmt.columns {
                        None => parent_columns
                            .iter()
                            .position(|col| col.name.eq_ignore_ascii_case(&c.name)),
                        Some(list) => list.iter().position(|n| n.eq_ignore_ascii_case(&c.name)),
                    },
                    _ => None,
                })
                .collect();
            if let Some(positions) = positions {
                let mut seen: Vec<Vec<Value<'static>>> = Vec::new();
                for tuple in &stmt.rows {
                    let key: Option<Vec<Value<'static>>> = positions
                        .iter()
                        .map(|p| {
                            tuple
                                .get(*p)
                                .cloned()
                                .and_then(|e| literal_expr_to_value(e).ok())
                        })
                        .collect();
                    let Some(key) = key else { continue };
                    if seen.contains(&key) {
                        return Err(EngineError::Unsupported(alloc::string::String::from(
                            "ON CONFLICT DO UPDATE command cannot affect row a second time",
                        )));
                    }
                    seen.push(key);
                }
            }
        }
        // Snapshot every child(name, role)so the per-row routing
        // loop only touches an immutable view of the catalog.
        let children = crate::partition::children_of_parent(self.active_catalog(), &parent_name);
        let mut range_children: Vec<(
            String,
            spg_storage::PartitionBound,
            spg_storage::PartitionBound,
        )> = Vec::new();
        // v7.37.16 (16.1) — LIST children: (name, accepted values).
        let mut list_children: Vec<(String, Vec<spg_storage::PartitionBound>)> = Vec::new();
        // v7.37.16 (16.2) — HASH children: (name, modulus, remainder).
        let mut hash_children: Vec<(String, u32, u32)> = Vec::new();
        let mut default_child: Option<String> = None;
        for child_name in &children {
            let Some(child) = self.active_catalog().get(child_name) else {
                continue;
            };
            match &child.schema().partition_role {
                Some(PartitionRole::Range { lower, upper, .. }) => {
                    range_children.push((child_name.clone(), lower.clone(), upper.clone()));
                }
                Some(PartitionRole::List { values, .. }) => {
                    list_children.push((child_name.clone(), values.clone()));
                }
                Some(PartitionRole::Hash {
                    modulus, remainder, ..
                }) => {
                    hash_children.push((child_name.clone(), *modulus, *remainder));
                }
                Some(PartitionRole::Default { .. }) => {
                    default_child = Some(child_name.clone());
                }
                _ => {}
            }
        }
        // Bucket tuples by destination child; preserve original row
        // order within each bucket so error messages reference the
        // tuple the user actually wrote.
        let mut buckets: alloc::collections::BTreeMap<String, Vec<Vec<Expr>>> =
            alloc::collections::BTreeMap::new();
        // The per-row path keeps the statement's own tuple order.
        let mut ordered: Vec<(String, Vec<Vec<Expr>>)> = Vec::new();
        for tuple in stmt.rows {
            if tuple.len() <= tuple_key_index {
                return Err(EngineError::Unsupported(alloc::format!(
                    "INSERT INTO {parent_name:?}: tuple has {} expressions, \
                     partition key index is {tuple_key_index} — column list / \
                     value list shape mismatch",
                    tuple.len()
                )));
            }
            let key_expr = tuple[tuple_key_index].clone();
            let key_value = literal_expr_to_value(key_expr)?;
            if matches!(key_value, Value::Null) {
                return Err(EngineError::Unsupported(alloc::format!(
                    "INSERT INTO {parent_name:?}: partition key value is \
                     NULL, but the partition key is NOT NULL"
                )));
            }
            let target = match parent_kind {
                spg_storage::PartitionKind::Range => {
                    // v7.37 D.45 — route by the key's actual type (int-family /
                    // DATE / TIMESTAMPTZ / TEXT), not a forced TIMESTAMPTZ coercion.
                    let key_bound =
                        crate::partition::value_to_bound(&key_value).ok_or_else(|| {
                            EngineError::Unsupported(alloc::format!(
                                "INSERT INTO {parent_name:?}: partition key value \
                             {key_value:?} is not a supported RANGE key type"
                            ))
                        })?;
                    range_children
                        .iter()
                        .find(|(_, lo, hi)| crate::partition::value_in_range(&key_bound, lo, hi))
                        .map(|(name, _, _)| name.clone())
                        .or_else(|| default_child.clone())
                        .ok_or_else(|| {
                            EngineError::Unsupported(alloc::format!(
                                // v7.39 (round 621) — PG's exact wording, which the row-movement
                                // differential reads.
                                "no partition of relation {parent_name:?} found for row"
                            ))
                        })?
                }
                // v7.37.16 (16.1) — LIST routing: pick the first
                // child whose values contains the key.
                spg_storage::PartitionKind::List => list_children
                    .iter()
                    .find(|(_, values)| values.iter().any(|b| b.equals_value(&key_value)))
                    .map(|(name, _)| name.clone())
                    .or_else(|| default_child.clone())
                    .ok_or_else(|| {
                        EngineError::Unsupported(alloc::format!(
                            // v7.39 (round 621) — PG's exact wording, which the row-movement
                            // differential reads.
                            "no partition of relation {parent_name:?} found for row"
                        ))
                    })?,
                // v7.37.16 (16.2) — HASH routing: hash(key) mod
                // modulus picks the child. All HASH siblings under
                // a parent share a single modulus (DDL gate).
                spg_storage::PartitionKind::Hash => {
                    let h = crate::partition::pg_compatible_hash(&key_value);
                    hash_children
                        .iter()
                        .find(|(_, m, r)| h.rem_euclid(u64::from(*m)) == u64::from(*r))
                        .map(|(name, _, _)| name.clone())
                        .or_else(|| default_child.clone())
                        .ok_or_else(|| {
                            EngineError::Unsupported(alloc::format!(
                                // v7.39 (round 621) — PG's exact wording, which the row-movement
                                // differential reads.
                                "no partition of relation {parent_name:?} found for row"
                            ))
                        })?
                }
            };
            if per_row {
                ordered.push((target, alloc::vec![tuple]));
            } else {
                buckets.entry(target).or_default().push(tuple);
            }
        }
        let mut total_affected: usize = 0;
        let mut returned_rows: Vec<spg_storage::Row<'static>> = Vec::new();
        let mut returned_columns: Option<Vec<spg_storage::ColumnSchema>> = None;
        let batches: Vec<(String, Vec<Vec<Expr>>)> = if per_row {
            ordered
        } else {
            buckets.into_iter().collect()
        };
        for (child_name, rows) in batches {
            let child_stmt = InsertStatement {
                table_qualified: false,
                ctes: Vec::new(),
                table: child_name,
                alias: stmt.alias.clone(),
                columns: stmt.columns.clone(),
                rows,
                select_source: None,
                on_conflict: stmt.on_conflict.clone(),
                returning: stmt.returning.clone(),
                overriding: stmt.overriding,
                // Routing a row to its partition keeps the statement's IGNORE.
                mysql_ignore: stmt.mysql_ignore,
            };
            match self.exec_insert(child_stmt)? {
                QueryResult::CommandOk { affected, .. } => total_affected += affected,
                QueryResult::Rows { columns, mut rows } => {
                    total_affected += rows.len();
                    returned_columns.get_or_insert(columns);
                    returned_rows.append(&mut rows);
                }
            }
        }
        if let Some(columns) = returned_columns {
            return Ok(QueryResult::Rows {
                columns,
                rows: returned_rows,
            });
        }
        Ok(QueryResult::CommandOk {
            affected: total_affected,
            modified_catalog: self.catalog_change_is_committed(),
        })
    }

    /// v7.37.43-T4.4 — execute an INSERT carrying leading `WITH cte
    /// AS (…)` clauses (PG writable CTE outer). Materialises every
    /// CTE through `materialise_ctes` (running any modifying CTE
    /// bodies against the active engine so their mutations land in
    /// the current transaction), then runs the outer INSERT
    /// against an enriched catalog where each CTE alias resolves
    /// to its materialised rows. We add CTE temp tables to the
    /// active catalog for the duration of the outer execution and
    /// drop them when done — keeping the writes from the outer
    /// INSERT on the original tables intact.
    pub(crate) fn exec_insert_with_ctes(
        &mut self,
        mut stmt: InsertStatement,
    ) -> Result<QueryResult, EngineError> {
        let cte_defs = core::mem::take(&mut stmt.ctes);
        self.guard_dml_target_not_cte(&stmt.table, &cte_defs)?;
        let mut outer_reads = alloc::collections::BTreeSet::new();
        collect_insert_reads(&stmt, &mut outer_reads);
        Self::guard_no_returning_cte_refs(&cte_defs, &outer_reads)?;
        let mut cte_defs = cte_defs;
        // v7.39 (round 157) — CTE-shadows-table on the write path: rename
        // the shadow temps and rewrite this statement's read references,
        // then re-verify nothing still reads the old name.
        let shadow_renames = self.resolve_cte_table_shadows(&mut cte_defs)?;
        if !shadow_renames.is_empty() {
            for (old, new) in &shadow_renames {
                rename_rel_in_insert(&mut stmt, old, new);
            }
            let mut reads = alloc::collections::BTreeSet::new();
            collect_insert_reads(&stmt, &mut reads);
            shadow_rename_leak_check(&shadow_renames, &reads)?;
        }
        self.run_with_cte_temps(&cte_defs, |engine| engine.exec_insert(stmt))
    }

    /// v7.39 (round 150) — PG rejects REFERENCING a data-modifying CTE
    /// that has no RETURNING clause at parse analysis ("WITH query
    /// \"d\" does not have a RETURNING clause", 0A000,
    /// parse_relation.c addRangeTableEntryForCTE): the alias has no
    /// result shape to scan. An unreferenced no-RETURNING body stays
    /// legal and still runs. Checked BEFORE any CTE materialises —
    /// PG errors before execution, so no side effect may land.
    fn guard_no_returning_cte_refs(
        ctes: &[spg_sql::ast::Cte],
        outer_reads: &alloc::collections::BTreeSet<String>,
    ) -> Result<(), EngineError> {
        for (i, cte) in ctes.iter().enumerate() {
            let no_returning = match &cte.body {
                spg_sql::ast::CteBody::Select(_) => continue,
                spg_sql::ast::CteBody::Insert(b) => b.returning.is_none(),
                spg_sql::ast::CteBody::Update(b) => b.returning.is_none(),
                spg_sql::ast::CteBody::Delete(b) => b.returning.is_none(),
                spg_sql::ast::CteBody::Merge(b) => b.returning.is_none(),
            };
            if !no_returning {
                continue;
            }
            let named = |t: &String| t.eq_ignore_ascii_case(&cte.name);
            let referenced = outer_reads.iter().any(named)
                || ctes.iter().enumerate().any(|(j, other)| {
                    if j == i {
                        return false;
                    }
                    let mut reads = alloc::collections::BTreeSet::new();
                    collect_cte_body_reads(&other.body, &mut reads);
                    reads.iter().any(named)
                });
            if referenced {
                return Err(EngineError::Unsupported(alloc::format!(
                    "WITH query \"{}\" does not have a RETURNING clause",
                    cte.name
                )));
            }
        }
        Ok(())
    }

    /// v7.39 (round 157) — write-path half of the CTE-shadows-table
    /// support (the read path is round 156): rename each shadowing CTE's
    /// temp to a fresh `__cte_shadow_*` name and rewrite the LATER
    /// sibling bodies' read references (the shadowing CTE's own
    /// non-recursive body keeps seeing the real table; a RECURSIVE
    /// self-reference renames — it is the CTE). Returns the rename
    /// pairs; the CALLER must rewrite the outer statement's reads and
    /// re-verify with `shadow_rename_leak_check`. Later bodies are
    /// verified here: a surviving old-name read means the rewriter
    /// missed a spot — fail honestly rather than read the table.
    fn resolve_cte_table_shadows(
        &self,
        ctes: &mut [spg_sql::ast::Cte],
    ) -> Result<alloc::vec::Vec<(String, String)>, EngineError> {
        let mut renames: alloc::vec::Vec<(usize, String, String)> = alloc::vec::Vec::new();
        for i in 0..ctes.len() {
            let old = ctes[i].name.clone();
            if self.active_catalog().get(&old).is_none() {
                continue;
            }
            let mut new = alloc::format!("__cte_shadow_{old}");
            let mut k = 0usize;
            while self.active_catalog().get(&new).is_some()
                || ctes.iter().any(|c| c.name.eq_ignore_ascii_case(&new))
            {
                k += 1;
                new = alloc::format!("__cte_shadow_{old}_{k}");
            }
            ctes[i].name = new.clone();
            if ctes[i].recursive {
                rename_rel_in_cte_body(&mut ctes[i].body, &old, &new);
            }
            for c in ctes.iter_mut().skip(i + 1) {
                if c.name.eq_ignore_ascii_case(&old) {
                    break;
                }
                rename_rel_in_cte_body(&mut c.body, &old, &new);
            }
            renames.push((i, old, new));
        }
        // Leak check over the later sibling bodies (the shadowing CTE's
        // own body and EARLIER bodies legitimately read the real table).
        for (i, old, _) in &renames {
            for c in ctes.iter().skip(i + 1) {
                let mut reads = alloc::collections::BTreeSet::new();
                collect_cte_body_reads(&c.body, &mut reads);
                if reads.iter().any(|t| t.eq_ignore_ascii_case(old)) {
                    return Err(cte_shadow_err(old));
                }
            }
        }
        Ok(renames.into_iter().map(|(_, o, n)| (o, n)).collect())
    }

    /// v7.39 (round 149) — PG resolves a DML target only against real
    /// relations, never a CTE of the same statement (`WITH c AS (…)
    /// DELETE FROM c` errors "relation \"c\" does not exist"). SPG's
    /// temp-table CTE machinery would otherwise resolve the target to
    /// the just-installed temp — the write lands there and vanishes
    /// when the statement ends. Must run BEFORE the temps install
    /// (the catalog probe distinguishes a real same-named table).
    fn guard_dml_target_not_cte(
        &self,
        target: &str,
        ctes: &[spg_sql::ast::Cte],
    ) -> Result<(), EngineError> {
        if ctes.iter().any(|c| c.name.eq_ignore_ascii_case(target))
            && self.active_catalog().get(target).is_none()
        {
            return Err(EngineError::Storage(
                spg_storage::StorageError::TableNotFound {
                    name: target.into(),
                },
            ));
        }
        Ok(())
    }

    /// v7.37.43-T4.4 — UPDATE counterpart of `exec_insert_with_ctes`.
    pub(crate) fn exec_update_with_ctes(
        &mut self,
        mut stmt: spg_sql::ast::UpdateStatement,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        let cte_defs = core::mem::take(&mut stmt.ctes);
        self.guard_dml_target_not_cte(&stmt.table, &cte_defs)?;
        let mut outer_reads = alloc::collections::BTreeSet::new();
        collect_update_reads(&stmt, &mut outer_reads);
        Self::guard_no_returning_cte_refs(&cte_defs, &outer_reads)?;
        let mut cte_defs = cte_defs;
        let shadow_renames = self.resolve_cte_table_shadows(&mut cte_defs)?;
        if !shadow_renames.is_empty() {
            for (old, new) in &shadow_renames {
                rename_rel_in_update(&mut stmt, old, new);
            }
            let mut reads = alloc::collections::BTreeSet::new();
            collect_update_reads(&stmt, &mut reads);
            shadow_rename_leak_check(&shadow_renames, &reads)?;
        }
        self.run_with_cte_temps(&cte_defs, |engine| {
            // v7.39 (round 157) — uncorrelated-subquery materialisation
            // for SET / WHERE runs HERE, after the CTE temps installed
            // (the dispatch-level pass skips statements with a WITH).
            for (_, e) in &mut stmt.assignments {
                engine.resolve_expr_subqueries(e, cancel)?;
            }
            if let Some(w) = &mut stmt.where_ {
                engine.resolve_expr_subqueries(w, cancel)?;
            }
            engine.exec_update_cancel(&stmt, cancel)
        })
    }

    /// SELECT with a data-modifying CTE body (`WITH d AS (DELETE …
    /// RETURNING …) SELECT … FROM d`) — the writes must land
    /// transactionally, so the outer SELECT routes through the
    /// same &mut temp-table machinery the DML outers use.
    pub(crate) fn exec_select_with_modifying_ctes(
        &mut self,
        mut stmt: spg_sql::ast::SelectStatement,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        let cte_defs = core::mem::take(&mut stmt.ctes);
        let mut outer_reads = alloc::collections::BTreeSet::new();
        crate::acl::collect_read_tables(&stmt, &mut outer_reads);
        Self::guard_no_returning_cte_refs(&cte_defs, &outer_reads)?;
        let mut cte_defs = cte_defs;
        let shadow_renames = self.resolve_cte_table_shadows(&mut cte_defs)?;
        if !shadow_renames.is_empty() {
            for (old, new) in &shadow_renames {
                rename_rel_in_select(&mut stmt, old, new);
            }
            let mut reads = alloc::collections::BTreeSet::new();
            crate::acl::collect_read_tables(&stmt, &mut reads);
            shadow_rename_leak_check(&shadow_renames, &reads)?;
        }
        self.run_with_cte_temps(&cte_defs, |engine| engine.exec_select_cancel(&stmt, cancel))
    }

    /// v7.39 (round 149) — MERGE counterpart of `exec_insert_with_ctes`.
    pub(crate) fn exec_merge_with_ctes(
        &mut self,
        mut stmt: spg_sql::ast::MergeStatement,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        let cte_defs = core::mem::take(&mut stmt.ctes);
        self.guard_dml_target_not_cte(&stmt.target, &cte_defs)?;
        let mut outer_reads = alloc::collections::BTreeSet::new();
        collect_merge_reads(&stmt, &mut outer_reads);
        Self::guard_no_returning_cte_refs(&cte_defs, &outer_reads)?;
        let mut cte_defs = cte_defs;
        let shadow_renames = self.resolve_cte_table_shadows(&mut cte_defs)?;
        if !shadow_renames.is_empty() {
            for (old, new) in &shadow_renames {
                rename_rel_in_merge(&mut stmt, old, new);
            }
            let mut reads = alloc::collections::BTreeSet::new();
            collect_merge_reads(&stmt, &mut reads);
            shadow_rename_leak_check(&shadow_renames, &reads)?;
        }
        self.run_with_cte_temps(&cte_defs, |engine| engine.exec_merge_cancel(&stmt, cancel))
    }

    /// v7.37.43-T4.4 — DELETE counterpart of `exec_insert_with_ctes`.
    pub(crate) fn exec_delete_with_ctes(
        &mut self,
        mut stmt: spg_sql::ast::DeleteStatement,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        let cte_defs = core::mem::take(&mut stmt.ctes);
        self.guard_dml_target_not_cte(&stmt.table, &cte_defs)?;
        let mut outer_reads = alloc::collections::BTreeSet::new();
        collect_delete_reads(&stmt, &mut outer_reads);
        Self::guard_no_returning_cte_refs(&cte_defs, &outer_reads)?;
        let mut cte_defs = cte_defs;
        let shadow_renames = self.resolve_cte_table_shadows(&mut cte_defs)?;
        if !shadow_renames.is_empty() {
            for (old, new) in &shadow_renames {
                rename_rel_in_delete(&mut stmt, old, new);
            }
            let mut reads = alloc::collections::BTreeSet::new();
            collect_delete_reads(&stmt, &mut reads);
            shadow_rename_leak_check(&shadow_renames, &reads)?;
        }
        self.run_with_cte_temps(&cte_defs, |engine| {
            // v7.39 (round 157) — see exec_update_with_ctes: the
            // uncorrelated-subquery pass runs after the temps install.
            if let Some(w) = &mut stmt.where_ {
                engine.resolve_expr_subqueries(w, cancel)?;
            }
            engine.exec_delete_cancel(&stmt, cancel)
        })
    }

    /// v7.37.43-T4.4 — install each CTE alias as a temp table on
    /// the active catalog (running modifying CTE bodies through
    /// `self` so writes land transactionally), execute the
    /// caller-supplied closure, then drop every CTE temp table
    /// regardless of success or failure (RAII-style cleanup
    /// keeps the catalog in a consistent shape after the outer
    /// statement returns).
    fn run_with_cte_temps<F>(
        &mut self,
        ctes: &[spg_sql::ast::Cte],
        body: F,
    ) -> Result<QueryResult, EngineError>
    where
        F: FnOnce(&mut Engine) -> Result<QueryResult, EngineError>,
    {
        // v7.39 (round 149) — a modifying CTE body's target must be a
        // real relation too, never a sibling CTE (PG: relation does
        // not exist). Checked before any temp installs so the catalog
        // probe still distinguishes a real same-named table.
        for cte in ctes {
            let body_target = match &cte.body {
                spg_sql::ast::CteBody::Select(_) => None,
                spg_sql::ast::CteBody::Insert(i) => Some(i.table.as_str()),
                spg_sql::ast::CteBody::Update(u) => Some(u.table.as_str()),
                spg_sql::ast::CteBody::Delete(d) => Some(d.table.as_str()),
                spg_sql::ast::CteBody::Merge(m) => Some(m.target.as_str()),
            };
            if let Some(t) = body_target {
                self.guard_dml_target_not_cte(t, ctes)?;
            }
        }
        // Phase 1 — execute / materialise each CTE in declaration
        // order, mutating self (real-table writes go through) and
        // capturing the rows that will populate the CTE alias.
        let mut installed: alloc::vec::Vec<String> = alloc::vec::Vec::with_capacity(ctes.len());
        for cte in ctes {
            if self.active_catalog().get(&cte.name).is_some() {
                self.drop_cte_temps(&installed);
                return Err(EngineError::Unsupported(alloc::format!(
                    "CTE name {:?} shadows an existing table; rename the CTE",
                    cte.name
                )));
            }
            let result = self.materialise_one_cte_to_temp(cte);
            let (columns, rows) = match result {
                Ok(out) => out,
                Err(e) => {
                    self.drop_cte_temps(&installed);
                    return Err(e);
                }
            };
            let inferred = crate::select::infer_column_types(&columns, &rows);
            let mut columns = inferred;
            if !cte.column_overrides.is_empty() {
                if cte.column_overrides.len() != columns.len() {
                    self.drop_cte_temps(&installed);
                    return Err(EngineError::Unsupported(alloc::format!(
                        "CTE {:?} column list has {} names but body returns {} columns",
                        cte.name,
                        cte.column_overrides.len(),
                        columns.len()
                    )));
                }
                for (col, name) in columns.iter_mut().zip(cte.column_overrides.iter()) {
                    col.name.clone_from(name);
                }
            }
            let schema = spg_storage::TableSchema::new(cte.name.clone(), columns);
            if let Err(e) = self.active_catalog_mut().create_table(schema) {
                self.drop_cte_temps(&installed);
                return Err(EngineError::Storage(e));
            }
            installed.push(cte.name.clone());
            let table = self
                .active_catalog_mut()
                .get_mut(&cte.name)
                .expect("just-created CTE temp must exist");
            for row in rows {
                if let Err(e) = table.insert(row) {
                    let installed_clone = installed.clone();
                    self.drop_cte_temps(&installed_clone);
                    return Err(EngineError::Storage(e));
                }
            }
        }
        // Phase 2 — execute the outer statement against the
        // enriched catalog.
        let outcome = body(self);
        // Phase 3 — drop CTE temp tables regardless of outcome.
        self.drop_cte_temps(&installed);
        outcome
    }

    fn drop_cte_temps(&mut self, names: &[String]) {
        for name in names {
            let _ = self.active_catalog_mut().drop_table(name);
        }
    }

    /// v7.37.43-T4.4 — materialise one CTE body, running any
    /// modifying statement against the active catalog and
    /// capturing the RETURNING projection.
    fn materialise_one_cte_to_temp(
        &mut self,
        cte: &spg_sql::ast::Cte,
    ) -> Result<
        (
            alloc::vec::Vec<spg_storage::ColumnSchema>,
            alloc::vec::Vec<Row<'static>>,
        ),
        EngineError,
    > {
        use spg_sql::ast::CteBody;
        let cancel = CancelToken::none();
        match &cte.body {
            CteBody::Select(s) if cte.recursive => {
                // Reuse the SELECT-side recursive helper by wrapping
                // through a synthetic Cte (CteBody::Select).
                let snapshot = self.active_catalog().clone();
                let synthetic = spg_sql::ast::Cte {
                    name: cte.name.clone(),
                    body: CteBody::Select(s.clone()),
                    recursive: true,
                    column_overrides: cte.column_overrides.clone(),
                    search: None,
                    cycle: None,
                };
                let (columns, rows) =
                    self.materialise_recursive_cte(&synthetic, &snapshot, cancel)?;
                Ok((columns, rows))
            }
            CteBody::Select(s) => {
                let result = self.exec_select_cancel(s, cancel)?;
                match result {
                    QueryResult::Rows { columns, rows } => Ok((columns, rows)),
                    other => Err(EngineError::Unsupported(alloc::format!(
                        "CTE {:?} SELECT body produced {other:?}",
                        cte.name
                    ))),
                }
            }
            CteBody::Insert(body) => {
                // round 151 — a WITH-headed body keeps its own ctes; the
                // body statement routes through its writable-CTE entry.
                let body = (**body).clone();
                let result = self.exec_insert(body)?;
                self.cte_returning_or_empty(&cte.name, result)
            }
            CteBody::Update(body) => {
                // round 151 — a WITH-headed body keeps its own ctes; the
                // body statement routes through its writable-CTE entry.
                let body = (**body).clone();
                let result = self.exec_update_cancel(&body, cancel)?;
                self.cte_returning_or_empty(&cte.name, result)
            }
            CteBody::Delete(body) => {
                // round 151 — a WITH-headed body keeps its own ctes; the
                // body statement routes through its writable-CTE entry.
                let body = (**body).clone();
                let result = self.exec_delete_cancel(&body, cancel)?;
                self.cte_returning_or_empty(&cte.name, result)
            }
            // v7.39 (round 149) — PG 17 allows MERGE as a CTE body;
            // without RETURNING the alias materialises empty, as with
            // the other data-modifying bodies.
            CteBody::Merge(body) => {
                // round 151 — a WITH-headed body keeps its own ctes; the
                // body statement routes through its writable-CTE entry.
                let body = (**body).clone();
                let result = self.exec_merge_cancel(&body, cancel)?;
                self.cte_returning_or_empty(&cte.name, result)
            }
        }
    }

    fn cte_returning_or_empty(
        &self,
        cte_name: &str,
        result: QueryResult,
    ) -> Result<
        (
            alloc::vec::Vec<spg_storage::ColumnSchema>,
            alloc::vec::Vec<Row<'static>>,
        ),
        EngineError,
    > {
        match result {
            QueryResult::Rows { columns, rows } => Ok((columns, rows)),
            QueryResult::CommandOk { .. } => {
                let placeholder = spg_storage::ColumnSchema::new(
                    alloc::format!("{cte_name}_returning_absent"),
                    spg_storage::DataType::Text,
                    true,
                );
                Ok((alloc::vec![placeholder], alloc::vec::Vec::new()))
            }
        }
    }
}

impl Engine {
    /// v7.9.4 — INSERT / UPDATE / DELETE RETURNING projector.
    /// Given the table name, the user-supplied projection items,
    /// and the mutated rows (post-insert / post-update values, or
    /// pre-delete snapshot), build a `QueryResult::Rows` whose
    /// schema describes the projected columns. Mailrs migration
    /// blocker #1.
    fn build_returning_rows(
        &self,
        table_name: &str,
        items: &[SelectItem],
        mutated_rows: Vec<Vec<Value<'static>>>,
    ) -> Result<QueryResult, EngineError> {
        self.build_returning_rows_old_new(table_name, None, items, mutated_rows, None, None, None)
    }

    /// v7.39 (read01 round 126) — RETURNING with optional `OLD.col` / `NEW.col`
    /// references (PG18). `default_rows` are the bare-column source (NEW for
    /// INSERT/UPDATE, OLD for DELETE); `old_rows` / `new_rows` back the `OLD.`
    /// / `NEW.` qualifiers (`None` = the row didn't exist on that side, so those
    /// columns read NULL — OLD for INSERT, NEW for DELETE). When no OLD/NEW
    /// reference is present this is the plain single-row projection.
    fn build_returning_rows_old_new(
        &self,
        table_name: &str,
        // v7.39 (round 241) — the target alias when the statement gave one:
        // the catalog lookup needs the real name, the expression qualifier
        // (and `alias.*` wildcards) the alias.
        alias: Option<&str>,
        items: &[SelectItem],
        default_rows: Vec<Vec<Value<'static>>>,
        old_rows: Option<Vec<Vec<Value<'static>>>>,
        new_rows: Option<Vec<Vec<Value<'static>>>>,
        // v7.38.2 (sentori report 5) — per-row value for a `xmax` reference in
        // the RETURNING list, PG's "was this row new" idiom:
        // `INSERT … ON CONFLICT DO UPDATE … RETURNING (xmax = 0) AS is_new`.
        // PG18 anchors (differential 2026-08-19): plain INSERT → 0, the
        // conflict-updated row → nonzero, UPDATE's new tuple → 0, DELETE's
        // old tuple → nonzero. SPG's in-place MVCC keeps live headers at
        // xmax = 0, so the caller synthesises the per-statement answer
        // (writer version for the nonzero cases). `None` = path without an
        // xmax context; a reference then reads 0, the fresh-row answer.
        xmax_per_row: Option<Vec<i64>>,
    ) -> Result<QueryResult, EngineError> {
        let table = self.active_catalog().get(table_name).ok_or_else(|| {
            EngineError::Storage(StorageError::TableNotFound {
                name: table_name.into(),
            })
        })?;
        let schema_cols = table.schema().columns.clone();
        // Output columns come from the ORIGINAL items: `derive_output_columns`
        // resolves `OLD.v` / `NEW.v` by name (ignoring the qualifier) to v's
        // name + type, matching PG.
        let qualifier = alias.unwrap_or(table_name);
        let mut columns = self.derive_output_columns(items, &schema_cols, qualifier);

        // Rewrite OLD./NEW. qualifiers to synthetic bare columns for value
        // resolution. If none appear, take the plain fast path.
        let mut items_rw = items.to_vec();
        let mut uses_old_new = false;
        for it in &mut items_rw {
            match it {
                SelectItem::Expr { expr, .. } => uses_old_new |= rewrite_returning_old_new(expr),
                // v7.39 (round 128) — `OLD.*` / `NEW.*` also need the synthetic
                // path (a plain `t.*` / `*` stays on the fast path).
                SelectItem::QualifiedWildcard(q) => {
                    let ql = q.to_ascii_lowercase();
                    uses_old_new |= ql == "old" || ql == "new";
                }
                SelectItem::Wildcard => {}
            }
        }
        // v7.38.2 (sentori report 5) — a `xmax` reference resolves to the
        // synthetic `__ret_xmax` column, unless the table really has a column
        // of that name (PG reserves it; if a user claimed it here, the user
        // column wins, matching the scan path's rule).
        let has_real_xmax = schema_cols
            .iter()
            .any(|c| c.name.eq_ignore_ascii_case("xmax"));
        let mut uses_xmax = false;
        if !has_real_xmax {
            for it in &mut items_rw {
                if let SelectItem::Expr { expr, .. } = it {
                    uses_xmax |= rewrite_returning_xmax(expr, qualifier);
                }
            }
            if uses_xmax {
                // PG names the bare system column "xmax" and types it as a
                // number; `derive_output_columns` couldn't (it isn't in the
                // schema), so re-name/re-type those output slots here.
                let mut out_i = 0usize;
                for it in items {
                    match it {
                        SelectItem::Wildcard | SelectItem::QualifiedWildcard(_) => {
                            out_i += schema_cols.len();
                        }
                        SelectItem::Expr { expr, alias } => {
                            if let Expr::Column(c) = expr
                                && c.name.eq_ignore_ascii_case("xmax")
                                && c.qualifier
                                    .as_deref()
                                    .is_none_or(|q| q.eq_ignore_ascii_case(qualifier))
                                && let Some(col) = columns.get_mut(out_i)
                            {
                                *col = ColumnSchema::new(
                                    alias.clone().unwrap_or_else(|| String::from("xmax")),
                                    spg_storage::DataType::BigInt,
                                    false,
                                );
                            }
                            out_i += 1;
                        }
                    }
                }
            }
        }
        if !uses_old_new && !uses_xmax {
            let mut out_rows: Vec<Row<'static>> = Vec::with_capacity(default_rows.len());
            for values in default_rows {
                let row = Row::new(values);
                let projected = self.project_row_simple(&row, items, &schema_cols, qualifier)?;
                out_rows.push(projected);
            }
            return Ok(QueryResult::Rows {
                columns,
                rows: out_rows,
            });
        }

        // Synthetic schema: [table cols | __ret_old_<c> | __ret_new_<c>].
        let arity = schema_cols.len();
        let mut syn_schema = schema_cols.clone();
        for c in &schema_cols {
            let mut oc = c.clone();
            oc.name = alloc::format!("__ret_old_{}", c.name);
            syn_schema.push(oc);
        }
        for c in &schema_cols {
            let mut nc = c.clone();
            nc.name = alloc::format!("__ret_new_{}", c.name);
            syn_schema.push(nc);
        }
        if uses_xmax {
            syn_schema.push(ColumnSchema::new(
                String::from("__ret_xmax"),
                spg_storage::DataType::BigInt,
                false,
            ));
        }
        let n = default_rows.len();
        let null_block = || alloc::vec![alloc::vec![Value::Null; arity]; n];
        let old_rows = old_rows.unwrap_or_else(null_block);
        let new_rows = new_rows.unwrap_or_else(null_block);
        let ctx = self.ev_ctx(&syn_schema, Some(qualifier));
        let cancel = CancelToken::none();
        let mut out_rows: Vec<Row<'static>> = Vec::with_capacity(n);
        for i in 0..n {
            let mut syn_vals = default_rows[i].clone();
            syn_vals.extend(old_rows[i].iter().cloned());
            syn_vals.extend(new_rows[i].iter().cloned());
            if uses_xmax {
                syn_vals.push(Value::BigInt(
                    xmax_per_row
                        .as_ref()
                        .and_then(|v| v.get(i))
                        .copied()
                        .unwrap_or(0),
                ));
            }
            let syn_row = Row::new(syn_vals);
            let mut vals: Vec<Value<'static>> = Vec::with_capacity(items_rw.len());
            for it in &items_rw {
                match it {
                    // A bare wildcard expands to the default (table) columns
                    // only, never the synthetic OLD/NEW blocks.
                    SelectItem::Wildcard => vals.extend(default_rows[i].iter().cloned()),
                    // `OLD.*` / `NEW.*` expand the pre-image / post-image block;
                    // a table-qualified `t.*` expands the default columns.
                    SelectItem::QualifiedWildcard(q) => match q.to_ascii_lowercase().as_str() {
                        "old" => vals.extend(old_rows[i].iter().cloned()),
                        "new" => vals.extend(new_rows[i].iter().cloned()),
                        _ => vals.extend(default_rows[i].iter().cloned()),
                    },
                    SelectItem::Expr { expr, .. } => {
                        vals.push(
                            self.eval_expr_with_correlated(expr, &syn_row, &ctx, cancel, None)?,
                        );
                    }
                }
            }
            out_rows.push(Row::new(vals));
        }
        Ok(QueryResult::Rows {
            columns,
            rows: out_rows,
        })
    }
}

/// v7.39 (read01 round 126) — rewrite `OLD.col` / `NEW.col` references in a
/// RETURNING expression to synthetic bare columns (`__ret_old_col` /
/// `__ret_new_col`) so they resolve against the OLD/NEW blocks of the synthetic
/// RETURNING row. Returns whether any OLD/NEW reference was found. Covers the
/// expression shapes a RETURNING item realistically uses.
fn rewrite_returning_old_new(expr: &mut Expr) -> bool {
    match expr {
        Expr::Column(c) => {
            if let Some(q) = &c.qualifier {
                let ql = q.to_ascii_lowercase();
                if ql == "old" || ql == "new" {
                    c.name = alloc::format!("__ret_{ql}_{}", c.name);
                    c.qualifier = None;
                    return true;
                }
            }
            false
        }
        Expr::Binary { lhs, rhs, .. } => {
            let a = rewrite_returning_old_new(lhs);
            rewrite_returning_old_new(rhs) || a
        }
        Expr::Unary { expr, .. } | Expr::Cast { expr, .. } | Expr::IsNull { expr, .. } => {
            rewrite_returning_old_new(expr)
        }
        Expr::FunctionCall { args, .. } => {
            let mut found = false;
            for a in args {
                found |= rewrite_returning_old_new(a);
            }
            found
        }
        Expr::Case {
            operand,
            branches,
            else_branch,
        } => {
            let mut found = false;
            if let Some(o) = operand {
                found |= rewrite_returning_old_new(o);
            }
            for (c, v) in branches {
                found |= rewrite_returning_old_new(c);
                found |= rewrite_returning_old_new(v);
            }
            if let Some(x) = else_branch {
                found |= rewrite_returning_old_new(x);
            }
            found
        }
        _ => false,
    }
}

/// v7.38.2 (sentori report 5) — rewrite `xmax` / `<target>.xmax` references in
/// a RETURNING expression to the synthetic `__ret_xmax` column. Mirrors
/// `rewrite_returning_old_new`'s tree walk. Returns whether any was found.
fn rewrite_returning_xmax(expr: &mut Expr, qualifier: &str) -> bool {
    match expr {
        Expr::Column(c) => {
            let q_ok = match &c.qualifier {
                None => true,
                Some(q) => q.eq_ignore_ascii_case(qualifier),
            };
            if q_ok && c.name.eq_ignore_ascii_case("xmax") {
                c.name = String::from("__ret_xmax");
                c.qualifier = None;
                return true;
            }
            false
        }
        Expr::Binary { lhs, rhs, .. } => {
            let a = rewrite_returning_xmax(lhs, qualifier);
            rewrite_returning_xmax(rhs, qualifier) || a
        }
        Expr::Unary { expr, .. } | Expr::Cast { expr, .. } | Expr::IsNull { expr, .. } => {
            rewrite_returning_xmax(expr, qualifier)
        }
        Expr::FunctionCall { args, .. } => {
            let mut found = false;
            for a in args {
                found |= rewrite_returning_xmax(a, qualifier);
            }
            found
        }
        Expr::Case {
            operand,
            branches,
            else_branch,
        } => {
            let mut found = false;
            if let Some(o) = operand {
                found |= rewrite_returning_xmax(o, qualifier);
            }
            for (c, v) in branches {
                found |= rewrite_returning_xmax(c, qualifier);
                found |= rewrite_returning_xmax(v, qualifier);
            }
            if let Some(x) = else_branch {
                found |= rewrite_returning_xmax(x, qualifier);
            }
            found
        }
        _ => false,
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
fn rewrite_merge_action(expr: &mut Expr) {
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

/// Build the INSERT column permutation `tuple_pos[c] = Some(j)` (schema
/// column `c` is filled from the `j`-th tuple slot; `None` = fill with
/// NULL / DEFAULT). `None` overall means the 1-1 fast path. Validates
/// the column list once for reuse across every row.
/// v7.38 (read01) — the parser's `DEFAULT`-in-VALUES marker: a `__column_default()`
/// call with no args. `INSERT … VALUES (…, DEFAULT, …)` uses it for a slot, and
/// the INSERT executor resolves it against the target column's declared default.
fn is_column_default_marker(e: &Expr) -> bool {
    matches!(e, Expr::FunctionCall { name, args, ..} if name == "__column_default" && args.is_empty())
}

/// v7.39 (round 433) — does this AUTO_INCREMENT column need a generated
/// value for the supplied cell?
///
/// PG's answer is "only when the cell is NULL". MySQL's — measured on
/// MariaDB 11 — also counts an explicit **zero**: `INSERT INTO t(id) VALUES
/// (0)` stores the next generated id, exactly as `VALUES (NULL)` does, and
/// LAST_INSERT_ID() reports the generated value. Legacy code and several
/// ORMs write 0 for "please assign one", so treating it literally stored a
/// row with id 0 AND left every later id one short of MySQL's.
///
/// The zero is recognised through the same widening every integer literal
/// gets, so `'0'` (MariaDB generates for it too) and a zero of any integer
/// width all qualify. A float / decimal zero does not: MySQL only applies
/// this to integer AUTO_INCREMENT columns, which is the only shape SPG
/// allows the attribute on.
///
/// MySQL's `NO_AUTO_VALUE_ON_ZERO` sql_mode turns this off and stores the 0
/// literally. SPG tracks only the escaping bit of sql_mode today, so that
/// mode is not honoured — the default (this behaviour) is what a session
/// gets. Noted rather than guessed at.
fn auto_increment_needs_value(col: &ColumnSchema, raw: &Value<'_>, mysql: bool) -> bool {
    if !col.auto_increment {
        return false;
    }
    if raw.is_null() {
        return true;
    }
    mysql
        && match raw {
            Value::SmallInt(n) => *n == 0,
            Value::Int(n) => *n == 0,
            Value::BigInt(n) => *n == 0,
            Value::Text(s) => s.trim().parse::<i64>() == Ok(0),
            _ => false,
        }
}

/// v7.39 (round 433) — the value an AUTO_INCREMENT cell was explicitly
/// given, as an integer, or None when it is not an integer at all. Same
/// widening as [`auto_increment_needs_value`] reads.
fn explicit_auto_value(raw: &Value<'_>) -> Option<i64> {
    match raw {
        Value::SmallInt(n) => Some(i64::from(*n)),
        Value::Int(n) => Some(i64::from(*n)),
        Value::BigInt(n) => Some(*n),
        Value::Text(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

/// 9.0.2 — the sequence a numbered column draws from.
///
/// A `DEFAULT nextval('s')` naming a sequence the schema CREATED draws
/// from THAT sequence; only a column with no such sequence (a `serial`,
/// or a default naming its own implicit one) counts in `<table>_<col>_seq`.
/// Every such column counted in the implicit one, so the named sequence
/// was never read and never moved. sentori, measured on every build from
/// 7.40.11 to 9.0.1: `CREATE SEQUENCE s START 100` and a column
/// `DEFAULT nextval('s')` gave ids 1, 2 where PostgreSQL 18.6 gives
/// 100, 101 — and two tables sharing `s` collided on their first row.
pub(crate) fn column_counter_sequence(
    cat: &spg_storage::Catalog,
    table: &str,
    col: &ColumnSchema,
) -> String {
    let implicit = alloc::format!("{table}_{}_seq", col.name);
    col.default_text
        .as_deref()
        .and_then(crate::system_catalog::nextval_target)
        .filter(|named| cat.has_sequence(named))
        .unwrap_or(implicit)
}

/// v7.39 (round 433) — the statement-local AUTO_INCREMENT cursor's starting
/// point for `col`: the table's next value, floored by any sequence restart.
/// Extracted so the generate path and the explicit-value bump path below can
/// never seed from different places.
/// RD-12 — the next value for a `serial` / `DEFAULT nextval(…)` column.
///
/// The table's maximum plus one, where PostgreSQL reads a counter that
/// knows nothing about the table. After a row supplies its own id, the
/// two part company: three inserts with `50` in the middle give
/// PostgreSQL `1, 2, 50` and give us `1, 50, 51`.
///
/// Neither is simply right. PostgreSQL's counter will eventually reach
/// 50 and collide; ours never hands out a value the table already
/// holds. The COST of ours is closed — v7.38.19 reads the column's
/// B-tree instead of walking every row, 3.666 ms to 1.106 on a
/// 200,000-row table against PostgreSQL's 1.075 — so what remains is
/// the decision. `docs/RECORDED_DELTAS.md` carries the measurements.
fn auto_cursor_seed(
    table: &spg_storage::Table,
    i: usize,
    col: &ColumnSchema,
    seq_floors: &alloc::collections::BTreeMap<usize, i64>,
) -> Result<i64, EngineError> {
    let base = table.next_auto_value(i).ok_or_else(|| {
        EngineError::Unsupported(alloc::format!(
            "AUTO_INCREMENT applies to integer columns only (column `{}`)",
            col.name
        ))
    })?;
    Ok(base.max(seq_floors.get(&i).copied().unwrap_or(i64::MIN)))
}

/// 9.0.0 — the next auto value PostgreSQL would hand out: the column's
/// implicit sequence and nothing else. The table's MAX is MySQL's rule
/// (an explicit `50` moves `AUTO_INCREMENT` to 51 there, measured), not
/// PostgreSQL's, where `nextval` never consults the table.
fn pg_auto_cursor_seed(
    i: usize,
    col: &ColumnSchema,
    seq_floors: &alloc::collections::BTreeMap<usize, i64>,
) -> Option<i64> {
    let from_sequence = seq_floors.get(&i).copied()?;
    // `ALTER … RESTART WITH n` (and `CREATE TABLE … AUTO_INCREMENT = n`)
    // records a floor on the column; it is the counter's new position, so
    // it wins over where the sequence stood.
    Some(match col.auto_restart {
        Some(floor) => from_sequence.max(floor),
        None => from_sequence,
    })
}

/// The `DEFAULT`-slot marker expression (`__column_default()`), used to
/// force a column to its declared default / sequence value.
fn column_default_marker() -> Expr {
    Expr::FunctionCall {
        syntax: spg_sql::ast::CallSyntax::Written,
        name: String::from("__column_default"),
        args: Vec::new(),
    }
}

fn build_tuple_pos(
    columns: &Option<Vec<String>>,
    column_meta: &[ColumnSchema],
    table_name: &str,
) -> Result<Option<Vec<Option<usize>>>, EngineError> {
    let schema_cols_len = column_meta.len();
    // Build a permutation `tuple_pos[c] = Some(j)` meaning schema
    // column `c` is filled from the `j`-th tuple slot; `None` means
    // "fill with NULL". Validated once and reused for every row.
    let tuple_pos: Option<Vec<Option<usize>>> = match columns {
        None => None, // 1-1 mapping, fast path
        Some(cols) => {
            let mut map = alloc::vec![None; schema_cols_len];
            for (j, name) in cols.iter().enumerate() {
                let idx = column_meta
                    .iter()
                    .position(|c| c.name == *name)
                    .ok_or_else(|| {
                        // v7.39 (read01 round 88) — PG names the relation in an
                        // INSERT target-column miss: `column "x" of relation "t"
                        // does not exist` (42703). The bare ColumnNotFound
                        // ("column \"x\" does not exist") dropped the relation.
                        EngineError::Unsupported(alloc::format!(
                            "column \"{}\" of relation \"{}\" does not exist",
                            name,
                            table_name
                        ))
                    })?;
                if map[idx].is_some() {
                    // v7.39 (read01 round 89) — a column named twice in the
                    // INSERT target list is PG's 42701, not an arity error:
                    // `column "a" specified more than once`.
                    return Err(EngineError::Unsupported(alloc::format!(
                        "column \"{name}\" specified more than once"
                    )));
                }
                map[idx] = Some(j);
            }
            // v7.39 (read01 round 117) — the omitted-column NOT NULL pre-check
            // used to fire here (before row values existed), so it could not
            // carry PG's `DETAIL: Failing row contains (...)`. It is now
            // subsumed by `enforce_not_null` over the fully assembled rows: an
            // omitted no-default not-null column lands as NULL and is caught
            // there (pre-write, with the row for the DETAIL), together with an
            // explicitly-supplied NULL — one path, one message shape.
            Some(map)
        }
    };
    Ok(tuple_pos)
}

/// v7.37.7(sentori Epic 3 P1)— for every column with a stored
/// `generated_stored_expr`, parse the cached Display-form source,
/// evaluate it against each candidate row, coerce to the column
/// type, and overwrite whatever the caller passed in that slot.
/// Mirrors PG's "GENERATED ALWAYS AS … STORED" semantics — the
/// user has no say in the cell's value, the expression always wins.
///
/// Called from the INSERT and UPDATE row-assembly paths after the
/// regular column-value coercion runs, so the expression sees
/// fully-typed sibling cells.
pub(crate) fn apply_generated_stored_columns(
    column_meta: &[ColumnSchema],
    rows: &mut [Vec<Value<'static>>],
    // v7.39.2 — the stored expression is evaluated once, at write time, and
    // the answer lands on disk. Without the session's dialect here a MySQL
    // client's `GENERATED ALWAYS AS (LENGTH(s)) STORED` stored PG's
    // character count where MySQL counts bytes: `'中'` wrote 1, not 3.
    mysql_dialect: bool,
) -> Result<(), EngineError> {
    use spg_engine_no_alias::ParsedExpr;
    let mut parsed: Vec<Option<ParsedExpr>> = Vec::with_capacity(column_meta.len());
    for col in column_meta {
        if let Some(src) = &col.generated_stored_expr {
            let expr = spg_sql::parser::parse_expression(src).map_err(EngineError::Parse)?;
            parsed.push(Some(ParsedExpr {
                expr,
                ty: col.ty,
                col_name: col.name.clone(),
            }));
        } else {
            parsed.push(None);
        }
    }
    if parsed.iter().all(Option::is_none) {
        return Ok(());
    }
    // Empty params slice + no sequence resolver — a stored generated
    // expression is row-local and can't reference $N or sequences.
    let no_params: [spg_storage::Value; 0] = [];
    for row_values in rows.iter_mut() {
        let row = spg_storage::Row::new(row_values.clone());
        for (idx, slot) in parsed.iter().enumerate() {
            let Some(pe) = slot else {
                continue;
            };
            let ctx = crate::eval::EvalContext {
                columns: column_meta,
                table_alias: None,
                params: &no_params,
                default_text_search_config: None,
                sequence_resolver: None,
                catalog: None,
                mysql_dialect,
                session_gucs: None,
                users: None,
                fn_depth: 0,
                engine: None,
                sample_rng: None,
                recursion_base: core::cell::Cell::new(0),
                render_style: crate::eval::RenderStyle::default(),
                tz_offset_fn: None,
                tz_localize_fn: None,
                tz_abbrev_fn: None,
                // This DEFAULT-expression eval path has no engine handle;
                // gen_random_bytes / uuidv7 aren't expected in a column
                // DEFAULT, so the deterministic fallbacks are acceptable here.
                salt_fn: None,
                clock: None,
                xact: None,
                assigned_xid: core::cell::Cell::new(None),
                typing_only: false,
            };
            let value = crate::eval::eval_expr(&pe.expr, &row, &ctx).map_err(EngineError::Eval)?;
            let coerced = crate::coerce_value(value, pe.ty, &pe.col_name, idx)?;
            row_values[idx] = coerced;
        }
    }
    Ok(())
}

/// Module alias to keep the parser-form on hand while we walk many
/// rows; the `mod` boundary is only here to dodge an "Expr too
/// large for the borrow checker" complaint about reusing a parsed
/// expression across the per-row loop above without cloning each
/// iteration(Expr is `Clone` and we already pay one clone per
/// `apply` call to materialise the row view; the per-row inner
/// loop borrows the parsed Expr).
mod spg_engine_no_alias {
    use spg_sql::ast::Expr;
    use spg_storage::DataType;
    pub(crate) struct ParsedExpr {
        pub expr: Expr,
        pub ty: DataType,
        pub col_name: alloc::string::String,
    }
}

/// Stage 1 — parse every INSERT tuple into a coerced row of `Value`s:
/// apply the column permutation, mint AUTO_INCREMENT ids (statement-
/// scoped cursors), run DEFAULT / ENUM / SET / unsigned-range checks.
/// Reads the table immutably (`next_auto_value`); no row is written yet.
#[allow(clippy::too_many_arguments)]
/// v7.39 (round 523) — does this VALUES expression already name an
/// INSTANT, rather than a wall-clock reading that still needs a zone?
///
/// Neither the value nor the expression's SHAPE is enough on its own.
/// SPG keeps timestamptz in the same `Value::Timestamp` as a naive one,
/// so by the time there is a value the two are indistinguishable; and a
/// bare string names an instant exactly when it carries an offset
/// (`'2020-01-01 00:00:00+05'` does, `'2020-01-01 00:00:00'` does not).
/// A first cut keyed on the shape alone shifted the offset-bearing form
/// a second time.
///
/// `TIMESTAMP '…'` is a wall-clock reading whatever it carries — PG
/// drops the offset for that type — so only the string's own offset,
/// read where the type does not already answer, decides.
/// v7.39.13 — whether the SOURCE of an assignment is already an
/// instant, asked of its TYPE rather than of its syntax.
///
/// `expr_names_an_instant` below recognises exactly two shapes: a
/// string literal carrying an offset, and a `::timestamptz` cast.
/// Everything else answered "not an instant", and
/// `localize_assignment_to_tstz` then subtracted the session offset
/// from values that were already instants. Measured against PG 18.6
/// under `SET TimeZone='Asia/Tokyo'`, one instant copied four ways:
///
/// ```text
///                                      SPG 7.39.12   PG 18.6
///   INSERT INTO d SELECT ts FROM src    1767193200   1767225600
///   UPDATE d SET v = (SELECT ts …)      1767193200   1767225600
///   UPDATE d SET v = s.ts FROM src s    1767193200   1767225600
///   CREATE TABLE d AS SELECT ts …       1767225600   1767225600
/// ```
///
/// Nine hours, silently, on every write of a query result into a
/// `timestamptz` column — reported by sentori against three writes in
/// their own tree. The third row has no subquery in it at all, which
/// is what rules out "a value that round-trips through a literal" as
/// the boundary: it is every assignment whose source is a query
/// expression.
///
/// The type is the thing that knows. A column reference resolves
/// against the schema the expression is being evaluated in — for
/// `UPDATE … FROM` that is the combined row — and a scalar subquery
/// is described the same way `pg_typeof` describes it, which SPG
/// already answers correctly for the same expression.
fn source_names_an_instant(
    e: &Expr,
    cols: &[ColumnSchema],
    catalog: Option<&spg_storage::Catalog>,
    order: crate::eval::DateOrder,
) -> bool {
    if expr_names_an_instant(e, order) {
        return true;
    }
    matches!(
        source_temporal_type(e, cols, catalog),
        Some(DataType::Timestamptz)
    )
}

/// The declared type of an assignment's source, for the shapes that can
/// carry a zone. `None` when nothing here can say, which leaves the
/// syntactic answer standing.
fn source_temporal_type(
    e: &Expr,
    cols: &[ColumnSchema],
    catalog: Option<&spg_storage::Catalog>,
) -> Option<DataType> {
    match e {
        Expr::ScalarSubquery(inner) => {
            let cat = catalog?;
            let described = crate::describe::describe_select_columns(
                inner,
                cat,
                crate::describe::Typing::Static,
                &[],
                0,
            );
            match described.as_slice() {
                [only] => Some(only.ty),
                _ => None,
            }
        }
        _ => crate::describe::describe_expr_type(e, cols),
    }
}

/// 9.2.0 — one VALUES cell, read the way the session would read it.
///
/// VALUES goes through the context-free literal walker, which converts an
/// instant to a local type as though the session were on UTC. Measured
/// under `SET TIME ZONE 'Asia/Tokyo'` on the published 9.1.0:
/// `INSERT … VALUES (now()::timestamp)` stored a value nine hours behind
/// PostgreSQL 18's, `now()::text` lost its `+09`, while the same
/// expressions through `INSERT … SELECT` — the full evaluator, which
/// carries the session — were right. So a cell that turns an instant
/// into a local reading is handed to that evaluator; every other cell is
/// the walker's, as before.
fn values_cell_to_value(
    e: Expr,
    catalog: Option<&spg_storage::Catalog>,
    sess: Option<&crate::eval::DmlSession>,
    order: crate::eval::DateOrder,
) -> Result<Value<'static>, EngineError> {
    if let Some(sess) = sess
        && let Expr::Cast { expr, target } = &e
        && matches!(
            target,
            spg_sql::ast::CastTarget::Timestamp
                | spg_sql::ast::CastTarget::Date
                | spg_sql::ast::CastTarget::Text
        )
        && expr_names_an_instant(expr, order)
    {
        let no_columns: Vec<ColumnSchema> = Vec::new();
        let mut ctx = EvalContext::new(&no_columns, None).with_session(sess);
        if let Some(cat) = catalog {
            ctx = ctx.with_catalog(cat);
        }
        let no_row = spg_storage::Row::new(Vec::new());
        return crate::eval::eval_expr(&e, &no_row, &ctx).map_err(EngineError::Eval);
    }
    literal_expr_to_value_in(e, catalog)
}

fn expr_names_an_instant(e: &Expr, order: crate::eval::DateOrder) -> bool {
    let text_carries_offset = |s: &str| {
        crate::eval::parse_timestamp_literal_tz_ordered_pub(s, order)
            .is_some_and(|(_, had_tz)| had_tz)
    };
    match e {
        Expr::Literal(spg_sql::ast::Literal::String(s)) => text_carries_offset(s),
        Expr::Cast { expr, target } => match target {
            // A naive type, whatever the literal says.
            spg_sql::ast::CastTarget::Timestamp | spg_sql::ast::CastTarget::Date => false,
            spg_sql::ast::CastTarget::Timestamptz => match &**expr {
                Expr::Literal(spg_sql::ast::Literal::String(s)) => text_carries_offset(s),
                _ => true,
            },
            // v7.39.13 — and the same cast spelled as a NAME.
            //
            // `value_to_literal_expr_typed` builds `CastTarget::Named
            // ("timestamptz")`, not the dedicated variant, so every
            // literal it produced for a timestamptz source fell into the
            // `_` below and was read back as a wall clock. That is one
            // half of why `INSERT … SELECT` moved an instant by the
            // session offset: the type was carried all the way here and
            // then not recognised at the last step. A probe that made
            // this arm raise fired on exactly that statement.
            spg_sql::ast::CastTarget::Named(n)
                if n.eq_ignore_ascii_case("timestamptz")
                    || n.eq_ignore_ascii_case("timestamp with time zone") =>
            {
                match &**expr {
                    Expr::Literal(spg_sql::ast::Literal::String(s)) => text_carries_offset(s),
                    _ => true,
                }
            }
            _ => false,
        },
        _ => false,
    }
}

/// v7.39 (round 523) — PG's assignment cast into a timestamptz column.
///
/// A no-op unless the session is on a non-UTC zone, the column is
/// timestamptz, and the source was a wall-clock reading.
/// v7.39.13 — the other direction, which was missing.
///
/// PG converts a `timestamptz` assigned into a plain `timestamp`
/// column by rendering it in the session's zone first — the value
/// stored is the wall clock a reader in that zone would see. SPG
/// stored the UTC instant unchanged, so the same copy that moved an
/// instant nine hours going one way failed to move it at all going
/// the other. Measured under `Asia/Tokyo`, one instant copied into a
/// `timestamp` column:
///
/// ```text
///   SPG 7.39.12   1767225600
///   PG 18.6       1767258000
/// ```
///
/// A no-op unless the session is on a non-UTC zone, the column is
/// naive, and the source was an instant.
fn naive_assignment_from_tstz(
    v: Value<'static>,
    col: &ColumnSchema,
    src_names_an_instant: bool,
    zone: Option<&crate::eval::SessionCoercion>,
) -> Value<'static> {
    if !src_names_an_instant || col.ty != DataType::Timestamp {
        return v;
    }
    let (Some(z), Value::Timestamp(utc)) = (zone, &v) else {
        return v;
    };
    z.utc_to_wall(*utc).map_or(v, Value::Timestamp)
}

fn localize_assignment_to_tstz(
    v: Value<'static>,
    col: &ColumnSchema,
    src_names_an_instant: bool,
    zone: Option<&crate::eval::SessionCoercion>,
) -> Value<'static> {
    if src_names_an_instant || col.ty != DataType::Timestamptz {
        return v;
    }
    let (Some(z), Value::Timestamp(wall)) = (zone, &v) else {
        return v;
    };
    z.wall_to_utc(*wall).map_or(v, Value::Timestamp)
}

/// v7.39 — a STRICT MySQL session refuses a value that would not fit,
/// in MySQL's own words.
///
/// The bend path has spoken MySQL since round 470 — `Out of range value
/// for column 'n' at row 1`, errno 1264 — while the refusal path spoke
/// PostgreSQL's: `integer out of range`, `value too long for type
/// character varying(3)`, and a numeric overflow that leaked its
/// `DETAIL:` clause into the message. The same failure, described two
/// ways, and the client had asked for one of them by connecting to a
/// MySQL port.
///
/// One function because `parse_insert_rows` asks this twice — once on
/// the named-column path and once on the positional one. Guarding only
/// the first left `INSERT INTO t VALUES (…)` answering in PostgreSQL's
/// words, which is how the first cut of this fix passed a build and
/// changed nothing a probe could see.
#[derive(Clone, Copy)]
pub(crate) struct FitMode {
    /// The session speaks MySQL. A PG session keeps PG's vocabulary.
    pub mysql: bool,
    /// `sql_mode` carries no STRICT_ flag, so a value that would not fit
    /// is bent rather than refused.
    pub non_strict: bool,
    /// `INSERT IGNORE` — the per-statement form of the same bend.
    pub ignore: bool,
}

fn mysql_strict_refuse(
    mode: FitMode,
    raw: &Value<'static>,
    col: &ColumnSchema,
    row_no: usize,
    omitted: bool,
) -> Result<(), EngineError> {
    // v7.39 — the three flags travel together in a named struct because
    // clippy is right that four bare bools in a row is a hazard: swapping
    // `non_strict` and `ignore` at a call site compiles and quietly
    // changes which values a session accepts. That is the shape of defect
    // this release exists to remove, so silencing the lint would have
    // been the wrong reading of it.
    if !mode.mysql || mode.non_strict || mode.ignore || raw.is_null() {
        return Ok(());
    }
    let bent = crate::conversions::mysql_ignore_fit(raw.clone(), col);
    if let Some((_, _, msg)) = crate::conversions::mysql_fit_error(raw, &bent, col, row_no, omitted)
    {
        // The MESSAGE carries the classification: each wording belongs to
        // exactly one MySQL errno and `mysqlwire` maps it there. No
        // internal marker travels in the text — this repository has twice
        // shipped a layer prefix to a client because a path forgot to
        // strip it.
        return Err(EngineError::Unsupported(msg));
    }
    Ok(())
}

fn parse_insert_rows(
    table: &spg_storage::Table,
    // v7.39 (read01 round 55) — the catalog, so a user-named cast in an
    // INSERT's VALUES (`ROW(1,2)::pt`, `5::posint`) resolves. Without it the
    // whole INSERT failed with "unsupported cast target `::pt`".
    catalog: Option<&spg_storage::Catalog>,
    mut rows: Vec<Vec<Expr>>,
    column_meta: &[ColumnSchema],
    tuple_pos: &Option<Vec<Option<usize>>>,
    expected_tuple_len: usize,
    // 9.0.4 — the transaction's clock reading, not the clock itself: a
    // runtime DEFAULT answers with the instant the statement started.
    clock: Option<i64>,
    seq_floors: &alloc::collections::BTreeMap<usize, i64>,
    enum_label_lookup: &alloc::collections::BTreeMap<usize, Vec<String>>,
    set_variant_lookup: &alloc::collections::BTreeMap<usize, Vec<String>>,
    overriding: spg_sql::ast::Overriding,
    // v7.39 (round 347, M2) — the FIRST auto-generated value of this
    // statement, which is exactly what MySQL's LAST_INSERT_ID() reports
    // (measured: a three-row insert reports the first id, not the last).
    // `None` when the statement generated none, in which case MariaDB
    // leaves the session's previous value alone.
    first_auto: &mut Option<i64>,
    first_auto_key: &mut Option<i64>,
    // 9.0.0 — where each auto column's counter STOPPED, so the caller
    // can move the column's sequence to it once the table borrow is
    // released. The cursor itself is per-statement; the sequence is what
    // carries PostgreSQL's counter between statements.
    auto_cursors_out: &mut alloc::collections::BTreeMap<usize, i64>,
    // v7.39 (round 367, M20) — the session dialect, so a `0x…` / `X'…'`
    // binary-string literal coerces into its target column the MySQL way
    // (big-endian number into a numeric column, bytes-as-string into a
    // text column) instead of failing the byte→column type check.
    mysql: bool,
    // v7.39 (round 434) — the statement was spelled `INSERT IGNORE`, so a
    // value the ordinary path would reject is bent to fit instead (see
    // `mysql_ignore_fit`). MySQL-only; a PG session never sets it.
    ignore: bool,
    // v7.39 (round 470) — the session's `sql_mode` has no STRICT_ flag, so
    // a value that would raise is bent to fit. NOT the same trigger as
    // `ignore`, and measured on MariaDB 11 to differ in one place: a
    // non-strict session still raises 1048 on an EXPLICIT NULL into a NOT
    // NULL column, while `INSERT IGNORE` stores 0 for it. Only an OMITTED
    // column gets the implicit default.
    non_strict: bool,
    // v7.39 (round 523) — the session zone, when it is not UTC. PG reads a
    // naive value assigned to a timestamptz column as a wall-clock reading
    // in the session zone; this path evaluates VALUES through a
    // context-free literal walker, so the zone has to arrive as an
    // argument like the other session facts above. Without it, `SET
    // TimeZone = 'Asia/Tokyo'` followed by an INSERT of a naive timestamp
    // stored an instant nine hours from the one PG stores.
    session_zone: Option<&crate::eval::SessionCoercion>,
    // v7.39 (round 525) — and the session itself, for a column DEFAULT
    // that names one.
    insert_sess: Option<&crate::eval::DmlSession>,
    // v7.38.18 (C12) — where the diagnostics go. MySQL bends a value
    // in non-strict mode AND records what it bent; this function does
    // the bending, so it is the one place that knows.
    warnings_out: &mut Vec<crate::MysqlWarning>,
) -> Result<Vec<Vec<Value<'static>>>, EngineError> {
    use spg_sql::ast::Overriding;
    // v7.39 (round 523) — the session's date order, which the
    // offset-detection above parses with.
    let date_order = session_zone.map_or(crate::eval::DateOrder::Mdy, |z| z.order);
    let schema_cols_len = column_meta.len();
    let mut all_values: Vec<Vec<Value<'static>>> = Vec::with_capacity(rows.len());
    // v7.24 (round-16 collateral) — statement-scoped serial
    // cursors. next_auto_value() is a max+1 scan over COMMITTED
    // rows; multi-row `INSERT … VALUES (…),(…)` computed it per
    // tuple BEFORE any insertion, so every row drew the SAME id
    // (then sailed through, compounding with the inline-PK
    // enforcement gap). First use per column seeds from the
    // table; subsequent rows increment.
    let auto_cursors = &mut *auto_cursors_out;
    // v7.38 (read01 P6.41) — PG rejects an EXPLICIT value for a generated
    // column ("cannot insert a non-DEFAULT value into column …"), but a
    // `DEFAULT` marker for it is allowed (the column recomputes). So a
    // generated column is refused only when SOME row supplies a non-DEFAULT
    // value at its slot.
    // v7.38 (read01 sweep) — with no column list a short row omits its trailing
    // positions, so a slot is "reached" only when a row is long enough.
    for (i, col) in column_meta.iter().enumerate() {
        if col.generated_stored_expr.is_none() {
            continue;
        }
        let slot: Option<usize> = match tuple_pos {
            Some(map) => map.get(i).copied().flatten(),
            None => Some(i),
        };
        let Some(j) = slot else { continue };
        let has_explicit_value = rows
            .iter()
            .any(|row| row.get(j).is_some_and(|e| !is_column_default_marker(e)));
        if has_explicit_value {
            return Err(EngineError::Unsupported(alloc::format!(
                "cannot insert a non-DEFAULT value into column {:?} — it is a generated column",
                col.name
            )));
        }
    }
    // v7.38 (read01) — OVERRIDING USER VALUE: ignore any explicit value on an
    // identity column and generate from the sequence. We flatten a supplied
    // value to the DEFAULT marker at the affected slots so the existing
    // auto-increment path fills them. Done before the ALWAYS-reject check so a
    // USER override on an ALWAYS column generates rather than erroring.
    if overriding == Overriding::User {
        for (i, col) in column_meta.iter().enumerate() {
            // 9.0.0 — only an IDENTITY column. Measured on PG 18.6, a
            // plain SERIAL keeps the value written:
            // `INSERT INTO t (id, v) OVERRIDING USER VALUE VALUES (43, 2)`
            // stores 43 there. SPG replaced it with the generated one,
            // which went unnoticed while the generator derived its value
            // from the table's max and happened to produce the same
            // number.
            if !col.auto_increment || col.identity.is_none() {
                continue;
            }
            let slot: Option<usize> = match tuple_pos {
                Some(map) => map.get(i).copied().flatten(),
                None => Some(i),
            };
            let Some(j) = slot else { continue };
            for row in rows.iter_mut() {
                if let Some(e) = row.get_mut(j) {
                    if !is_column_default_marker(e) {
                        *e = column_default_marker();
                    }
                }
            }
        }
    }
    // v7.38 (read01) — GENERATED ALWAYS AS IDENTITY. PG rejects an
    // explicit non-DEFAULT value for such a column unless the statement
    // carries OVERRIDING SYSTEM VALUE. A DEFAULT marker is always allowed
    // (the sequence fills it). OVERRIDING USER VALUE already flattened any
    // explicit value above, so it too passes here and generates. BY DEFAULT
    // identity columns accept an explicit value unmodified — no check here.
    if overriding != Overriding::System {
        for (i, col) in column_meta.iter().enumerate() {
            if col.identity != Some(spg_sql::ast::IdentityKind::Always) {
                continue;
            }
            let slot: Option<usize> = match tuple_pos {
                Some(map) => map.get(i).copied().flatten(),
                None => Some(i),
            };
            let Some(j) = slot else { continue };
            let has_explicit_value = rows
                .iter()
                .any(|row| row.get(j).is_some_and(|e| !is_column_default_marker(e)));
            if has_explicit_value {
                // v7.39 (read01 round 45) — PG's three-part message
                // (428C9 at the wire): the DETAIL/HINT tail splits into
                // its own PG_DIAG fields on the wire.
                let name = &col.name;
                return Err(EngineError::Unsupported(alloc::format!(
                    "cannot insert a non-DEFAULT value into column {name:?} \
                     DETAIL: Column {name:?} is an identity column defined as GENERATED ALWAYS.\n\
                     HINT:  Use OVERRIDING SYSTEM VALUE to override."
                )));
            }
        }
    }
    // MySQL numbers the rows of one statement from 1 in its warnings.
    let mut row_no = 0usize;
    for tuple in rows {
        row_no += 1;
        // v7.38 (read01 sweep) — with no explicit column list, PG lets a row
        // supply FEWER values than the table has columns; the trailing columns
        // take their DEFAULT (or NULL). A row is still rejected for supplying
        // MORE values than columns, and an explicit column list must match its
        // value count exactly.
        let too_many = tuple.len() > expected_tuple_len;
        let list_mismatch = tuple_pos.is_some() && tuple.len() != expected_tuple_len;
        if too_many || list_mismatch {
            // v7.39 (read01 round 88) — PG's 42601 wording, distinguishing the
            // two directions. Before, both came out as SPG's generic
            // "row arity mismatch: expected N columns, got M", which no client
            // matches. (More values → "more expressions than target columns";
            // a column list with fewer values → "more target columns than
            // expressions".)
            let msg = if tuple.len() > expected_tuple_len {
                "INSERT has more expressions than target columns"
            } else {
                "INSERT has more target columns than expressions"
            };
            return Err(EngineError::Unsupported(msg.into()));
        }
        // Fast path: no column-list permutation → tuple slot j
        // maps to schema column j. We can zip schema with tuple
        // and skip the `raw_tuple` staging allocation entirely.
        let values: Vec<Value<'static>> = if let Some(map) = &tuple_pos {
            // Permuted path: still need raw_tuple to index by `map[i]`. A
            // `DEFAULT` marker maps to None here and is resolved per-column
            // below (it has no column-free value).
            // v7.39 (round 523) — captured before the expressions are
            // consumed: only the EXPRESSION can say whether a value already
            // names an instant (see the fast path's note).
            let slot_is_tstz: Vec<bool> = tuple
                .iter()
                .map(|e| expr_names_an_instant(e, date_order))
                .collect();
            let raw_tuple: Vec<Option<Value<'static>>> = tuple
                .into_iter()
                .map(|e| {
                    if is_column_default_marker(&e) {
                        Ok(None)
                    } else {
                        values_cell_to_value(e, catalog, insert_sess, date_order).map(Some)
                    }
                })
                .collect::<Result<_, _>>()?;
            let mut out = Vec::with_capacity(schema_cols_len);
            for (i, col) in column_meta.iter().enumerate() {
                // v7.39 (round 470) — a column the statement did not name,
                // or named as `DEFAULT`, is "omitted" for MySQL's purposes.
                let omitted = match map[i] {
                    Some(j) => raw_tuple[j].is_none(),
                    None => true,
                };
                let mut raw = match map[i] {
                    Some(j) => match &raw_tuple[j] {
                        Some(v) => v.clone(),
                        None => resolve_column_default_free(col, clock, insert_sess)?,
                    },
                    None => resolve_column_default_free(col, clock, insert_sess)?,
                };
                if auto_increment_needs_value(col, &raw, mysql) {
                    let next = match auto_cursors.get(&i) {
                        Some(n) => *n,
                        None => match (mysql, pg_auto_cursor_seed(i, col, seq_floors)) {
                            (false, Some(from_sequence)) => from_sequence,
                            _ => auto_cursor_seed(table, i, col, seq_floors)?,
                        },
                    };
                    auto_cursors.insert(i, next + 1);
                    if first_auto.is_none() {
                        *first_auto = Some(next);
                    }
                    if first_auto_key.is_none() {
                        *first_auto_key = Some(next);
                    }
                    raw = Value::BigInt(next);
                } else if mysql
                    && col.auto_increment
                    && let Some(n) = explicit_auto_value(&raw)
                {
                    // v7.39 (round 433) — an explicit value inside a
                    // multi-row INSERT raises the counter for the LATER rows
                    // of the same statement, measured on MariaDB 11:
                    // `(NULL,·),(7,·),(NULL,·)` yields 1, 7, 8. SPG derives
                    // the next value from the table's current max, which has
                    // not moved yet mid-statement, so the third row used to
                    // land on 2 — a value the statement had already handed
                    // out on a wider table, and a silent drift from MySQL's
                    // ids either way. A LOWER explicit value never pulls the
                    // counter back (`(50,·),(3,·),(NULL,·)` yields 51), so
                    // the seed still comes from the table.
                    let cursor = match auto_cursors.get(&i) {
                        Some(c) => *c,
                        None => auto_cursor_seed(table, i, col, seq_floors)?,
                    };
                    auto_cursors.insert(i, cursor.max(n.saturating_add(1)));
                    // v7.40.11 — an explicit key does NOT move
                    // `LAST_INSERT_ID()` (measured: it still reads the
                    // earlier insert's value), but it IS what the OK
                    // packet reports and what JDBC hands back from
                    // `getGeneratedKeys()`. Measured on MySQL 9.7.2
                    // through a driver reading the packet:
                    // `INSERT INTO t (id, n) VALUES (100, 3)` reports
                    // 100.
                    if first_auto_key.is_none() {
                        *first_auto_key = Some(n);
                    }
                }
                // v7.39 (round 263) — a COMPOSITE column relabels + coerces
                // its value through the declared type first; ROW()'s
                // placeholder names would otherwise be stored and the
                // read side, which looks fields up by name, would rebuild
                // an all-NULL record.
                let raw = crate::conversions::normalize_composite_for_column(
                    raw.into_owned(),
                    col,
                    catalog,
                )?;
                let raw = crate::conversions::mysql_bytes_for_column(raw, col.ty, mysql);
                // v7.39 (round 434) — `INSERT IGNORE` bends a value that
                // would otherwise raise, so a MySQL bulk load never stops
                // mid-file. Values the ordinary path accepts are untouched.
                // v7.39 (round 470) — a non-strict `sql_mode` bends the same
                // values `INSERT IGNORE` bends. Same conversion, different
                // trigger: one is per-statement, the other per-session.
                // v7.39 (round 470) — a strict MySQL session refuses an
                // OMITTED NOT NULL column with its own error, not the
                // not-null one: MariaDB says `Field 'n' doesn't have a
                // default value` (1364), which is what a migration tool
                // branches on, where an explicit NULL is 1048. The generic
                // not-null check downstream cannot tell the two apart —
                // only here is it known that the column was never named.
                if mysql && !non_strict && !ignore && omitted && raw.is_null() && !col.nullable {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "Field '{}' doesn't have a default value",
                        col.name
                    )));
                }
                // v7.39 (round 470) — non-strict bends a SUPPLIED value that
                // would not fit, and fills an OMITTED column; it does not
                // bend an explicit NULL, which MariaDB still rejects with
                // 1048 whatever the mode.
                // v7.39 — a STRICT MySQL session refuses in MySQL's words.
                //
                // The bend path below has spoken MySQL since round 470 —
                // `Out of range value for column 'n' at row 1`, errno 1264
                // — and the refusal path spoke PostgreSQL's: `integer out
                // of range`, `value too long for type character
                // varying(3)`, and a numeric overflow that leaked its
                // `DETAIL:` clause into the message. Same failure, two
                // vocabularies, and only one of them was the one the
                // client asked for by connecting to a MySQL port.
                //
                // Classification happens ONCE, in `mysql_fit_error`, which
                // derives from the warning classifier. The strict codes
                // are not simply the warning's: a too-long string warns
                // 1265 `Data truncated` and refuses 1406 `Data too long`,
                // both code and wording (measured on 9.7.2).
                mysql_strict_refuse(
                    FitMode {
                        mysql,
                        non_strict,
                        ignore,
                    },
                    &raw,
                    col,
                    row_no,
                    omitted,
                )?;
                let raw = if ignore || (non_strict && (omitted || !raw.is_null())) {
                    // v7.38.18 (C12) — bend it, and say what was bent.
                    let before = raw.clone();
                    let bent = crate::conversions::mysql_ignore_fit(raw, col);
                    if let Some(w) =
                        crate::conversions::mysql_fit_warning(&before, &bent, col, row_no, omitted)
                    {
                        warnings_out.push(w);
                    }
                    bent
                } else {
                    raw
                };
                let raw = crate::eval::session_read_temporal_text(raw, col.ty, session_zone);
                let coerced = coerce_value(raw, col.ty, &col.name, i)
                    .map_err(|e| mysql_datetime_column_error(e, mysql, &col.name, row_no))?;
                let src_instant = map[i].is_some_and(|j| slot_is_tstz[j]);
                let coerced = localize_assignment_to_tstz(coerced, col, src_instant, session_zone);
                let coerced = naive_assignment_from_tstz(coerced, col, src_instant, session_zone);
                enforce_enum_label(enum_label_lookup, i, &col.name, &coerced)?;
                let coerced = canonicalize_set_value(set_variant_lookup, i, &col.name, coerced)?;
                let coerced = crate::conversions::truncate_to_column_fsp(coerced, col);
                let coerced = crate::conversions::round_to_column_float_md(coerced, col)?;
                check_unsigned_range(&coerced, col, i)?;
                out.push(coerced);
            }
            out
        } else {
            // 1-1 mapping fast path: single Vec alloc, no raw_tuple.
            // v7.38 (read01 sweep) — a short row (fewer values than columns, no
            // column list) fills its trailing columns from their DEFAULT / NULL.
            let mut out = Vec::with_capacity(schema_cols_len);
            let tuple_len = tuple.len();
            let mut tuple_iter = tuple.into_iter();
            for (i, col) in column_meta.iter().enumerate() {
                // v7.39 (round 523) — whether the VALUES expression already
                // names an instant, which only the EXPRESSION can say: SPG
                // keeps timestamptz in the same `Value::Timestamp` as a
                // naive one, so by the time there is a value the two are
                // indistinguishable.
                let mut src_is_tstz = false;
                let mut raw = if i < tuple_len {
                    let e = tuple_iter.next().expect("i < tuple_len has a value");
                    if is_column_default_marker(&e) {
                        resolve_column_default_free(col, clock, insert_sess)?
                    } else {
                        src_is_tstz = expr_names_an_instant(&e, date_order);
                        values_cell_to_value(e, catalog, insert_sess, date_order)?
                    }
                } else {
                    resolve_column_default_free(col, clock, insert_sess)?
                };
                if auto_increment_needs_value(col, &raw, mysql) {
                    let next = match auto_cursors.get(&i) {
                        Some(n) => *n,
                        None => match (mysql, pg_auto_cursor_seed(i, col, seq_floors)) {
                            (false, Some(from_sequence)) => from_sequence,
                            _ => auto_cursor_seed(table, i, col, seq_floors)?,
                        },
                    };
                    auto_cursors.insert(i, next + 1);
                    if first_auto.is_none() {
                        *first_auto = Some(next);
                    }
                    if first_auto_key.is_none() {
                        *first_auto_key = Some(next);
                    }
                    raw = Value::BigInt(next);
                } else if mysql
                    && col.auto_increment
                    && let Some(n) = explicit_auto_value(&raw)
                {
                    // v7.39 (round 433) — an explicit value inside a
                    // multi-row INSERT raises the counter for the LATER rows
                    // of the same statement, measured on MariaDB 11:
                    // `(NULL,·),(7,·),(NULL,·)` yields 1, 7, 8. SPG derives
                    // the next value from the table's current max, which has
                    // not moved yet mid-statement, so the third row used to
                    // land on 2 — a value the statement had already handed
                    // out on a wider table, and a silent drift from MySQL's
                    // ids either way. A LOWER explicit value never pulls the
                    // counter back (`(50,·),(3,·),(NULL,·)` yields 51), so
                    // the seed still comes from the table.
                    let cursor = match auto_cursors.get(&i) {
                        Some(c) => *c,
                        None => auto_cursor_seed(table, i, col, seq_floors)?,
                    };
                    auto_cursors.insert(i, cursor.max(n.saturating_add(1)));
                    // v7.40.11 — an explicit key does NOT move
                    // `LAST_INSERT_ID()` (measured: it still reads the
                    // earlier insert's value), but it IS what the OK
                    // packet reports and what JDBC hands back from
                    // `getGeneratedKeys()`. Measured on MySQL 9.7.2
                    // through a driver reading the packet:
                    // `INSERT INTO t (id, n) VALUES (100, 3)` reports
                    // 100.
                    if first_auto_key.is_none() {
                        *first_auto_key = Some(n);
                    }
                }
                let raw = crate::conversions::normalize_composite_for_column(raw, col, catalog)?;
                let raw = crate::conversions::mysql_bytes_for_column(raw, col.ty, mysql);
                // v7.39 (round 434) — `INSERT IGNORE` bends a value that
                // would otherwise raise, so a MySQL bulk load never stops
                // mid-file. Values the ordinary path accepts are untouched.
                // v7.39 (round 470) — a non-strict `sql_mode` bends the same
                // values `INSERT IGNORE` bends. Same conversion, different
                // trigger: one is per-statement, the other per-session.
                // v7.39 (round 470) — the positional path names every column,
                // so nothing here is omitted and an explicit NULL stays an
                // explicit NULL.
                // The positional path asks the SAME question the named
                // path does. The first cut of this fix only guarded the
                // named one, so `INSERT INTO t VALUES (999)` — the shape
                // every probe here uses — still answered in PostgreSQL's
                // words. One decision, two call sites, one of them missed:
                // the exact shape this release is about.
                mysql_strict_refuse(
                    FitMode {
                        mysql,
                        non_strict,
                        ignore,
                    },
                    &raw,
                    col,
                    row_no,
                    false,
                )?;
                let raw = if ignore || non_strict {
                    // v7.38.18 (C12) — bend it, and say what was bent.
                    let before = raw.clone();
                    let bent = crate::conversions::mysql_ignore_fit(raw, col);
                    if let Some(w) =
                        crate::conversions::mysql_fit_warning(&before, &bent, col, row_no, false)
                    {
                        warnings_out.push(w);
                    }
                    bent
                } else {
                    raw
                };
                let raw = crate::eval::session_read_temporal_text(raw, col.ty, session_zone);
                let raw = crate::eval::session_read_temporal_text(raw, col.ty, session_zone);
                let coerced = coerce_value(raw, col.ty, &col.name, i)?;
                let coerced = localize_assignment_to_tstz(coerced, col, src_is_tstz, session_zone);
                let coerced = naive_assignment_from_tstz(coerced, col, src_is_tstz, session_zone);
                enforce_enum_label(enum_label_lookup, i, &col.name, &coerced)?;
                let coerced = canonicalize_set_value(set_variant_lookup, i, &col.name, coerced)?;
                let coerced = crate::conversions::truncate_to_column_fsp(coerced, col);
                let coerced = crate::conversions::round_to_column_float_md(coerced, col)?;
                check_unsigned_range(&coerced, col, i)?;
                out.push(coerced);
            }
            out
        };
        all_values.push(values);
    }
    Ok(all_values)
}

/// The parts of an INSERT its finish reads (its rows are gone by then).
#[derive(Clone, Copy)]
struct InsertTarget<'a> {
    table: &'a str,
    alias: Option<&'a str>,
    returning: Option<&'a Vec<spg_sql::ast::SelectItem>>,
}

/// What [`insert_parsed_rows`] hands back: the RETURNING rows, trigger SQL
/// to run, the affected count, the ON CONFLICT update pairs, the OLD image
/// and `xmax` of each RETURNING row.
type InsertApplied = (
    Vec<Vec<Value<'static>>>,
    Vec<triggers::DeferredEmbeddedStmt>,
    usize,
    Vec<(
        spg_storage::row_header::RowId,
        spg_storage::row_header::RowId,
    )>,
    Vec<Vec<Value<'static>>>,
    Vec<i64>,
);

/// 9.2.0 (L1c) — what an INSERT worked out next to readers takes into the
/// latch that writes it.
#[cfg(feature = "std")]
struct LatchedInsert<'a> {
    table: &'a str,
    qualified: bool,
    /// No trigger, rule, exclusion constraint or MySQL upsert accounting,
    /// and no row an ON CONFLICT DO NOTHING skipped.
    fits: bool,
    uniqueness: &'a [spg_storage::UniquenessConstraint],
    mysql: bool,
    functions: Option<&'a spg_storage::Catalog>,
    xmin: u64,
    inplace: bool,
    prune_horizon: u64,
    column_meta: &'a [ColumnSchema],
    trigger_session_cfg: Option<&'a str>,
    returning: bool,
    mysql_dialect: bool,
}

#[cfg(feature = "std")]
impl crate::Engine {
    /// 9.2.0 (L1c) — write an in-place transaction's INSERT, worked out
    /// next to readers, under a short latch on its table. Under the latch:
    /// each row an ON CONFLICT DO UPDATE replaces must still be the
    /// version it read, and the new rows' unique keys must still be free
    /// in the table as it is now (a writer outside a transaction claims no
    /// key, so it may have committed one since; one inside a transaction
    /// could not have, because this statement claimed its keys). Anything
    /// else — or a shape this does not take — goes back whole to a row
    /// section (`NeedsRowSection`), which runs it as before.
    fn insert_latched(
        &mut self,
        l: &LatchedInsert<'_>,
        all_values: Vec<Vec<Value<'static>>>,
        pending_updates: Vec<(usize, Vec<Value<'static>>, Vec<Value<'static>>)>,
        raised_notices: &mut Vec<(crate::NoticeSeverity, alloc::string::String)>,
    ) -> Result<InsertApplied, EngineError> {
        let read = self
            .active_catalog()
            .get_written(l.table, l.qualified)
            .ok_or_else(|| {
                EngineError::Storage(StorageError::TableNotFound {
                    name: l.table.into(),
                })
            })?;
        let key = read.schema().name.clone();
        let back = || EngineError::NeedsRowSection(alloc::vec![key.clone()]);
        let updated: Vec<crate::latched_update::UpdatedRow> = pending_updates
            .iter()
            .map(|(pos, new, old)| (*pos, old.clone(), new.clone()))
            .collect();
        if !l.fits || !self.update_checks_hold_later(read, &updated) {
            return Err(back());
        }
        let positions: Vec<usize> = pending_updates.iter().map(|(pos, _, _)| *pos).collect();
        let Some(targets) = self.read_targets(&key, &positions) else {
            return Err(back());
        };
        let written = self.write_latched(
            &key,
            |cat: &spg_storage::Catalog,
             live: &spg_storage::snapshot::Snapshot,
             (rows, _): &(Vec<Vec<Value<'static>>>, _)| {
                cat.get_by_key(&key)
                    .is_some_and(|t| crate::latched_update::rows_unchanged(t, &targets))
                    && enforce_uniqueness_inserts(cat, l.table, l.uniqueness, rows, l.mysql, live)
                        .is_ok()
                    && enforce_unique_index_inserts(cat, l.table, rows, l.mysql, live).is_ok()
            },
            (all_values, pending_updates),
            |table: &mut spg_storage::Table, (rows, pending)| {
                table.set_prune_horizon(l.prune_horizon);
                insert_parsed_rows(
                    table,
                    l.functions,
                    l.xmin,
                    None,
                    l.inplace,
                    rows,
                    pending,
                    &[],
                    &[],
                    l.column_meta,
                    l.table,
                    l.trigger_session_cfg,
                    l.returning,
                    raised_notices,
                    l.mysql_dialect,
                )
            },
        )?;
        written.ok_or_else(back)
    }
}

/// Stage 3 — insert the surviving rows under a mutable table borrow,
/// firing BEFORE / AFTER row triggers (which may rewrite or skip a row
/// and emit deferred embedded SQL), then apply the queued ON CONFLICT
/// DO UPDATE rewrites. Returns the RETURNING projection rows, the
/// deferred trigger statements, and the affected-row count.
// v7.37.15 Phase C — the `xmin` parameter below carries the writer
// version every row in this batch stamps on its `xmin`. The caller
// pre-fetches it via `Engine::writer_version_for_current_stmt` so
// all rows in the same statement share xmin (atomic commit at the
// tx boundary).
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
/// v7.39 (round 130) — one per action a MERGE actually took, captured so a
/// trailing `RETURNING` can project `merge_action()` / `OLD.*` / `NEW.*` / the
/// target+source aliases after the plan applies.
struct MergeRetRecord {
    action: &'static str,
    /// The row as `t.*` sees it: NEW for UPDATE/INSERT, the deleted row for DELETE.
    target_final: Vec<Value<'static>>,
    /// Pre-image (UPDATE/DELETE); `None` (→ NULL block) for INSERT.
    old: Option<Vec<Value<'static>>>,
    /// Post-image (UPDATE/INSERT); `None` (→ NULL block) for DELETE.
    new: Option<Vec<Value<'static>>>,
    /// The source row that drove this action (for `s.*` references).
    source: Vec<Value<'static>>,
}

/// v7.39 (round 427) — how MySQL counts a row an upsert resolved by
/// UPDATING an existing one. Measured on MariaDB 11, per row:
///
/// | shape                                    | ON DUPLICATE | REPLACE |
/// |------------------------------------------|--------------|---------|
/// | no conflict (plain insert)               | 1            | 1       |
/// | conflict, row CHANGED                    | 2            | 2       |
/// | conflict, row identical to what was there| 0            | 1       |
///
/// (`ON DUPLICATE` counts the update as delete+insert only when it really
/// changed something; `REPLACE` still charges for the insert either way.)
/// `None` is the PG dialect, where every affected row counts 1.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MysqlUpsertCount {
    OnDuplicate,
    Replace,
}

fn insert_parsed_rows(
    table: &mut spg_storage::Table,
    // 8.0.3 — the user functions an expression index may call; see
    // `expr_index::function_scope`.
    functions: Option<&spg_storage::Catalog>,
    xmin: u64,
    // v7.39 (round 427) — MySQL's per-row upsert accounting; None keeps
    // PG's "one per affected row".
    mysql_upsert: Option<MysqlUpsertCount>,
    // v7.37.15 (Phase C.3, step 4b) — in-place kill switch, threaded
    // from the caller (fetched before the table mut borrow). When on,
    // the ON CONFLICT DO UPDATE pass below tombstones + inserts instead
    // of in-place update_row. Default OFF → legacy update_row.
    inplace: bool,
    all_values: Vec<Vec<Value<'static>>>,
    pending_updates: Vec<(usize, Vec<Value<'static>>, Vec<Value<'static>>)>,
    before_insert_triggers: &[(
        spg_storage::FunctionDef,
        alloc::string::String,
        alloc::string::String,
    )],
    after_insert_triggers: &[(
        spg_storage::FunctionDef,
        alloc::string::String,
        alloc::string::String,
    )],
    column_meta: &[ColumnSchema],
    table_name: &str,
    trigger_session_cfg: Option<&str>,
    returning_enabled: bool,
    // v7.39 (round 757, F31-B3) — RAISE messages surface here; the
    // caller queues them into the session (this is a free fn, no self).
    raised_notices: &mut Vec<(crate::NoticeSeverity, alloc::string::String)>,
    // v7.39.2 — for the stored generated columns applied per row below.
    mysql_dialect: bool,
) -> Result<
    (
        Vec<Vec<Value<'static>>>,
        Vec<triggers::DeferredEmbeddedStmt>,
        usize,
        // v7.37.17 (E4 r3) — (old, new) RowId pairs from the
        // ON CONFLICT DO UPDATE tombstone+insert branch, for the
        // RC rebase's pair-atomic conflict handling.
        Vec<(
            spg_storage::row_header::RowId,
            spg_storage::row_header::RowId,
        )>,
        // v7.39 (r129) — per-returning-row OLD image, aligned 1:1 with the
        // returning rows: a NULL block for a plain insert, the pre-update row
        // for an ON CONFLICT DO UPDATE. Empty when RETURNING is off.
        Vec<Vec<Value<'static>>>,
        // v7.38.2 (sentori report 5) — per-returning-row xmax for the
        // `RETURNING (xmax = 0) AS is_new` idiom: 0 for a plain insert, the
        // writer version (nonzero) for an ON CONFLICT DO UPDATE row, matching
        // PG18's observable split. Empty when RETURNING is off.
        Vec<i64>,
    ),
    EngineError,
> {
    let arity = column_meta.len();
    // v7.38.16 — an index keyed on an expression takes its key from here:
    // storage has no evaluator, so an insert that does not carry the keys
    // leaves the index unusable until something rebuilds it. Parse once
    // per statement; `None` for the ordinary table, which pays nothing.
    crate::expr_index::refresh(table, functions)?;
    let expr_plan = crate::expr_index::ExprKeyPlan::for_table(table)?;
    let mut affected = 0usize;
    let mut oc_pairs: Vec<(
        spg_storage::row_header::RowId,
        spg_storage::row_header::RowId,
    )> = Vec::new();
    // v7.9.4 — keep RETURNING projection rows separate per
    // INSERT and per UPDATE branch so DO UPDATE pushes the new
    // post-update state, not the incoming-only values.
    let mut returning_rows: Vec<Vec<Value<'static>>> = Vec::new();
    // v7.39 (r129) — OLD image aligned with returning_rows (see return type).
    let mut old_images: Vec<Vec<Value<'static>>> = Vec::new();
    // v7.38.2 — per-returning-row xmax (see return type).
    let mut ret_xmax: Vec<i64> = Vec::new();
    // v7.12.7 — collect embedded SQL emitted by any trigger
    // fire across the row loop; engine drains the queue after
    // the table mut borrow drops.
    let mut deferred_embedded: Vec<triggers::DeferredEmbeddedStmt> = Vec::new();
    'rowloop: for values in all_values {
        let mut row = Row::new(values);
        // v7.12.4 — BEFORE INSERT row-level triggers. Each
        // trigger may rewrite NEW cells (e.g. populate
        // `search_vector := to_tsvector(...)`) and may return
        // NULL to skip the row entirely.
        for (fd, when, tgname) in before_insert_triggers {
            // v7.39 (round 138) — WHEN filter over the incoming NEW row.
            if !triggers::trigger_when_holds(when, Some(&row), None, column_meta)? {
                continue;
            }
            let raise_sink = triggers::NoticeSink::default();
            let fired = triggers::fire_row_trigger(
                fd,
                Some(row.clone()),
                None,
                table_name,
                column_meta,
                &[],
                trigger_session_cfg,
                false,
                &triggers::TgMeta {
                    op: "INSERT",
                    name: tgname,
                    level: "ROW",
                },
                Some(&raise_sink),
            );
            raised_notices.extend(raise_sink.into_inner());
            let (outcome, deferred) =
                fired.map_err(|e| crate::triggers::trigger_error_to_engine(e))?;
            deferred_embedded.extend(deferred);
            match outcome {
                triggers::TriggerOutcome::Row(r) => row = r,
                triggers::TriggerOutcome::Skip => continue 'rowloop,
            }
        }
        // v7.39 (read01 round 82) — a stored generated column is computed AFTER
        // the BEFORE trigger runs, not before: PG's order is BEFORE trigger →
        // generated columns → write. The pre-loop `apply_generated_stored_columns`
        // saw only the incoming NEW, so `w GENERATED AS (v*2)` kept the value for
        // the ORIGINAL v when a BEFORE trigger changed `NEW.v`. Recompute here
        // over the trigger's output. (No-op when there are no generated columns.)
        if !before_insert_triggers.is_empty() {
            let mut one = [core::mem::take(&mut row.values)];
            apply_generated_stored_columns(column_meta, &mut one, mysql_dialect)?;
            row.values = core::mem::take(&mut one[0]);
        }
        if returning_enabled {
            returning_rows.push(row.values.clone());
            // A plain insert has no prior row — OLD is all-NULL.
            old_images.push(alloc::vec![Value::Null; arity]);
            // A fresh row: PG's xmax is 0 — the "is_new" answer.
            ret_xmax.push(0);
        }
        // v7.12.4 — clone for the AFTER trigger view; insert
        // moves the row into the table.
        let inserted = row.clone();
        // v7.37.15 Phase C — every row in this insert statement
        // shares the caller-supplied xmin so concurrent readers
        // see all the rows commit together (autocommit) or stay
        // hidden until the enclosing tx COMMIT (explicit tx).
        let expr_keys = match &expr_plan {
            Some(plan) => {
                let schema = table.schema().clone();
                let mut ctx = crate::eval::EvalContext::new(&schema.columns, None);
                ctx.catalog = functions;
                Some(plan.keys_for(&row.values, &ctx)?)
            }
            None => None,
        };
        table.insert_with_xmin_keyed(row, xmin, expr_keys.as_deref())?;
        affected += 1;
        // v7.12.4 — AFTER INSERT row-level triggers fire post-
        // write. Return value is ignored (PG semantics); we
        // surface any error from the body up to the caller.
        for (fd, when, tgname) in after_insert_triggers {
            // v7.39 (round 138) — WHEN filter over the inserted NEW row.
            if !triggers::trigger_when_holds(when, Some(&inserted), None, column_meta)? {
                continue;
            }
            let raise_sink = triggers::NoticeSink::default();
            let fired = triggers::fire_row_trigger(
                fd,
                Some(inserted.clone()),
                None,
                table_name,
                column_meta,
                &[],
                trigger_session_cfg,
                true,
                &triggers::TgMeta {
                    op: "INSERT",
                    name: tgname,
                    level: "ROW",
                },
                Some(&raise_sink),
            );
            raised_notices.extend(raise_sink.into_inner());
            let (_outcome, deferred) =
                fired.map_err(|e| crate::triggers::trigger_error_to_engine(e))?;
            deferred_embedded.extend(deferred);
        }
    }
    // v7.9.9 — apply ON CONFLICT DO UPDATE rewrites collected
    // in the conflict-resolution pass. update_row handles
    // index maintenance + body re-encoding.
    for (pos, new_row, old_row) in pending_updates {
        // v7.39 (round 427) — MySQL charges an upsert-resolved-by-update as
        // delete+insert (2) only when the row really changed; an ON
        // DUPLICATE that rewrote identical values counts 0, while a REPLACE
        // still charges 1 for its insert. Compute before `old_row` moves.
        let row_changed = new_row != old_row;
        if returning_enabled {
            returning_rows.push(new_row.clone());
            // DO UPDATE: OLD is the pre-update conflicting row.
            old_images.push(old_row);
            // A conflict-updated row: PG reports a nonzero xmax; the writer
            // version is this statement's nonzero stand-in.
            ret_xmax.push(xmin as i64);
        }
        if inplace {
            // MVCC: tombstone the conflicting old version (xmax = xmin)
            // + append the DO UPDATE result as a new version (xmin).
            let old_rid = table.rowids().get(pos).copied();
            not_updated_concurrently(table, pos, xmin)?;
            let _ = table.mark_row_deleted(pos, xmin);
            // 9.0.3 — the new version carries the keys the fresh rows
            // above carry; see `ExprKeyPlan::row_keys`.
            let keys = match &expr_plan {
                Some(plan) => {
                    let columns = table.schema().columns.clone();
                    Some(plan.row_keys(&columns, &new_row, functions)?)
                }
                None => None,
            };
            table
                .insert_with_xmin_keyed(Row::new(new_row), xmin, keys.as_deref())
                .map_err(EngineError::Storage)?;
            if let (Some(o), Some(n)) = (
                old_rid,
                table
                    .rowids()
                    .get(table.rowids().len().wrapping_sub(1))
                    .copied(),
            ) {
                oc_pairs.push((o, n));
            }
        } else {
            table.update_row(pos, new_row)?;
        }
        affected += match (mysql_upsert, row_changed) {
            (Some(_), true) => 2,
            (Some(MysqlUpsertCount::OnDuplicate), false) => 0,
            (Some(MysqlUpsertCount::Replace), false) => 1,
            (None, _) => 1,
        };
    }
    Ok((
        returning_rows,
        deferred_embedded,
        affected,
        oc_pairs,
        old_images,
        ret_xmax,
    ))
}

/// v7.39 (SQLSTATE fidelity) — PG's full 23502 message needs the
/// relation name the storage error can't carry; DML entry points
/// wrap their results through this.
fn enrich_not_null(e: EngineError, table: &str) -> EngineError {
    match e {
        EngineError::Storage(spg_storage::StorageError::NullInNotNull { column }) => {
            EngineError::Unsupported(alloc::format!(
                "null value in column \"{column}\" of relation \"{table}\" \
                 violates not-null constraint"
            ))
        }
        other => other,
    }
}

/// v7.39 (round 150) — relation reads of a CTE body, for the
/// no-RETURNING-reference guard. Modifying bodies reuse the deep
/// SELECT walker via a synthetic SELECT carrying their expression
/// slots (the acl privilege pass uses the same trick), so subquery
/// references are seen too.
pub(crate) fn collect_cte_body_reads(
    body: &spg_sql::ast::CteBody,
    into: &mut alloc::collections::BTreeSet<String>,
) {
    match body {
        spg_sql::ast::CteBody::Select(s) => crate::acl::collect_read_tables(s, into),
        spg_sql::ast::CteBody::Insert(b) => collect_insert_reads(b, into),
        spg_sql::ast::CteBody::Update(b) => collect_update_reads(b, into),
        spg_sql::ast::CteBody::Delete(b) => collect_delete_reads(b, into),
        spg_sql::ast::CteBody::Merge(b) => collect_merge_reads(b, into),
    }
}

fn push_items(sub: &mut spg_sql::ast::SelectStatement, items: &[SelectItem]) {
    for item in items {
        sub.items.push(item.clone());
    }
}

fn push_expr(sub: &mut spg_sql::ast::SelectStatement, e: &spg_sql::ast::Expr) {
    sub.items.push(SelectItem::Expr {
        expr: e.clone(),
        alias: None,
    });
}

pub(crate) fn collect_insert_reads(
    i: &spg_sql::ast::InsertStatement,
    into: &mut alloc::collections::BTreeSet<String>,
) {
    let mut sub = spg_sql::ast::SelectStatement::default();
    for row in &i.rows {
        for e in row {
            push_expr(&mut sub, e);
        }
    }
    if let Some(oc) = &i.on_conflict
        && let spg_sql::ast::OnConflictAction::Update {
            assignments,
            where_,
        } = &oc.action
    {
        for (_, e) in assignments {
            push_expr(&mut sub, e);
        }
        if let Some(w) = where_ {
            push_expr(&mut sub, w);
        }
    }
    if let Some(r) = &i.returning {
        push_items(&mut sub, r);
    }
    crate::acl::collect_read_tables(&sub, into);
    if let Some(src) = &i.select_source {
        crate::acl::collect_read_tables(src, into);
    }
}

pub(crate) fn collect_update_reads(
    u: &spg_sql::ast::UpdateStatement,
    into: &mut alloc::collections::BTreeSet<String>,
) {
    let mut sub = spg_sql::ast::SelectStatement::default();
    for (_, e) in &u.assignments {
        push_expr(&mut sub, e);
    }
    sub.where_ = u.where_.clone();
    if let Some(r) = &u.returning {
        push_items(&mut sub, r);
    }
    crate::acl::collect_read_tables(&sub, into);
}

pub(crate) fn collect_delete_reads(
    d: &spg_sql::ast::DeleteStatement,
    into: &mut alloc::collections::BTreeSet<String>,
) {
    let mut sub = spg_sql::ast::SelectStatement::default();
    sub.where_ = d.where_.clone();
    if let Some(r) = &d.returning {
        push_items(&mut sub, r);
    }
    crate::acl::collect_read_tables(&sub, into);
}

pub(crate) fn collect_merge_reads(
    m: &spg_sql::ast::MergeStatement,
    into: &mut alloc::collections::BTreeSet<String>,
) {
    if let Some(src) = &m.source_select {
        crate::acl::collect_read_tables(src, into);
    } else {
        into.insert(m.source.clone());
    }
    let mut sub = spg_sql::ast::SelectStatement::default();
    push_expr(&mut sub, &m.on);
    for clause in &m.clauses {
        if let Some(c) = &clause.condition {
            push_expr(&mut sub, c);
        }
        match &clause.action {
            spg_sql::ast::MergeAction::Insert { values, .. } => {
                for v in values {
                    push_expr(&mut sub, v);
                }
            }
            spg_sql::ast::MergeAction::Update { assignments } => {
                for (_, e) in assignments {
                    push_expr(&mut sub, e);
                }
            }
            spg_sql::ast::MergeAction::Delete | spg_sql::ast::MergeAction::DoNothing => {}
        }
    }
    if let Some(r) = &m.returning {
        push_items(&mut sub, r);
    }
    crate::acl::collect_read_tables(&sub, into);
}

// ---------------------------------------------------------------------------
// v7.39 (round 157) — write-path CTE-shadows-table support. The write-path
// CTE machinery installs temps on the LIVE catalog, so a CTE that shadows a
// real table gets a renamed temp (`__cte_shadow_<name>`) and every READ
// reference to the name is rewritten to it, honouring PG's WITH scoping:
//   * the shadowing CTE's own (non-recursive) body still sees the real
//     table (probe P2/P8); a RECURSIVE self-reference is the CTE (P6);
//   * later sibling bodies and the outer statement see the CTE (P1-P5);
//   * DML TARGETS are never renamed — they resolve to real relations only
//     (probe P6/P7: `INSERT INTO t … FROM t` writes the table, reads the CTE);
//   * a nested WITH that REDEFINES the name owns it for its whole subtree.
// After rewriting, the caller re-collects the statement's read set: any
// surviving reference to the old name means the rewriter missed a spot —
// fail with the historic honest error instead of silently reading the table.

/// The historic honest error for an unsupported shadow shape.
fn cte_shadow_err(name: &str) -> EngineError {
    EngineError::Unsupported(alloc::format!(
        "CTE name {name:?} shadows an existing table; rename the CTE"
    ))
}

/// v7.39 (round 157) — post-rewrite verification: any surviving read of a
/// renamed (shadowed) name means the rewriter missed a reference — fail
/// honestly instead of silently reading the real table.
fn shadow_rename_leak_check(
    renames: &[(String, String)],
    reads: &alloc::collections::BTreeSet<String>,
) -> Result<(), EngineError> {
    for (old, _) in renames {
        if reads.iter().any(|t| t.eq_ignore_ascii_case(old)) {
            return Err(cte_shadow_err(old));
        }
    }
    Ok(())
}

fn rename_rel_in_table_ref(t: &mut spg_sql::ast::TableRef, old: &str, new: &str) {
    if let Some(sub) = &mut t.lateral_subquery {
        rename_rel_in_select(sub, old, new);
        return;
    }
    let synthetic = t.unnest_expr.is_some()
        || t.generate_series_args.is_some()
        || t.jsonb_each_text_arg.is_some()
        || t.table_fn_call.is_some();
    if synthetic {
        // The synthetic sources aren't tables, but their argument
        // expressions may carry subqueries that read the name.
        if let Some(e) = &mut t.unnest_expr {
            rename_rel_in_expr(e, old, new);
        }
        if let Some(args) = &mut t.generate_series_args {
            for a in args {
                rename_rel_in_expr(a, old, new);
            }
        }
        if let Some((_, e)) = &mut t.jsonb_each_text_arg {
            rename_rel_in_expr(e, old, new);
        }
        if let Some(b) = &mut t.table_fn_call {
            for a in &mut b.1 {
                rename_rel_in_expr(a, old, new);
            }
        }
        return;
    }
    if t.name.eq_ignore_ascii_case(old) {
        // Keep the user-visible alias: an unaliased table ref is referred
        // to by its name in column qualifiers, which must keep resolving.
        if t.alias.is_none() {
            t.alias = Some(t.name.clone());
        }
        t.name = new.into();
    }
}

fn rename_rel_in_expr(e: &mut spg_sql::ast::Expr, old: &str, new: &str) {
    use spg_sql::ast::Expr;
    crate::expr_analysis::rewrite_nodes_mut(e, &mut |n| match n {
        Expr::ScalarSubquery(s) => {
            rename_rel_in_select(s, old, new);
            true
        }
        Expr::Exists { subquery, .. } => {
            rename_rel_in_select(subquery, old, new);
            true
        }
        Expr::InSubquery { expr, subquery, .. } => {
            rename_rel_in_expr(expr, old, new);
            rename_rel_in_select(subquery, old, new);
            true
        }
        Expr::RowInSubquery { row, subquery, .. } | Expr::RowCmpSubquery { row, subquery, .. } => {
            for x in row {
                rename_rel_in_expr(x, old, new);
            }
            rename_rel_in_select(subquery, old, new);
            true
        }
        _ => false,
    });
}

pub(crate) fn rename_rel_in_select(s: &mut spg_sql::ast::SelectStatement, old: &str, new: &str) {
    // A nested WITH redefining the name owns it for this whole subtree.
    if s.ctes.iter().any(|c| c.name.eq_ignore_ascii_case(old)) {
        return;
    }
    for cte in &mut s.ctes {
        rename_rel_in_cte_body(&mut cte.body, old, new);
    }
    if let Some(from) = &mut s.from {
        rename_rel_in_table_ref(&mut from.primary, old, new);
        for j in &mut from.joins {
            rename_rel_in_table_ref(&mut j.table, old, new);
            if let Some(on) = &mut j.on {
                rename_rel_in_expr(on, old, new);
            }
        }
    }
    for item in &mut s.items {
        if let SelectItem::Expr { expr, .. } = item {
            rename_rel_in_expr(expr, old, new);
        }
    }
    if let Some(w) = &mut s.where_ {
        rename_rel_in_expr(w, old, new);
    }
    if let Some(h) = &mut s.having {
        rename_rel_in_expr(h, old, new);
    }
    if let Some(gs) = &mut s.group_by {
        for g in gs {
            rename_rel_in_expr(g, old, new);
        }
    }
    for o in &mut s.order_by {
        rename_rel_in_expr(&mut o.expr, old, new);
    }
    for (_, peer) in &mut s.unions {
        rename_rel_in_select(peer, old, new);
    }
}

fn rename_rel_in_returning(items: &mut Option<Vec<SelectItem>>, old: &str, new: &str) {
    if let Some(items) = items {
        for it in items.iter_mut() {
            if let SelectItem::Expr { expr, .. } = it {
                rename_rel_in_expr(expr, old, new);
            }
        }
    }
}

pub(crate) fn rename_rel_in_insert(i: &mut InsertStatement, old: &str, new: &str) {
    // `i.table` is the DML target — never renamed.
    for row in &mut i.rows {
        for e in row {
            rename_rel_in_expr(e, old, new);
        }
    }
    if let Some(src) = &mut i.select_source {
        rename_rel_in_select(src, old, new);
    }
    if let Some(oc) = &mut i.on_conflict
        && let spg_sql::ast::OnConflictAction::Update {
            assignments,
            where_,
        } = &mut oc.action
    {
        for (_, e) in assignments {
            rename_rel_in_expr(e, old, new);
        }
        if let Some(w) = where_ {
            rename_rel_in_expr(w, old, new);
        }
    }
    rename_rel_in_returning(&mut i.returning, old, new);
}

pub(crate) fn rename_rel_in_update(u: &mut spg_sql::ast::UpdateStatement, old: &str, new: &str) {
    for (_, e) in &mut u.assignments {
        rename_rel_in_expr(e, old, new);
    }
    if let Some(w) = &mut u.where_ {
        rename_rel_in_expr(w, old, new);
    }
    rename_rel_in_returning(&mut u.returning, old, new);
}

pub(crate) fn rename_rel_in_delete(d: &mut spg_sql::ast::DeleteStatement, old: &str, new: &str) {
    if let Some(w) = &mut d.where_ {
        rename_rel_in_expr(w, old, new);
    }
    rename_rel_in_returning(&mut d.returning, old, new);
}

pub(crate) fn rename_rel_in_merge(m: &mut spg_sql::ast::MergeStatement, old: &str, new: &str) {
    // `m.target` is the DML target — never renamed. The SOURCE is a read.
    if let Some(src) = &mut m.source_select {
        rename_rel_in_select(src, old, new);
    } else if m.source.eq_ignore_ascii_case(old) {
        if m.source_alias.is_none() {
            m.source_alias = Some(m.source.clone());
        }
        m.source = new.into();
    }
    rename_rel_in_expr(&mut m.on, old, new);
    for cl in &mut m.clauses {
        if let Some(c) = &mut cl.condition {
            rename_rel_in_expr(c, old, new);
        }
        match &mut cl.action {
            spg_sql::ast::MergeAction::Insert { values, .. } => {
                for v in values {
                    rename_rel_in_expr(v, old, new);
                }
            }
            spg_sql::ast::MergeAction::Update { assignments } => {
                for (_, e) in assignments {
                    rename_rel_in_expr(e, old, new);
                }
            }
            spg_sql::ast::MergeAction::Delete | spg_sql::ast::MergeAction::DoNothing => {}
        }
    }
    rename_rel_in_returning(&mut m.returning, old, new);
}

pub(crate) fn rename_rel_in_cte_body(body: &mut spg_sql::ast::CteBody, old: &str, new: &str) {
    match body {
        spg_sql::ast::CteBody::Select(s) => rename_rel_in_select(s, old, new),
        spg_sql::ast::CteBody::Insert(b) => rename_rel_in_insert(b, old, new),
        spg_sql::ast::CteBody::Update(b) => rename_rel_in_update(b, old, new),
        spg_sql::ast::CteBody::Delete(b) => rename_rel_in_delete(b, old, new),
        spg_sql::ast::CteBody::Merge(b) => rename_rel_in_merge(b, old, new),
    }
}

/// v7.39 (round 533) — rewrite an unqualified leaf that names a source
/// column into the correlated subquery the parser builds for a
/// qualified one.
fn resolve_unqualified_source_leaf(
    e: &mut Expr,
    in_target: &dyn Fn(&str) -> bool,
    in_source: &dyn Fn(&str) -> bool,
    from: &spg_sql::ast::FromClause,
    sub_where: Option<&Expr>,
    changed: &mut bool,
) -> Result<(), EngineError> {
    match e {
        Expr::Column(c) if c.qualifier.is_none() => {
            let target = in_target(&c.name);
            let source = in_source(&c.name);
            if target && source {
                return Err(EngineError::Unsupported(alloc::format!(
                    "column reference \"{}\" is ambiguous",
                    c.name
                )));
            }
            if source {
                *e = Expr::ScalarSubquery(alloc::boxed::Box::new(spg_sql::ast::SelectStatement {
                    where_token: spg_sql::ast::SrcToken::NONE,
                    having_token: spg_sql::ast::SrcToken::NONE,
                    locking: None,
                    ctes: Vec::new(),
                    distinct: false,
                    distinct_on: Vec::new(),
                    items: alloc::vec![spg_sql::ast::SelectItem::Expr {
                        expr: e.clone(),
                        alias: None,
                    }],
                    from: Some(from.clone()),
                    where_: sub_where.cloned(),
                    group_by: None,
                    group_by_all: false,
                    having: None,
                    unions: Vec::new(),
                    order_by: Vec::new(),
                    limit: None,
                    offset: None,
                    limit_with_ties: false,
                    window_check_exprs: Vec::new(),
                }));
                *changed = true;
            }
            Ok(())
        }
        Expr::Binary { lhs, rhs, .. } => {
            resolve_unqualified_source_leaf(lhs, in_target, in_source, from, sub_where, changed)?;
            resolve_unqualified_source_leaf(rhs, in_target, in_source, from, sub_where, changed)
        }
        Expr::Unary { expr, .. } | Expr::Cast { expr, .. } => {
            resolve_unqualified_source_leaf(expr, in_target, in_source, from, sub_where, changed)
        }
        Expr::FunctionCall { args, .. } => {
            for a in args {
                resolve_unqualified_source_leaf(a, in_target, in_source, from, sub_where, changed)?;
            }
            Ok(())
        }
        // Anything else keeps the scope it had; a subquery brings its
        // own FROM and is not this walk's business.
        _ => Ok(()),
    }
}

/// v7.40.0 — MySQL's own sentence for a value that is not a date.
///
/// PostgreSQL says `date/time field value out of range: "2020-99-99"`
/// and, where a different field order could have explained it, adds a
/// HINT naming its `DateStyle` GUC. MySQL 9.7.2 says
/// `Incorrect datetime value: '2020-99-99' for column 'made' at row 1`
/// — and the column and the row are known HERE and nowhere later, which
/// is why the rewrite is at this call site rather than at the wire.
fn mysql_datetime_column_error(
    e: EngineError,
    mysql: bool,
    col: &str,
    row_no: usize,
) -> EngineError {
    if !mysql {
        return e;
    }
    let EngineError::Eval(EvalError::TypeMismatch { detail }) = &e else {
        return e;
    };
    let Some(rest) = detail.strip_prefix("date/time field value out of range: ") else {
        return e;
    };
    let value = rest.lines().next().unwrap_or(rest).trim().trim_matches('"');
    EngineError::Eval(EvalError::TypeMismatch {
        detail: alloc::format!(
            "Incorrect datetime value: '{value}' for column '{col}' at row {row_no}"
        ),
    })
}

/// 9.2.0 (N4) — a row about to be updated or deleted must not have been
/// deleted by another transaction since the statement found it. Under
/// REPEATABLE READ the statement sees the row as of its snapshot while
/// another transaction has since committed a change to it; PostgreSQL
/// fails the statement, and so does this — stamping over it would have
/// kept the first deleter's stamp and added a new version beside it, a
/// lost update. The statement's own version is not a conflict (it can meet
/// a row twice).
fn not_updated_concurrently(
    table: &spg_storage::Table,
    pos: usize,
    own: u64,
) -> Result<(), EngineError> {
    targets_not_updated_concurrently(table, [pos], own, Stamped::Fail)
}

/// 9.2.0 — what a statement answers when a row it is about to write has
/// been stamped by another writer since its snapshot was taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stamped {
    /// Run again under a new snapshot (the host retries it, as it does a
    /// row-lock wait): READ COMMITTED takes a snapshot per statement, and
    /// PostgreSQL's READ COMMITTED writer goes on to the row's newest
    /// version instead of failing — so does MySQL's, whose writes read the
    /// latest rows at any level.
    Rerun,
    /// 40001: a transaction-wide snapshot cannot move.
    Fail,
}

/// Before a statement writes any of `positions`: is each still unstamped by
/// another writer? Checked before the first write, so a statement run
/// again has written nothing.
///
/// A READ COMMITTED UPDATE answered 40001 here: its snapshot was taken
/// while another transaction held the row, which then committed and let
/// go of its row lock before this statement asked for it — so the lock was
/// granted and the row, visible to the snapshot, carried the committed
/// stamp. PostgreSQL 18 never fails a READ COMMITTED write this way.
fn targets_not_updated_concurrently(
    table: &spg_storage::Table,
    positions: impl IntoIterator<Item = usize>,
    own: u64,
    answer: Stamped,
) -> Result<(), EngineError> {
    let stamped = positions.into_iter().any(|pos| {
        table
            .headers()
            .get(pos)
            .is_some_and(|h| h.xmax != spg_storage::row_header::XMAX_ALIVE && h.xmax != own)
    });
    match (stamped, answer) {
        (false, _) => Ok(()),
        (true, Stamped::Rerun) => Err(EngineError::LockWouldBlock),
        (true, Stamped::Fail) => Err(EngineError::SerializationFailure(
            "could not serialize access due to concurrent update".into(),
        )),
    }
}

impl crate::Engine {
    /// [`Stamped`] for the statement running now.
    pub(crate) fn stamped_answer(&self) -> Stamped {
        use spg_sql::ast::IsolationLevel as L;
        let tx_wide = matches!(
            self.current_isolation_level(),
            L::RepeatableRead | L::Serializable
        );
        if tx_wide && !self.sess().speaks_mysql {
            Stamped::Fail
        } else {
            Stamped::Rerun
        }
    }

    /// [`targets_not_updated_concurrently`] on `table` as this statement
    /// sees it; an autocommit statement run again lets go of the row locks
    /// it took (its next run takes a new version).
    fn targets_unstamped(
        &mut self,
        table: &str,
        qualified: bool,
        positions: impl IntoIterator<Item = usize>,
        own: u64,
    ) -> Result<(), EngineError> {
        let answer = self.stamped_answer();
        let in_tx = self
            .current_tx
            .is_some_and(|tx| self.tx_catalogs.contains_key(&tx));
        let t = self
            .active_catalog()
            .get_written(table, qualified)
            .ok_or_else(|| {
                EngineError::Storage(StorageError::TableNotFound { name: table.into() })
            })?;
        let r = targets_not_updated_concurrently(t, positions, own, answer);
        if r.is_err() && !in_tx {
            self.shared.locks.lock().release_all(own);
        }
        r
    }
}
