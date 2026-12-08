//! The statements that write columns, made to fit them before they run;
//! see the parent module for the rule.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    CastTarget, Expr, InsertStatement, Literal, MergeAction, MergeStatement, OnConflictAction,
    SelectItem, SelectStatement, UpdateStatement,
};
use spg_storage::{Catalog, ColumnSchema};

use super::{
    Scope, Src, assign, assign_all, located, refusal, resolved, select_scope, settled, targets,
    untyped,
};
use crate::{Engine, EngineError};
use spg_sql::element_position::Element;

impl Engine {
    /// An INSERT's values, its SELECT's output and its ON CONFLICT
    /// assignments, made to fit the columns they go into.
    pub(crate) fn assign_insert(&self, ins: &mut InsertStatement) -> Result<(), EngineError> {
        self.fit_insert(ins)?;
        self.cast_values_to_reg_columns(ins);
        Ok(())
    }

    fn fit_insert(&self, ins: &mut InsertStatement) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        if self.sess().speaks_mysql {
            if let Some(t) = cat.get_written(&ins.table, ins.table_qualified) {
                let cols = &t.schema().columns;
                if let Some(names) = ins.columns.as_mut() {
                    super::mysql_targets::respell_names(names, cols);
                }
                if let Some(oc) = ins.on_conflict.as_mut()
                    && let OnConflictAction::Update { assignments, .. } = &mut oc.action
                {
                    super::mysql_targets::respell(assignments, cols);
                }
            }
            return Ok(());
        }
        let table = cat.get_written(&ins.table, ins.table_qualified);
        let view_cols;
        let cols = match table {
            Some(t) => &t.schema().columns,
            // a view's values fit its columns before the write is redirected
            None if cat.view(&ins.table).is_some() => {
                view_cols = crate::describe::describe_view_columns(cat, &ins.table);
                &view_cols
            }
            None => return Ok(()),
        };
        let into = targets(cols, ins.columns.as_deref());
        // every value is analysed before any is fitted to its column
        for cell in ins.rows.iter().flatten() {
            crate::operand_types::check_stored(cell, &[], cat, false)?;
        }
        let none = Scope { tables: Vec::new() };
        for (row, cells) in ins.rows.iter_mut().enumerate() {
            for (c, (e, col)) in cells.iter_mut().zip(&into).enumerate() {
                if let Some(col) = col {
                    let r = assign(e, col, &none, cat, "expression");
                    located(r, Element::Value { row, col: c })?;
                }
            }
        }
        if let Some(sel) = ins.select_source.as_deref()
            && !sel.unions.is_empty()
            && ins.ctes.is_empty()
        {
            refuse_set_operation(sel, &into, cat)?;
        }
        if let Some(sel) = ins.select_source.as_deref_mut()
            && sel.unions.is_empty()
            && ins.ctes.is_empty()
        {
            let scope = select_scope(cat, sel).unwrap_or(Scope { tables: Vec::new() });
            for (k, (item, col)) in sel.items.iter_mut().zip(&into).enumerate() {
                if let (SelectItem::Expr { expr, .. }, Some(col)) = (item, col) {
                    located(
                        assign(expr, col, &scope, cat, "expression"),
                        Element::Item(k),
                    )?;
                }
            }
        }
        if let Some(t) = table
            && let Some(oc) = ins.on_conflict.as_mut()
            && let OnConflictAction::Update { assignments, .. } = &mut oc.action
            && let Some(scope) =
                Scope::of(cat, &t.schema().name, ins.alias.as_deref(), &["excluded"])
        {
            assign_all(assignments, cols, &scope, cat)?;
        }
        Ok(())
    }

    /// An UPDATE's `SET`, made to fit: a copy when anything changed.
    pub(crate) fn assign_update(
        &self,
        upd: &UpdateStatement,
    ) -> Result<Option<UpdateStatement>, EngineError> {
        let mut out = upd.clone();
        let cat = self.active_catalog();
        if self.sess().speaks_mysql
            && let Some(table) = cat.get_written(&upd.table, upd.table_qualified)
        {
            super::mysql_targets::respell(&mut out.assignments, &table.schema().columns);
        }
        if !self.sess().speaks_mysql
            && let Some(table) = cat.get_written(&upd.table, upd.table_qualified)
            && let Some(scope) = Scope::of(cat, &table.schema().name, upd.alias.as_deref(), &[])
        {
            assign_all(&mut out.assignments, &table.schema().columns, &scope, cat)?;
        } else if !self.sess().speaks_mysql && cat.view(&upd.table).is_some() {
            let cols = crate::describe::describe_view_columns(cat, &upd.table);
            let mut names = alloc::vec![String::from(spg_sql::namespace::bare_of(&upd.table))];
            names.extend(upd.alias.clone());
            let scope = Scope {
                tables: alloc::vec![(names, cols.as_slice())],
            };
            assign_all(&mut out.assignments, &cols, &scope, cat)?;
        }
        let out = self.cast_assignments_to_reg_columns(&out).unwrap_or(out);
        Ok((out != *upd).then_some(out))
    }

    /// A MERGE's UPDATE and INSERT actions, made to fit: a copy when
    /// anything changed. Only casts and constants are judged, since an
    /// unqualified name may be the source's.
    pub(crate) fn assign_merge(
        &self,
        m: &MergeStatement,
    ) -> Result<Option<MergeStatement>, EngineError> {
        if self.sess().speaks_mysql {
            return Ok(None);
        }
        let cat = self.active_catalog();
        let Some(table) = cat.get(&m.target) else {
            return Ok(None);
        };
        let cols = &table.schema().columns;
        let none = Scope { tables: Vec::new() };
        let mut out = m.clone();
        for c in &mut out.clauses {
            match &mut c.action {
                MergeAction::Update { assignments } => assign_all(assignments, cols, &none, cat)?,
                MergeAction::Insert {
                    columns, values, ..
                } => {
                    let named = (!columns.is_empty()).then_some(columns.as_slice());
                    for (c, (e, col)) in values.iter_mut().zip(targets(cols, named)).enumerate() {
                        if let Some(col) = col {
                            let r = assign(e, col, &none, cat, "expression");
                            located(r, Element::Value { row: 0, col: c })?;
                        }
                    }
                }
                _ => {}
            }
        }
        Ok((out != *m).then_some(out))
    }
}

impl Engine {
    /// A column default whose type is settled must fit the column, which
    /// PostgreSQL checks when the default is given; one that fits is made
    /// to convert as the column's values do.
    pub(crate) fn fit_default(&self, col: &ColumnSchema, e: &mut Expr) -> Result<(), EngineError> {
        if self.sess().speaks_mysql {
            return Ok(());
        }
        if crate::subquery::expr_has_subquery(e) {
            return Err(EngineError::Unsupported(String::from(
                "cannot use subquery in DEFAULT expression",
            )));
        }
        // an untyped constant is read as the column's type now
        if let Expr::Literal(spg_sql::ast::Literal::String(s)) = &*e
            && col.user_enum_type.is_none()
        {
            let text = spg_storage::Value::text(s.clone());
            crate::coerce_value(text, col.ty, &col.name, 0)?;
        }
        let none = Scope { tables: Vec::new() };
        assign(e, col, &none, self.active_catalog(), "default expression")
    }
}

impl Engine {
    /// `PREPARE p (types) AS INSERT … / UPDATE …`: a parameter written
    /// straight into a column has its declared type, which PostgreSQL
    /// judges when the statement is prepared.
    /// The parameter types a Parse message declares, by oid (0 for none),
    /// checked against the columns their values go into.
    pub fn check_declared_params(
        &self,
        body: &spg_sql::ast::Statement,
        oids: &[u32],
    ) -> Result<(), EngineError> {
        let types: Vec<String> = oids
            .iter()
            .map(|&o| crate::system_catalog::builtin_type_name(i64::from(o)).unwrap_or_default())
            .collect();
        self.check_prepared(body, &types)
    }

    pub(crate) fn check_prepared(
        &self,
        body: &spg_sql::ast::Statement,
        types: &[String],
    ) -> Result<(), EngineError> {
        let typed = |e: &mut Expr| {
            if let Expr::Placeholder(n) = *e
                && let Some(t) = types.get(usize::from(n).wrapping_sub(1))
            {
                *e = Expr::Cast {
                    expr: Box::new(Expr::Literal(Literal::Null)),
                    target: CastTarget::Named(t.clone()),
                };
            }
        };
        match body {
            spg_sql::ast::Statement::Insert(ins) if !types.is_empty() => {
                let mut ins = ins.clone();
                ins.rows.iter_mut().flatten().for_each(typed);
                // and under a sign, whose operator the type chooses
                for cell in ins.rows.iter_mut().flatten() {
                    let signed = |n: &mut Expr| {
                        // an undeclared one stays unknown, which a sign refuses
                        if let Expr::Unary { expr, .. } = n
                            && let Expr::Placeholder(k) = **expr
                            && types
                                .get(usize::from(k).wrapping_sub(1))
                                .is_some_and(|t| !t.is_empty())
                        {
                            typed(expr);
                        }
                        Ok::<(), EngineError>(())
                    };
                    cell.for_each_node_mut(&mut { signed }, &mut |_| Ok(()))?;
                }
                if let Some(sel) = ins.select_source.as_deref_mut() {
                    for item in &mut sel.items {
                        if let SelectItem::Expr { expr, .. } = item {
                            typed(expr);
                        }
                    }
                }
                self.assign_insert(&mut ins)
            }
            spg_sql::ast::Statement::Update(upd) if !types.is_empty() => {
                let mut upd = upd.clone();
                upd.assignments.iter_mut().for_each(|(_, e)| typed(e));
                self.assign_update(&upd).map(drop)
            }
            _ => Ok(()),
        }
    }
}

/// A set operation's output column type, where it is settled: text when
/// every branch gives an untyped literal, as PostgreSQL resolves it.
/// Only refused, never converted, since converting each branch first
/// would change which rows the set operation keeps.
fn refuse_set_operation(
    sel: &SelectStatement,
    into: &[Option<&ColumnSchema>],
    cat: &Catalog,
) -> Result<(), EngineError> {
    let branches: Vec<&SelectStatement> = core::iter::once(sel)
        .chain(sel.unions.iter().map(|(_, b)| b))
        .collect();
    'column: for (k, col) in into.iter().enumerate() {
        let Some(col) = col else { continue };
        if crate::user_type_arrays::column_user_type(cat, col).is_some() {
            continue;
        }
        let mut types = Vec::new();
        for b in &branches {
            let Some(SelectItem::Expr { expr, .. }) = b.items.get(k) else {
                continue 'column;
            };
            if untyped(expr) {
                continue;
            }
            let scope = select_scope(cat, b).unwrap_or(Scope { tables: Vec::new() });
            let Some(Src::Builtin(ty)) = settled(expr, &scope, cat) else {
                continue 'column;
            };
            types.push(ty);
        }
        let Some(ty) = resolved(&types) else {
            continue;
        };
        if !crate::casts::assignable(ty, col.ty) {
            let shown = crate::conversions::pg_type_name_for_error(col.ty);
            let e = refusal(col, &shown, &Src::Builtin(ty), "expression");
            return located(Err(e), Element::Item(k));
        }
    }
    Ok(())
}
