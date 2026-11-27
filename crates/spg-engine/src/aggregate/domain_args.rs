//! The arguments PostgreSQL 18.6's `min` and `max` do not take, refused
//! when the statement is analysed, before any row: a type they have no
//! overload for (`function max(bit) does not exist`), and a domain over an
//! enum, which their `anyenum` does not match.

use spg_storage::{Catalog, ColumnSchema, DataType};

use crate::eval::{EvalError, NO_FUNCTION_HINT};

/// Refuse `name(arg)` when `name` is min or max and `arg`, `col` when a
/// column, is a domain's over an enum or plainly of a type in
/// [`min_max_refuses`]; MySQL's take them all.
pub(crate) fn refuse_arg(
    name: &str,
    arg: Option<&spg_sql::ast::Expr>,
    col: Option<&ColumnSchema>,
    cols: &[ColumnSchema],
    cat: Option<&Catalog>,
    mysql: bool,
) -> Result<(), EvalError> {
    use spg_sql::ast::Expr;
    if !matches!(name, "min" | "max") {
        return Ok(());
    }
    let refused = |ty: &str| EvalError::TypeMismatch {
        detail: alloc::format!("function {name}({ty}) does not exist{NO_FUNCTION_HINT}"),
    };
    let domain = col.and_then(|c| c.user_domain_type.as_deref());
    if let Some(d) = domain.filter(|d| cat.and_then(|c| c.domain_enum_base(d)).is_some()) {
        return Err(refused(&spg_sql::namespace::display_key(d)));
    }
    // a type is read only off an expression that plainly has it; a user
    // type's column is stored as its base and refused as it is read
    let user = col.is_some_and(|c| {
        c.user_enum_type.is_some()
            || c.user_domain_type.is_some()
            || c.user_composite_type.is_some()
    });
    let plain = !user && !mysql && matches!(arg, Some(Expr::Column(_) | Expr::Cast { .. }));
    let ty = arg
        .filter(|_| plain)
        .and_then(|a| crate::describe::describe_expr_type(a, cols));
    match ty.filter(|t| min_max_refuses(*t)) {
        Some(ty) => Err(refused(&crate::conversions::pg_type_name_for_error(ty))),
        None => Ok(()),
    }
}

/// [`refuse_arg`] for each built-in min and max of a statement.
pub(super) fn refuse_specs(
    specs: &[super::AggSpec],
    cols: &[ColumnSchema],
    cat: Option<&Catalog>,
    mysql: bool,
) -> Result<(), EvalError> {
    let builtin = |s: &&super::AggSpec| matches!(s.kind, super::AggKind::Min | super::AggKind::Max);
    for spec in specs.iter().filter(builtin) {
        let col = match &spec.arg {
            Some(spg_sql::ast::Expr::Column(c)) => super::schema_col(cols, c),
            _ => None,
        };
        refuse_arg(&spec.name, spec.arg.as_ref(), col, cols, cat, mysql)?;
    }
    Ok(())
}

/// The types PostgreSQL has no `min` / `max` for, each measured: it takes
/// the integers, numeric, the floats, money, the strings, the times,
/// interval, bytea, inet, cidr and the arrays, and refuses these.
pub(crate) fn min_max_refuses(ty: DataType) -> bool {
    matches!(
        ty,
        DataType::Bool
            | DataType::Uuid
            | DataType::Macaddr
            | DataType::Macaddr8
            | DataType::Json
            | DataType::Jsonb
            | DataType::Bit(_)
            | DataType::BitVarying(_)
            | DataType::Xml
            | DataType::TsVector
            | DataType::TsQuery
            // a transaction id has no ordering operator, though its u32 compares
            | DataType::Xid
            // pgvector orders its vectors but gives them no min or max
            | DataType::Vector { .. }
            // ranges order but have none either, nor have the geometric types
            | DataType::Range(_)
            | DataType::Multirange(_)
            | DataType::Point
            | DataType::Lseg
            | DataType::Path
            | DataType::PgBox
            | DataType::Polygon
            | DataType::Line
            | DataType::Circle
    )
}

/// The refusals of the calls PostgreSQL makes while it resolves them,
/// which come before its check of the grouping.
pub(super) fn refuse_before_grouping(
    stmt: &spg_sql::ast::SelectStatement,
    cols: &[ColumnSchema],
    cat: Option<&Catalog>,
    engine: Option<&crate::Engine>,
) -> Result<(), EvalError> {
    let mut specs = alloc::vec::Vec::new();
    for item in &stmt.items {
        if let spg_sql::ast::SelectItem::Expr { expr, .. } = item {
            super::collect_aggregates(expr, &mut specs);
        }
    }
    for e in stmt.order_by.iter().map(|o| &o.expr).chain(&stmt.having) {
        super::collect_aggregates(e, &mut specs);
    }
    let path = engine.and_then(|e| e.session_param("search_path"));
    super::user_first::claim(&mut specs, cols, cat, path)?;
    let mysql = engine.is_some_and(|e| e.sess().speaks_mysql);
    refuse_specs(&specs, cols, cat, mysql)
}
