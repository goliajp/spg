//! A stored expression written back after its names were qualified.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, Literal};

/// A call argument as PostgreSQL prints it: a typed string literal is
/// `'x'::regclass`, where SPG's Display writes `('x')::regclass`.
fn render_call_argument(a: &Expr) -> String {
    match a {
        Expr::Cast { expr, target } => match expr.as_ref() {
            Expr::Literal(Literal::String(lit)) => {
                alloc::format!("'{}'::{target}", lit.replace('\'', "''"))
            }
            // a cast of a cast, the outer type by its deparse name (`integer`)
            Expr::Cast { .. } => alloc::format!(
                "({})::{}",
                render_call_argument(expr),
                crate::catalog_deparse::casts::canonical(target)
            ),
            _ => alloc::format!("{a}"),
        },
        Expr::Binary { lhs, op, rhs }
            if matches!(**lhs, Expr::Cast { .. }) || matches!(**rhs, Expr::Cast { .. }) =>
        {
            alloc::format!(
                "({} {op} {})",
                render_call_argument(lhs),
                render_call_argument(rhs)
            )
        }
        other => alloc::format!("{other}"),
    }
}

/// A stored expression re-rendered after qualification: a call's typed
/// literal arguments keep PostgreSQL's spelling (the form `pg_get_expr`
/// printed before qualifying), everything else is Display.
pub(crate) fn render_qualified_expr(e: &Expr) -> String {
    match e {
        Expr::FunctionCall { name, args, .. } => {
            let rendered: Vec<String> = args.iter().map(render_call_argument).collect();
            let name = spg_sql::keywords::quote_key(name);
            alloc::format!("{name}({})", rendered.join(", "))
        }
        other => render_call_argument(other),
    }
}
