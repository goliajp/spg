//! 9.2.0 — object-identifier alias columns (`regclass`, `regrole`, …).
//!
//! Such a column stores the oid, and the name the value read as when it
//! was written. A value written as a name is resolved as it is written,
//! against the catalog and the roles.

use alloc::boxed::Box;
use alloc::string::String;

use spg_sql::ast::{CastTarget, Expr, InsertStatement, Literal};
use spg_storage::{DataType, Row, Value};

/// The cast to a column's object-identifier alias type, if it has one.
pub(crate) fn reg_cast_target(ty: &DataType) -> Option<CastTarget> {
    match ty {
        DataType::RegClass => Some(CastTarget::RegClass),
        DataType::RegType => Some(CastTarget::RegType),
        DataType::RegProc => Some(CastTarget::Named(String::from("regproc"))),
        DataType::Reg(kind) => Some(CastTarget::Named(String::from(kind.type_name()))),
        DataType::RegArray(elem) => {
            Some(CastTarget::Named(alloc::format!("{}[]", elem.type_name())))
        }
        _ => None,
    }
}

/// The name of the object-identifier alias type with this oid, beyond
/// regclass / regtype / regproc.
pub(crate) fn reg_type_name_for_oid(oid: i64) -> Option<&'static str> {
    spg_storage::RegKind::ALL
        .into_iter()
        .find(|k| i64::from(k.type_oid()) == oid)
        .map(spg_storage::RegKind::type_name)
}

/// Is this a cast to an object-identifier alias type, which may need the
/// engine (a role's name) to resolve?
pub(crate) fn is_reg_cast(target: &CastTarget) -> bool {
    match target {
        CastTarget::RegClass | CastTarget::RegType => true,
        CastTarget::Named(n) => {
            let n = n.trim_matches('"');
            n.eq_ignore_ascii_case("regproc")
                || spg_storage::RegKind::from_type_name(n).is_some()
                || crate::eval::reg_arrays::cast_target(target).is_some()
        }
        _ => false,
    }
}

/// A VALUES cell cast to such a type, evaluated against the catalog and the
/// roles (the context-free literal walker has neither); `None` for any
/// other cell.
pub(crate) fn eval_reg_cell(
    e: &Expr,
    catalog: Option<&spg_storage::Catalog>,
    sess: Option<&crate::eval::DmlSession>,
    engine: Option<&crate::Engine>,
) -> Option<Result<Value<'static>, crate::EngineError>> {
    let Expr::Cast { target, .. } = e else {
        return None;
    };
    if !is_reg_cast(target) {
        return None;
    }
    let mut ctx = crate::eval::EvalContext::new(&[], None);
    if let Some(sess) = sess {
        ctx = ctx.with_session(sess);
    }
    if let Some(cat) = catalog {
        ctx = ctx.with_catalog(cat);
    }
    ctx.engine = engine;
    let empty = Row::new(alloc::vec::Vec::new());
    Some(crate::eval::eval_expr(e, &empty, &ctx).map_err(crate::EngineError::Eval))
}

impl crate::Engine {
    /// Each value an INSERT writes into such a column goes through that
    /// type's input, as `'pg_class'::regclass` does; `DEFAULT` is left
    /// to the column.
    pub(crate) fn cast_values_to_reg_columns(&self, ins: &mut InsertStatement) {
        let Some(table) = self
            .active_catalog()
            .get_written(&ins.table, ins.table_qualified)
        else {
            return;
        };
        let cols = &table.schema().columns;
        let targets: alloc::vec::Vec<Option<CastTarget>> = match &ins.columns {
            Some(named) => named
                .iter()
                .map(|n| {
                    let col = cols.iter().find(|c| c.name == *n)?;
                    reg_cast_target(&col.ty)
                })
                .collect(),
            None => cols.iter().map(|c| reg_cast_target(&c.ty)).collect(),
        };
        if targets.iter().all(Option::is_none) {
            return;
        }
        for row in &mut ins.rows {
            for (e, target) in row.iter_mut().zip(&targets) {
                let default = matches!(e, Expr::FunctionCall { name, args, .. }
                    if name == "__column_default" && args.is_empty());
                if let Some(target) = target
                    && !default
                {
                    let written = core::mem::replace(e, Expr::Literal(Literal::Null));
                    *e = Expr::Cast {
                        expr: Box::new(written),
                        target: target.clone(),
                    };
                }
            }
        }
    }

    /// [`Self::cast_values_to_reg_columns`] for an UPDATE's `SET`: a copy
    /// with each value assigned to such a column cast to its type, or
    /// `None` when it assigns to none.
    pub(crate) fn cast_assignments_to_reg_columns(
        &self,
        upd: &spg_sql::ast::UpdateStatement,
    ) -> Option<spg_sql::ast::UpdateStatement> {
        let table = self
            .active_catalog()
            .get_written(&upd.table, upd.table_qualified)?;
        let cols = &table.schema().columns;
        let target_of = |name: &str| {
            let col = cols.iter().find(|c| c.name == name)?;
            reg_cast_target(&col.ty)
        };
        if upd.assignments.iter().all(|(c, _)| target_of(c).is_none()) {
            return None;
        }
        let mut out = upd.clone();
        for (col, e) in &mut out.assignments {
            let default = matches!(e, Expr::FunctionCall { name, args, .. }
                if name == "__column_default" && args.is_empty());
            if let Some(target) = target_of(col)
                && !default
            {
                let written = core::mem::replace(e, Expr::Literal(Literal::Null));
                *e = Expr::Cast {
                    expr: Box::new(written),
                    target,
                };
            }
        }
        Some(out)
    }

    /// [`crate::ddl::column_def_to_schema`], with an object-identifier
    /// column's default read by [`Self::take_reg_default`].
    pub(crate) fn column_schema_of(
        &self,
        mut c: spg_sql::ast::ColumnDef,
        mysql: bool,
    ) -> Result<spg_storage::ColumnSchema, crate::EngineError> {
        if let Some(e) = c.default.as_mut() {
            self.fold_relative_default(e, crate::conversions::column_type_to_data_type(c.ty))?;
        }
        let reg_default = self.take_reg_default(&mut c)?;
        let written = c.default.take();
        let mut fitted = written.clone();
        if let Some(e) = fitted.as_mut() {
            self.fit_default(&crate::ddl::column_def_to_schema(c.clone(), mysql)?, e)?;
        }
        c.default = fitted;
        let mut col = crate::ddl::column_def_to_schema_in(c, mysql, Some(self.active_catalog()))?;
        // the catalog shows the default as written, MySQL's as it is stored
        let shown = |_: &spg_sql::ast::Expr| {
            col.default_text.is_some() && !(mysql && col.default.is_some())
        };
        if let Some(e) = written.filter(shown) {
            col.default_text = crate::default_text::deparse_default(&e, col.ty);
            crate::default_text::domain_casts::retype(&mut col, self.active_catalog());
        }
        if let Some((v, text)) = reg_default {
            col.default_text = Some(text);
            col = col.with_default(v);
        }
        spg_storage::note_reg_type(col.ty);
        Ok(col)
    }

    /// A column's default for one row, a row fitted to the column's
    /// composite type.
    pub(crate) fn column_default_value(
        &self,
        col: &spg_storage::ColumnSchema,
        clock: Option<i64>,
        sess: Option<&crate::eval::DmlSession>,
    ) -> Result<spg_storage::Value<'static>, crate::EngineError> {
        let v = crate::ddl::resolve_column_default_free(col, clock, sess, Some(self))?;
        let cat = Some(self.active_catalog());
        let v =
            crate::conversions::normalize_composite_for_column(v, col, cat, &Default::default())?;
        crate::coerce_value(v, col.ty, &col.name, 0)
    }

    /// The default of such a column, read now by its type's input: on
    /// PostgreSQL `DEFAULT 't2'` stores the oid `'t2'::regclass` names, so
    /// the default still holds once `t2` is renamed. Taken out of `c`.
    pub(crate) fn take_reg_default(
        &self,
        c: &mut spg_sql::ast::ColumnDef,
    ) -> Result<Option<(Value<'static>, String)>, crate::EngineError> {
        let ty = crate::conversions::column_type_to_data_type(c.ty);
        let Some(target) = reg_cast_target(&ty) else {
            return Ok(None);
        };
        let Some(written) = c.default.take() else {
            return Ok(None);
        };
        let cast = Expr::Cast {
            expr: Box::new(written),
            target,
        };
        let mut ctx = crate::eval::EvalContext::new(&[], None).with_catalog(self.active_catalog());
        ctx.engine = Some(self);
        let v = crate::eval::eval_expr(&cast, &Row::new(alloc::vec::Vec::new()), &ctx)
            .map_err(crate::EngineError::Eval)?;
        let shown = match &v {
            Value::RegClass(_, n) | Value::RegType(_, n) | Value::RegProc(_, n) => n.as_ref(),
            Value::Reg(_, _, n) => n.as_ref(),
            _ => return Ok(None),
        };
        let text = alloc::format!("'{}'::{ty}", shown.replace('\'', "''"));
        Ok(Some((v, text)))
    }

    /// A default written as `'now'`, `'today'` and the like is read once,
    /// now, in the session's zone, as PostgreSQL stores it: the column
    /// defaults to that fixed value.
    pub(crate) fn fold_relative_default(
        &self,
        e: &mut Expr,
        ty: DataType,
    ) -> Result<(), crate::EngineError> {
        let text = match &*e {
            Expr::Literal(Literal::String(s)) => s,
            Expr::Cast { expr, .. } => match expr.as_ref() {
                Expr::Literal(Literal::String(s)) => s,
                _ => return Ok(()),
            },
            _ => return Ok(()),
        };
        let Some(target) = crate::eval::relative_dates::relative_word_target(text, ty) else {
            return self.fold_zoned_default(e, ty);
        };
        let cast = Expr::Cast {
            expr: Box::new(Expr::Literal(Literal::String(text.clone()))),
            target,
        };
        let ctx = self.ev_ctx(&[], None);
        let v = crate::eval::eval_expr(&cast, &Row::new(alloc::vec::Vec::new()), &ctx)
            .map_err(crate::EngineError::Eval)?;
        *e = Expr::Literal(Literal::String(crate::eval::value_to_text_typed(&v, &ty)));
        Ok(())
    }

    /// A zoned constant in a default is read once, in the session that
    /// sets it (see [`crate::zoned_literals`]).
    fn fold_zoned_default(&self, e: &mut Expr, ty: DataType) -> Result<(), crate::EngineError> {
        let (lit, ty) = match e {
            Expr::Cast { expr, target } => {
                (&mut **expr, crate::zoned_literals::zoned_target(target))
            }
            other => (other, Some(ty)),
        };
        if let (
            Expr::Literal(Literal::String(text)),
            Some(ty @ (DataType::Timestamptz | DataType::TimeTz)),
        ) = (lit, ty)
        {
            *text = self.read_zoned(text, ty)?;
        }
        Ok(())
    }
}
