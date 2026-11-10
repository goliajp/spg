//! Why a view is not automatically updatable, in PostgreSQL 18.6's words
//! and order of precedence.

use spg_sql::ast::{Expr, SelectItem};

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
pub(super) fn item_reason(
    cat: &spg_storage::Catalog,
    items: &[SelectItem],
) -> Option<ViewNotUpdatable> {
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

/// The view stored under `key`, a key as a statement names it, in the
/// session's database.
pub(super) fn keyed<'c>(
    cat: &'c spg_storage::Catalog,
    key: &str,
) -> Option<&'c spg_storage::ViewDef> {
    cat.views_all().get(cat.in_this_database(key).as_ref())
}
