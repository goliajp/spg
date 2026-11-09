//! A subscript or a slice as PostgreSQL 18.6's deparse prints it: on a
//! column bare (`a[1]`, `a[1:2]`), on anything else with what it reads in
//! parentheses (`(ARRAY[1, 2])[1]`, `((a || b))[1]`).

use alloc::format;
use alloc::string::String;

use spg_sql::ast::Expr;

use super::Ctx;

pub(super) fn render(e: &Expr, cx: &Ctx<'_>) -> String {
    let bound = |b: Option<&Expr>| b.map(|e| render_at(e, cx)).unwrap_or_default();
    match e {
        Expr::ArraySubscript { target, index } => {
            format!("{}[{}]", target_text(target, cx), render_at(index, cx))
        }
        Expr::ArraySlice { target, lo, hi } => format!(
            "{}[{}:{}]",
            target_text(target, cx),
            bound(lo.as_deref()),
            bound(hi.as_deref())
        ),
        _ => render_at(e, cx),
    }
}

fn render_at(e: &Expr, cx: &Ctx<'_>) -> String {
    super::render(e, cx)
}

fn target_text(e: &Expr, cx: &Ctx<'_>) -> String {
    match e {
        Expr::Column(_) | Expr::ArraySubscript { .. } => render_at(e, cx),
        _ => format!("({})", render_at(e, cx)),
    }
}
