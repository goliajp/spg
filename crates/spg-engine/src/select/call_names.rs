//! The functions an expression calls, for the check that each names one:
//! in the order written, then those inside the shapes that walk does not
//! enter.

use alloc::vec::Vec;

use spg_sql::ast::{CallSyntax, Expr};

use crate::catalog_named::called_name;

fn is_bound_row_call(name: &str, syntax: CallSyntax) -> bool {
    crate::eval::mysql_temporal_cmp::is_invalid_date_row_bind(name, syntax)
        || crate::eval::mysql_row_order::is_retyped_row_text(name, syntax)
}

pub(super) fn collect_function_calls(e: &Expr, out: &mut Vec<(alloc::string::String, Vec<Expr>)>) {
    collect_calls_in_order(e, out);
    // a release before 9.2.0 judged no call but those
    if crate::replay_mode::older_release() {
        return;
    }
    // then those inside the shapes the walk in order does not enter (IS NULL, CASE, an IN list);
    // `IN (VALUES …)` holds its rows as a `values` call
    let _ = e.for_each_node::<core::convert::Infallible>(
        &mut |n| {
            if let Expr::FunctionCall { name, args, syntax } = n
                && !name.eq_ignore_ascii_case("values")
                && !is_bound_row_call(name, *syntax)
            {
                let called = called_name(name, *syntax);
                if !out.iter().any(|(c, a)| *c == called && a == args) {
                    out.push((called, args.clone()));
                }
            }
            // a window's sum or avg is judged as the aggregate it is
            if let Expr::WindowFunction { name, args, .. } = n
                && matches!(name.to_ascii_lowercase().as_str(), "sum" | "avg")
            {
                out.push((name.to_ascii_lowercase(), args.clone()));
            }
            Ok(())
        },
        &mut |_| Ok(()),
    );
}

fn collect_calls_in_order(e: &Expr, out: &mut Vec<(alloc::string::String, Vec<Expr>)>) {
    let collect_function_calls = collect_calls_in_order;
    match e {
        Expr::FunctionCall { name, args, syntax } => {
            if !is_bound_row_call(name, *syntax) {
                out.push((called_name(name, *syntax), args.clone()));
            }
            for a in args {
                collect_function_calls(a, out);
            }
        }
        Expr::Binary { lhs, rhs, .. } => {
            collect_function_calls(lhs, out);
            collect_function_calls(rhs, out);
        }
        Expr::Unary { expr, .. } | Expr::Collate { expr, .. } | Expr::Cast { expr, .. } => {
            collect_function_calls(expr, out);
        }
        _ => {}
    }
}
