//! A value an UPDATE assigns in a MySQL session, held to the rules an
//! INSERT is: strict MySQL refuses a value that does not fit in its own
//! words (`Data too long for column 's' at row 1`, 1264, 1366), a
//! non-strict session bends it to fit. UPDATE skipped both, so it answered
//! in PostgreSQL's words, or, for a BINARY / VARBINARY, stored a value
//! longer than the column.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, Expr, InsertStatement, Literal, Overriding, UpdateStatement};
use spg_storage::{ColumnSchema, DataType, Row, Value};

use crate::EngineError;
use crate::eval::SessionCoercion;
use crate::mysql_store::DateErrors;

use super::{FitMode, InsertScope, RowPlaces};

/// `v` for column `col` of the `row`-th row the UPDATE changes; what a
/// non-strict session bent goes to `warnings`.
pub(crate) fn assign(
    v: Value<'static>,
    col: &ColumnSchema,
    row: usize,
    non_strict: bool,
    zone: Option<&SessionCoercion>,
    warnings: &mut Vec<crate::MysqlWarning>,
) -> Result<Value<'static>, EngineError> {
    let mut write = crate::mysql_store::Write {
        row,
        bend: non_strict,
        zone,
        warnings,
        date_errors: DateErrors::Deferred,
    };
    let v = crate::mysql_store::for_column(v, col, true, &mut write)?;
    let mode = super::FitMode {
        mysql: true,
        non_strict,
        ignore: false,
    };
    super::mysql_strict_refuse(mode, &v, col, row, false)?;
    if !non_strict || v.is_null() {
        return Ok(v);
    }
    let bent = crate::conversions::mysql_ignore_fit(v.clone(), col);
    warnings.extend(crate::conversions::mysql_fit_warning(
        &v, &bent, col, row, false,
    ));
    Ok(bent)
}

pub(super) struct InsertDiagnostics<'a> {
    pub(super) warnings: &'a mut Vec<crate::MysqlWarning>,
    date_errors: DateErrors,
    /// the number each row is given
    pub(super) places: RowPlaces<'a>,
}

impl<'a> InsertDiagnostics<'a> {
    pub(super) fn new(
        stmt: &InsertStatement,
        columns: usize,
        (scope, places): (InsertScope, RowPlaces<'a>),
        fit: FitMode,
        warnings: &'a mut Vec<crate::MysqlWarning>,
    ) -> Self {
        let date_errors = if cfg!(feature = "std")
            && matches!(scope, InsertScope::Statement)
            && fit.mysql
            && !fit.ignore
            && !fit.non_strict
            && has_ordered_cast_values(stmt, columns)
        {
            DateErrors::Ordered
        } else {
            DateErrors::Deferred
        };
        Self {
            warnings,
            date_errors,
            places,
        }
    }

    pub(super) fn assign(
        &mut self,
        v: Value<'static>,
        col: &ColumnSchema,
        (row, fit): (usize, FitMode),
        zone: Option<&SessionCoercion>,
    ) -> Result<Value<'static>, EngineError> {
        let mut write = crate::mysql_store::Write {
            row,
            bend: fit.non_strict || fit.ignore,
            zone,
            warnings: self.warnings,
            date_errors: self.date_errors,
        };
        let result = crate::mysql_store::for_column(v, col, fit.mysql, &mut write);
        if matches!(self.date_errors, DateErrors::Ordered) {
            crate::mysql_truncation::append_assignment_conditions(self.warnings);
        }
        result
    }
}

fn has_ordered_cast_values(stmt: &InsertStatement, columns: usize) -> bool {
    // only the positional path evaluates and assigns each value before reading the next
    let [row] = stmt.rows.as_slice() else {
        return false;
    };
    stmt.columns.is_none()
        && stmt.ctes.is_empty()
        && stmt.select_source.is_none()
        && stmt.on_conflict.is_none()
        && stmt.returning.is_none()
        && stmt.overriding == Overriding::None
        && row.len() == columns
        && row.iter().any(is_unsigned_cast)
        && row
            .iter()
            .all(|value| matches!(value, Expr::Literal(_)) || is_unsigned_cast(value))
}

fn is_unsigned_cast(value: &Expr) -> bool {
    matches!(value, Expr::Cast { expr, target: CastTarget::Named(name) }
        if name == "unsigned" && matches!(expr.as_ref(), Expr::Literal(_)))
}

/// How many rows `UPDATE … LIMIT n` reads, when no ORDER BY picks them.
pub(super) fn rows_read(stmt: &UpdateStatement, mysql: bool) -> usize {
    let limit = (stmt.order_limit.as_deref()).filter(|l| mysql && l.order_by.is_empty());
    limit
        .and_then(|l| l.limit)
        .map_or(usize::MAX, |n| n as usize)
}

/// What a generated column's expression answers in the `row`-th row, as
/// `col` stores it.
pub(super) fn generated(
    v: Value<'static>,
    expr: &Expr,
    col: &ColumnSchema,
    row: usize,
    ctx: &crate::eval::EvalContext<'_>,
) -> Result<Value<'static>, EngineError> {
    let non_strict = ctx.engine.is_some_and(|e| !e.sess().mysql_strict);
    let zone = SessionCoercion::from_ctx(ctx);
    let mut bent = Vec::new();
    let v = crate::mysql_store::read(v, expr, ctx.columns, col);
    let v = assign(v, col, row, non_strict, zone.as_ref(), &mut bent)?;
    for w in bent {
        crate::mysql_truncation::note_warning(w.code, &w.message);
    }
    stored(v, col)
}

pub(crate) fn stored(v: Value<'static>, col: &ColumnSchema) -> Result<Value<'static>, EngineError> {
    let v = crate::eval::cast::interval::coerce_for_column(v, col, 0)?;
    let v = crate::conversions::round_to_column_fsp(v, col)?;
    Ok(crate::conversions::round_to_column_float_md(v, col)?)
}

/// The value of a constant DEFAULT; `1/3` is a decimal in MySQL.
pub(crate) fn constant(
    e: Expr,
    mysql: bool,
    catalog: Option<&spg_storage::Catalog>,
) -> Result<Value<'static>, EngineError> {
    if !mysql || !matches!(e, Expr::Binary { .. }) {
        return crate::conversions::literal_expr_to_value_in(e, catalog);
    }
    let mut ctx = crate::eval::EvalContext::new(&[], None);
    ctx.mysql_dialect = true;
    Ok(crate::eval::eval_expr(&e, &Row::new(Vec::new()), &ctx)?)
}

/// A column's constant DEFAULT, as the column stores it, and its text; what
/// does not fit is error 1067, in a non-strict session too.
pub(crate) fn default(
    v: Value<'static>,
    col: &ColumnSchema,
) -> Result<(Value<'static>, Option<String>), EngineError> {
    let invalid =
        || EngineError::Unsupported(alloc::format!("Invalid default value for '{}'", col.name));
    // a member is written by its name
    let named = col.inline_enum_variants.is_none() && col.inline_set_variants.is_none();
    if !v.is_null() && !named && !matches!(v, Value::Text(_)) {
        return Err(invalid());
    }
    let v = assign(v, col, 1, false, None, &mut Vec::new())
        .and_then(|v| stored(v, col))
        .map_err(|_| invalid())?;
    let text = text_of(&v, col.ty);
    Ok((v, text))
}

/// The text of the default `v`, as a column of type `ty` stores it.
fn text_of(v: &Value<'static>, ty: DataType) -> Option<String> {
    if let Value::SmallInt(n) = v {
        return Some(alloc::format!("{n}"));
    }
    let literal = match crate::substitute::value_to_literal_expr_permissive(v.clone()) {
        Ok(Expr::Literal(l)) => l,
        _ => Literal::String(crate::eval::value_to_text(v)),
    };
    crate::default_text::deparse_default(&Expr::Literal(literal), ty)
}
