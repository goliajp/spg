use spg_sql::ast::Expr;

/// Whether the compiler may evaluate an expression once without a row or session.
pub(crate) fn constant_expr(expr: &Expr) -> bool {
    constant_expr_with(expr, crate::immutable_fn::is_immutable_builtin)
}

/// Whether an expression is constant given the caller's rules for function calls.
pub(crate) fn constant_expr_with(expr: &Expr, function: impl Fn(&str) -> bool + Copy) -> bool {
    let constant = |expr| constant_expr_with(expr, function);
    match expr {
        Expr::Literal(_) => true,
        // a hexadecimal literal MySQL reads as a truth value warns when read
        Expr::Cast {
            target: spg_sql::ast::CastTarget::Named(n),
            ..
        } if crate::mysql_number_reads::hex_truths::is_mark(n) => false,
        Expr::Array(items) => items.iter().all(constant),
        Expr::Unary { expr, .. } | Expr::Cast { expr, .. } => constant(expr),
        Expr::Binary { lhs, rhs, .. } => constant(lhs) && constant(rhs),
        Expr::FunctionCall { name, args, .. } => args.iter().all(constant) && function(name),
        _ => false,
    }
}
