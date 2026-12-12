//! A timestamptz or timetz constant in a stored definition (a default, a
//! CHECK, a view) is read once, in the session that writes it, as
//! PostgreSQL reads it: its text is replaced by one that names the same
//! instant or offset whatever session reads the definition later. A call
//! of a user function in a CHECK or a default is resolved then too.

use spg_sql::ast::{
    AlterTableStatement, AlterTableTarget, BinOp, CastTarget, CreateTableStatement, Expr, Literal,
    SelectStatement, TableConstraint,
};
use spg_storage::{ColumnSchema, DataType};

use crate::default_text::user_call_args::convert_expr as convert_user_calls;
use crate::{Engine, EngineError};

/// The zoned type a cast names, if it names one.
pub(crate) fn zoned_target(t: &CastTarget) -> Option<DataType> {
    let ty = match t {
        CastTarget::Timestamptz => DataType::Timestamptz,
        CastTarget::Named(n) => crate::conversions::type_name_to_data_type(n)?,
        _ => return None,
    };
    matches!(ty, DataType::Timestamptz | DataType::TimeTz).then_some(ty)
}

fn zoned_type(e: &Expr, cols: &[ColumnSchema]) -> Option<DataType> {
    if let Expr::Cast { target, .. } = e {
        return zoned_target(target);
    }
    let ty = crate::describe::describe_expr(e, cols)?.ty;
    matches!(ty, DataType::Timestamptz | DataType::TimeTz).then_some(ty)
}

impl Engine {
    /// `text` read as `ty` in this session, spelt so that any session
    /// reads the same instant (`+00`) or offset back.
    pub(crate) fn read_zoned(
        &self,
        text: &str,
        ty: DataType,
    ) -> Result<alloc::string::String, EngineError> {
        let target = match ty {
            DataType::Timestamptz => CastTarget::Timestamptz,
            _ => CastTarget::Named("time with time zone".into()),
        };
        let cast = Expr::Cast {
            expr: alloc::boxed::Box::new(Expr::Literal(Literal::String(text.into()))),
            target,
        };
        let ctx = self.ev_ctx(&[], None);
        let row = spg_storage::Row::new(alloc::vec::Vec::new());
        let v = crate::eval::eval_expr(&cast, &row, &ctx).map_err(EngineError::Eval)?;
        Ok(match v {
            spg_storage::Value::Timestamp(t) => crate::eval::format_timestamptz_at(t, 0),
            other => crate::eval::value_to_text_typed(&other, &ty),
        })
    }

    /// Every zoned constant under `e`, typed by a cast or by the column
    /// it is compared with.
    pub(crate) fn fold_zoned(
        &self,
        e: &mut Expr,
        cols: &[ColumnSchema],
    ) -> Result<(), EngineError> {
        let mut read = |x: &mut Expr, ty: DataType| -> Result<(), EngineError> {
            if let Expr::Literal(Literal::String(s)) = x {
                *s = self.read_zoned(s, ty)?;
            }
            Ok(())
        };
        match e {
            Expr::Cast { expr, target } => {
                if let Some(ty) = zoned_target(target) {
                    read(expr, ty)?;
                }
            }
            Expr::Binary {
                lhs,
                op: BinOp::Eq | BinOp::NotEq | BinOp::Lt | BinOp::LtEq | BinOp::Gt | BinOp::GtEq,
                rhs,
            } => {
                if let Some(ty) = zoned_type(lhs, cols) {
                    read(rhs, ty)?;
                }
                if let Some(ty) = zoned_type(rhs, cols) {
                    read(lhs, ty)?;
                }
            }
            Expr::InList { expr, list, .. } => {
                if let Some(ty) = zoned_type(expr, cols) {
                    for x in list.iter_mut() {
                        read(x, ty)?;
                    }
                }
            }
            _ => {}
        }
        for child in children_mut(e) {
            self.fold_zoned(child, cols)?;
        }
        Ok(())
    }

    /// [`Self::fold_zoned`] over a view's body, its relations' columns
    /// typing what the constants are compared with.
    pub(crate) fn fold_zoned_select(&self, s: &mut SelectStatement) -> Result<(), EngineError> {
        let mut cols = alloc::vec::Vec::new();
        if let Some(from) = &s.from {
            for r in core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table)) {
                use spg_sql::namespace::{bare_of, is_qualified, qualified_key, schema_of};
                let key = qualified_key(schema_of(&r.name), bare_of(&r.name));
                if let Some(t) = self
                    .active_catalog()
                    .get_written(&key, r.qualified || is_qualified(&r.name))
                {
                    cols.extend(t.schema().columns.iter().cloned());
                }
            }
        }
        crate::substitute::walk_select_exprs_mut(s, &mut |e| self.fold_zoned(e, &cols))
    }
}

impl Engine {
    /// The CHECKs a CREATE TABLE writes, typed by its own columns.
    pub(crate) fn fold_zoned_create(
        &self,
        s: &mut CreateTableStatement,
    ) -> Result<(), EngineError> {
        let cols: alloc::vec::Vec<ColumnSchema> = s
            .columns
            .iter()
            .map(|c| {
                let ty = crate::conversions::column_type_to_data_type(c.ty);
                ColumnSchema::new(c.name.clone(), ty, true)
            })
            .collect();
        for tc in &mut s.table_constraints {
            if let TableConstraint::Check { expr, .. } = tc {
                self.fold_zoned(expr, &cols)?;
                convert_user_calls(expr, &cols, self.active_catalog());
            }
        }
        // each column's CHECKs, generation and default call user functions
        // as resolved now
        for c in &mut s.columns {
            let named = c.constraint_names.checks.iter_mut().map(|(_, e)| e);
            let generated = c.generated_stored_expr.as_deref_mut();
            for e in c.check.iter_mut().chain(named).chain(generated) {
                convert_user_calls(e, &cols, self.active_catalog());
            }
            if let Some(d) = &mut c.default {
                convert_user_calls(d, &[], self.active_catalog());
            }
        }
        Ok(())
    }

    /// The CHECKs an ALTER TABLE adds, typed by the table's columns, and
    /// the defaults it sets.
    pub(crate) fn fold_zoned_alter(&self, s: &mut AlterTableStatement) -> Result<(), EngineError> {
        let key = self.target_key(&s.name, true);
        let Some(t) = self.active_catalog().get(&key) else {
            return Ok(());
        };
        let cols = t.schema().columns.clone();
        for target in &mut s.targets {
            if let AlterTableTarget::AddTableConstraint {
                constraint: TableConstraint::Check { expr, .. },
                ..
            } = target
            {
                self.fold_zoned(expr, &cols)?;
                convert_user_calls(expr, &cols, self.active_catalog());
            }
            // a column added with a CHECK or a generation, as CREATE TABLE's
            if let AlterTableTarget::AddColumn { column, .. } = target {
                let generated = column.generated_stored_expr.as_deref_mut();
                for e in column.check.iter_mut().chain(generated) {
                    convert_user_calls(e, &cols, self.active_catalog());
                }
            }
            // a default a column is added with or given, as CREATE TABLE's
            let default = match target {
                AlterTableTarget::AddColumn { column, .. } => column.default.as_mut(),
                AlterTableTarget::AlterColumnSetDefault { default_expr, .. } => Some(default_expr),
                _ => None,
            };
            if let Some(d) = default {
                convert_user_calls(d, &[], self.active_catalog());
            }
        }
        Ok(())
    }
}

/// The sub-expressions a constant can sit under; a node not listed keeps
/// its constants as written.
fn children_mut(e: &mut Expr) -> alloc::vec::Vec<&mut Expr> {
    match e {
        Expr::Binary { lhs, rhs, .. } => alloc::vec![&mut **lhs, &mut **rhs],
        Expr::Unary { expr, .. }
        | Expr::Cast { expr, .. }
        | Expr::IsNull { expr, .. }
        | Expr::BoolTest { expr, .. }
        | Expr::Collate { expr, .. } => alloc::vec![&mut **expr],
        Expr::InList { expr, list, .. } => {
            let mut out = alloc::vec![&mut **expr];
            out.extend(list.iter_mut());
            out
        }
        Expr::FunctionCall { args, .. } => args.iter_mut().collect(),
        Expr::Case {
            operand,
            branches,
            else_branch,
        } => {
            let mut out: alloc::vec::Vec<&mut Expr> =
                operand.iter_mut().map(|b| &mut **b).collect();
            for (w, t) in branches.iter_mut() {
                out.push(w);
                out.push(t);
            }
            out.extend(else_branch.iter_mut().map(|b| &mut **b));
            out
        }
        _ => alloc::vec::Vec::new(),
    }
}
