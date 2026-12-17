//! Whether an assignment's source already names an instant, and the
//! zone shift a timestamp or timestamptz column applies when it does not.

use alloc::vec::Vec;

use spg_sql::ast::Expr;
use spg_storage::{ColumnSchema, DataType, Value};

use crate::eval::EvalContext;
use crate::{EngineError, literal_expr_to_value_in};

/// These targets fit a typed instant using the session's time zone.
pub(super) fn uses_source_zone(ty: DataType) -> bool {
    matches!(ty, DataType::Timestamp | DataType::Timestamptz)
        || ty == DataType::Date && !crate::replay_mode::older_release()
}

/// Is the source of an assignment already an instant, asked of its TYPE
/// rather than of its syntax? The syntax alone (an offset-bearing string,
/// a `::timestamptz` cast) missed every query source, so the session
/// offset was subtracted from values that were already instants: under
/// `TimeZone='Asia/Tokyo'` an `INSERT … SELECT ts`, `UPDATE … SET v =
/// (SELECT ts …)` or `UPDATE … FROM` wrote nine hours off PostgreSQL
/// 18.6. A column resolves against the schema being evaluated, and a
/// scalar subquery is described as `pg_typeof` describes it.
pub(super) fn source_names_an_instant(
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

/// Replay older VALUES using the same expression rules that wrote the log.
pub(super) fn values_source_names_an_instant(
    e: &Expr,
    catalog: Option<&spg_storage::Catalog>,
    order: crate::eval::DateOrder,
) -> bool {
    let e = crate::mysql_store::written_cell(e);
    if crate::replay_mode::older_release() {
        expr_names_an_instant(e, order)
    } else {
        source_names_an_instant(e, &[], catalog, order)
    }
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

/// One VALUES cell. The literal walker reads as though the session were
/// on UTC, so a cell that turns an instant into a local reading, or names
/// a relative date, goes to the session's evaluator instead.
pub(super) fn values_cell_to_value(
    (e, target_ty): (Expr, Option<DataType>),
    catalog: Option<&spg_storage::Catalog>,
    sess: Option<&crate::eval::DmlSession>,
    order: crate::eval::DateOrder,
    engine: Option<&crate::Engine>,
) -> Result<Value<'static>, EngineError> {
    if let Some(v) = crate::reg_columns::eval_reg_cell(&e, catalog, sess, engine) {
        return v;
    }
    let written = crate::mysql_store::written_cell(&e);
    // a MySQL expression reads its operands by MySQL's rules (`'5y' + 1`, `abs('2x')`)
    if let Some(sess) = sess
        && (crate::eval::dml_session::reads_setting(written)
            || crate::event_triggers::asked_in(written)
            || !crate::replay_mode::older_release()
                && matches!(written, Expr::Array(items) if crate::array_stack::has_array_operand(items))
            || !matches!(written, Expr::Literal(_))
                && (sess.mysql
                    || target_ty.is_some_and(uses_source_zone)
                        && !crate::replay_mode::older_release()
                        && matches!(
                            source_temporal_type(written, &[], catalog),
                            Some(DataType::Timestamp | DataType::Timestamptz)
                        )))
    {
        return in_session(&e, catalog, sess);
    }
    // a release before 9.2.0 read an instant's cast in VALUES on UTC
    if let Some(sess) = sess
        && let Expr::Cast { expr, target } = written
        && ((matches!(
            target,
            spg_sql::ast::CastTarget::Timestamp
                | spg_sql::ast::CastTarget::Date
                | spg_sql::ast::CastTarget::Text
        ) && !crate::replay_mode::older_release()
            && values_source_names_an_instant(expr, catalog, order))
            // `today` and its kin read the session's calendar
            || matches!(expr.as_ref(), Expr::Literal(spg_sql::ast::Literal::String(w))
                if crate::eval::relative_dates::relative_word_target(w, spg_storage::DataType::Date).is_some()))
    {
        return in_session(&e, catalog, sess);
    }
    literal_expr_to_value_in(e, catalog)
}

/// `e` evaluated with the session's settings and the catalog.
fn in_session(
    e: &Expr,
    catalog: Option<&spg_storage::Catalog>,
    sess: &crate::eval::DmlSession,
) -> Result<Value<'static>, EngineError> {
    let no_columns: Vec<ColumnSchema> = Vec::new();
    let mut ctx = EvalContext::new(&no_columns, None).with_session(sess);
    if let Some(cat) = catalog {
        ctx = ctx.with_catalog(cat);
    }
    let no_row = spg_storage::Row::new(Vec::new());
    crate::eval::eval_expr(e, &no_row, &ctx).map_err(EngineError::Eval)
}

pub(super) fn expr_names_an_instant(e: &Expr, order: crate::eval::DateOrder) -> bool {
    crate::bump_counter!(crate::cost_counters::INSTANT_SOURCE_PARSES);
    let text_carries_offset = |s: &str| {
        crate::eval::parse_timestamp_literal_tz_ordered_pub(s, order)
            .is_some_and(|(_, had_tz)| had_tz)
            || crate::eval::split_trailing_zone_name(s, order).is_some()
    };
    // `today` and its kin read as a timestamptz are an instant already
    let instant_text = |s: &str| {
        text_carries_offset(s)
            || crate::eval::relative_dates::relative_word_target(s, DataType::Date).is_some()
    };
    match e {
        Expr::Literal(spg_sql::ast::Literal::String(s)) => text_carries_offset(s),
        Expr::Literal(spg_sql::ast::Literal::TimestampTz { .. }) => true,
        Expr::Cast { expr, target } => match target {
            // A naive type, whatever the literal says.
            spg_sql::ast::CastTarget::Timestamp | spg_sql::ast::CastTarget::Date => false,
            spg_sql::ast::CastTarget::Timestamptz => match &**expr {
                Expr::Literal(spg_sql::ast::Literal::String(s)) => instant_text(s),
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
                    Expr::Literal(spg_sql::ast::Literal::String(s)) => instant_text(s),
                    _ => true,
                }
            }
            _ => false,
        },
        _ => false,
    }
}

pub(super) fn naive_assignment_from_tstz(
    v: Value<'static>,
    col: &ColumnSchema,
    src_names_an_instant: bool,
    zone: Option<&crate::eval::SessionCoercion>,
) -> Result<Value<'static>, EngineError> {
    if !src_names_an_instant || col.ty != DataType::Timestamp {
        return Ok(v);
    }
    let (Some(z), Value::Timestamp(utc)) = (zone, &v) else {
        return Ok(v);
    };
    Ok(session_wall(z, *utc)?.map_or(v, Value::Timestamp))
}

/// The wall clock a finite instant shows in the session zone, `None` on UTC; an error when that
/// reading lies past the timestamp range. A statement a release before 9.2.0 logged replays as
/// it stored then: an infinity shifted too, and a reading past an i64 leaving the instant.
fn session_wall(z: &crate::eval::SessionCoercion, utc: i64) -> Result<Option<i64>, EngineError> {
    let Some(zone) = z.zone.as_deref() else {
        return Ok(None);
    };
    if crate::replay_mode::older_release() {
        return Ok(z
            .offset
            .and_then(|f| f(zone, utc))
            .and_then(|off| utc.checked_add(off)));
    }
    if utc == i64::MAX || utc == i64::MIN {
        return Ok(None);
    }
    let Some(off) = z.offset.and_then(|f| f(zone, utc)) else {
        return Ok(None);
    };
    crate::eval::zone_wall::finite_instant(i128::from(utc) + i128::from(off))
        .map(Some)
        .ok_or_else(out_of_range)
}

fn out_of_range() -> EngineError {
    EngineError::Eval(crate::eval::EvalError::TypeMismatch {
        detail: "timestamp out of range".into(),
    })
}

/// Read an instant as a wall clock before a date assignment extracts its day.
pub(super) fn date_assignment_from_tstz(
    v: Value<'static>,
    col: &ColumnSchema,
    src_names_an_instant: bool,
    zone: Option<&crate::eval::SessionCoercion>,
) -> Result<Value<'static>, EngineError> {
    if !src_names_an_instant || col.ty != DataType::Date {
        return Ok(v);
    }
    Ok(match v {
        Value::Timestamp(i64::MAX) => Value::Date(i32::MAX),
        Value::Timestamp(i64::MIN) => Value::Date(i32::MIN),
        Value::Timestamp(utc) => match zone {
            Some(z) => session_wall(z, utc)?.map_or(v, Value::Timestamp),
            None => v,
        },
        _ => v,
    })
}

pub(super) fn localize_assignment_to_tstz(
    v: Value<'static>,
    col: &ColumnSchema,
    src_names_an_instant: bool,
    zone: Option<&crate::eval::SessionCoercion>,
) -> Result<Value<'static>, EngineError> {
    if src_names_an_instant || col.ty != DataType::Timestamptz {
        return Ok(v);
    }
    let (Some(z), Value::Timestamp(wall)) = (zone, &v) else {
        return Ok(v);
    };
    if *wall == i64::MAX || *wall == i64::MIN {
        return Ok(v);
    }
    match z.wall_to_utc(*wall) {
        Some(crate::eval::zone_wall::ZoneInstant::At(t)) => Ok(Value::Timestamp(t)),
        Some(crate::eval::zone_wall::ZoneInstant::OutOfRange) => Err(out_of_range()),
        _ => Ok(v),
    }
}

/// A default frozen from a constant that carries its offset names its
/// instant already, so the session zone does not apply to it again.
pub(super) fn default_names_an_instant(col: &ColumnSchema, order: crate::eval::DateOrder) -> bool {
    uses_source_zone(col.ty)
        && col.runtime_default.is_none()
        && col.default.is_some()
        && col
            .default_text
            .as_deref()
            .and_then(|t| spg_sql::parser::parse_expression(t).ok())
            .is_some_and(|e| expr_names_an_instant(&e, order))
}
