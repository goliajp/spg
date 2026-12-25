//! The session a write path evaluates under, and the DEFAULTs it
//! computes rather than copies.

use alloc::string::String;

use spg_sql::ast::{SelectItem, Statement};
use spg_storage::{ColumnSchema, DataType, Value};

use super::RenderStyle;
use crate::{Engine, EngineError, coerce_value, eval};

/// Evaluate DEFAULT expression `rt` for one row. It is folded as a
/// statement is, so `now()`, `clock_timestamp()` and the rest of the
/// clock family answer this statement's readings; they are not functions
/// the evaluator knows, and a DEFAULT naming one failed every INSERT.
pub(crate) fn eval_default(
    rt: &str,
    ty: DataType,
    sess: Option<&eval::DmlSession>,
    // the engine a user function the DEFAULT calls runs on
    engine: Option<&Engine>,
) -> Result<Value<'static>, EngineError> {
    let unparsable = |e: &dyn core::fmt::Display| {
        EngineError::Unsupported(alloc::format!(
            "runtime DEFAULT expression {rt:?} does not parse: {e}"
        ))
    };
    let mut stmt = spg_sql::parser::parse_stored_statement(&alloc::format!("SELECT {rt}"))
        .map_err(|e| unparsable(&e))?;
    if let Some((at, mysql, tz_offset)) = sess.and_then(|s| s.clock) {
        crate::clock::rewrite_clock_calls_at(&mut stmt, at, mysql, tz_offset);
    }
    let Statement::Select(mut select) = stmt else {
        return Err(unparsable(&"not an expression"));
    };
    let Some(SelectItem::Expr { mut expr, .. }) = select.items.pop() else {
        return Err(unparsable(&"not an expression"));
    };
    crate::stmt_sequences::rewrite_to_draws(&mut expr);
    let no_cols: [ColumnSchema; 0] = [];
    let mut ctx = eval::EvalContext::new(&no_cols, None);
    if let Some(e) = engine {
        ctx = ctx.with_catalog(e.active_catalog()).with_engine_session(e);
    }
    if let Some(sv) = sess {
        ctx = ctx.with_session(sv);
    }
    let row = spg_storage::Row::new(alloc::vec::Vec::new());
    let v = eval::eval_expr(&expr, &row, &ctx).map_err(EngineError::Eval)?;
    // a row is fitted to the column's composite type by the caller, which
    // names its fields
    if ty == DataType::Jsonb && matches!(v, Value::Composite(_)) {
        return Ok(v.into_owned());
    }
    coerce_value(v, ty, "DEFAULT", 0)
}

/// v7.39 (round 524) — the session facts a DML evaluation context needs,
/// cloned so the row loop can still borrow the engine mutably.
///
/// Every write path built a BARE `EvalContext`, so an expression in an
/// UPDATE's SET or a DELETE's WHERE was evaluated by an engine that knew
/// nothing about the connection. One value, built once per statement,
/// and a grep for `dml_session` finds every path that has it.
pub(crate) struct DmlSession {
    pub gucs: alloc::collections::BTreeMap<String, String>,
    /// Which of the engine's own settings in `gucs` a statement may read.
    pub own_settings: crate::session::internal::OwnSettings,
    pub users: alloc::sync::Arc<crate::users::UserStore>,
    pub render_style: RenderStyle,
    pub tz_offset_fn: Option<crate::TzOffsetFn>,
    pub tz_localize_fn: Option<crate::TzLocalizeFn>,
    pub tz_abbrev_fn: Option<crate::TzAbbrevFn>,
    /// The statement's clocks, its dialect and the session zone's offset,
    /// for a DEFAULT that reads the clock.
    pub clock: Option<(crate::clock::ClockAt, bool, i64)>,
    /// The roles, for a statement that writes a `regrole` column.
    pub roles: Option<crate::role_directory::RoleDirectory>,
    /// Whether the session speaks MySQL, which decides how a write's
    /// expressions name columns and read operators.
    pub mysql: bool,
    /// See [`crate::eval::EvalContext::table_rewrite`].
    pub table_rewrite: Option<(i64, i32)>,
}

impl Engine {
    /// v7.39 (round 524) — the session, cloned for a write path's
    /// evaluation context. See [`crate::eval::DmlSession`].
    pub(crate) fn dml_session(&self) -> DmlSession {
        DmlSession {
            gucs: self.sess().session_params.clone(),
            own_settings: self.own_settings(),
            users: self.world.users.clone(),
            render_style: self.sess().render_style,
            tz_offset_fn: self.tz_offset_fn,
            tz_localize_fn: self.tz_localize_fn,
            tz_abbrev_fn: self.tz_abbrev_fn,
            clock: self.clock_at().map(|at| {
                let tz = self.session_tz_offset_at(at.xact);
                (at, self.sess().speaks_mysql, tz)
            }),
            roles: None,
            mysql: self.sess().speaks_mysql,
            table_rewrite: self.table_rewrite(),
        }
    }

    /// [`Self::dml_session`] for a statement writing this table: a
    /// `regrole` value it reads or writes names a role.
    pub(crate) fn dml_session_for(&self, table: &str, qualified: bool) -> DmlSession {
        let mut sess = self.dml_session();
        let role = spg_storage::DataType::Reg(spg_storage::RegKind::Role);
        let cat = self.active_catalog();
        if let Some(t) = cat.get_written(table, qualified)
            && t.schema().columns.iter().any(|c| c.ty == role)
        {
            sess.roles = Some(crate::role_directory::RoleDirectory::of(self));
        }
        sess
    }
}

/// Whether `e` reads a session parameter (`current_setting`), which an
/// evaluator without the session answers with the default.
pub(crate) fn reads_setting(e: &spg_sql::ast::Expr) -> bool {
    let mut found = false;
    crate::describe::walk_expr(e, &mut |n| {
        found |= matches!(n, spg_sql::ast::Expr::FunctionCall { name, .. }
            if spg_sql::namespace::bare_of(name).eq_ignore_ascii_case("current_setting"));
    });
    found
}
