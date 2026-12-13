//! MySQL's `MODIFY COLUMN c <definition>` and `CHANGE COLUMN old new
//! <definition>`: the definition replaces the column's whole, so what it
//! does not say again is gone. Changes that alter the stored representation
//! convert values as an INSERT would.

mod copy;
mod rewrite;
mod varchar;

use spg_sql::ast::Literal;

use super::*;
use crate::mysql_command_info::integer_alter_records;
use varchar::VarcharGrowth;

impl Engine {
    pub(super) fn alter_modify_column(
        &mut self,
        tbl: &str,
        change: spg_sql::ast::ModifyColumn,
    ) -> Result<(), EngineError> {
        let spg_sql::ast::ModifyColumn {
            column,
            rename_to,
            mut definition,
            position,
            copy,
        } = change;
        let mysql = self.sess().speaks_mysql;
        let table = self.active_catalog().get(tbl).ok_or_else(|| {
            EngineError::Storage(StorageError::TableNotFound { name: tbl.into() })
        })?;
        if copy {
            self.require_copy_table(table)?;
        }
        let mut cols = table.schema().columns.clone();
        let pos = (cols.iter())
            .position(|c| c.name.eq_ignore_ascii_case(&column))
            .ok_or_else(|| {
                EngineError::Storage(StorageError::ColumnNotFound {
                    column: column.clone(),
                })
            })?;
        let old = cols[pos].clone();
        let key = table.schema().name.clone();
        let ordinary = table.schema().partition_role.is_none();
        let primary = (table.schema().uniqueness_constraints.iter())
            .any(|uc| uc.is_primary_key && uc.columns.contains(&pos));
        let mut warns = alloc::vec::Vec::new();
        if mysql {
            let collation = crate::mysql_decl::table_collation(table);
            crate::mysql_decl::column(
                &mut definition,
                collation,
                &mut warns,
                !self.sess().mysql_binary_execute,
            )?;
        }
        self.sess_mut().mysql_stmt_warnings.append(&mut warns);
        if primary && definition.mysql.says_null {
            return Err(crate::mysql_table_rules::null_in_primary_key());
        }
        definition.name.clone_from(&old.name);
        definition.nullable &= !primary;
        let inline_key = super::add_column::inline_key_of(&definition);
        let inline_check = definition.check.clone();
        let literal_default = matches!(definition.default, Some(Expr::Literal(Literal::String(_))));
        let mut new = self.column_schema_of(definition, mysql)?;
        self.resolve_declared_type(&mut new)?;
        self.bind_column_collation(&mut new);
        cols[pos] = new.clone();
        self.refuse_stored_change(&old, &new, &cols)?;
        let plain_alter =
            mysql && inline_key.is_none() && inline_check.is_none() && position.is_none();
        let varchar_growth = if plain_alter
            && ordinary
            && rename_to.is_none()
            && !cols.iter().any(|c| c.generated_stored_expr.is_some())
        {
            VarcharGrowth::between(&old, &new, copy).filter(|growth| {
                literal_default || !matches!(growth, VarcharGrowth::SamePrefixWithChangedDefault)
            })
        } else {
            None
        };
        if copy {
            copy::require_copy_column(
                &old,
                &new,
                plain_alter && rename_to.is_none(),
                varchar_growth.is_some(),
            )?;
        } else if matches!(varchar_growth, Some(VarcharGrowth::SamePrefix)) {
            self.widen_varchar_metadata(&key, pos, new);
            return Ok(());
        }
        let generated = new.generated_stored_expr.is_some();
        let converted_rows = self.replace_column(&key, pos, &old, &new, !generated)?;
        let records = match (copy, varchar_growth) {
            (true, _) | (_, Some(VarcharGrowth::WiderPrefix)) => Some(converted_rows),
            (_, Some(VarcharGrowth::SamePrefixWithChangedDefault)) => Some(0),
            _ if plain_alter && !generated => integer_alter_records(&old, &new, converted_rows),
            _ => None,
        };
        self.install_rewritten_column(&key, &old, &new, &cols)?;
        self.install_modified_column_constraints(tbl, inline_key, inline_check)?;
        if let Some(p) = position {
            self.move_column(tbl, &old.name, &p)?;
        }
        if let Some(n) = rename_to.filter(|n| *n != old.name) {
            self.alter_rename_column(tbl, old.name, n)?;
        }
        if let Some(records) = records {
            self.mysql_note_alter_records(records);
        }
        Ok(())
    }

    fn install_modified_column_constraints(
        &mut self,
        tbl: &str,
        inline_key: Option<spg_sql::ast::TableConstraint>,
        inline_check: Option<spg_sql::ast::Expr>,
    ) -> Result<(), EngineError> {
        if let Some(k) = inline_key {
            self.alter_add_table_constraint(tbl, k, spg_sql::ast::SrcToken::NONE)?;
        }
        if let Some(expr) = inline_check {
            let check = spg_sql::ast::TableConstraint::Check {
                name: None,
                expr,
                not_valid: false,
                no_inherit: false,
            };
            self.alter_add_table_constraint(tbl, check, spg_sql::ast::SrcToken::NONE)?;
        }
        Ok(())
    }

    fn install_rewritten_column(
        &mut self,
        key: &str,
        old: &ColumnSchema,
        new: &ColumnSchema,
        columns: &[ColumnSchema],
    ) -> Result<(), EngineError> {
        match (old.auto_increment, new.auto_increment) {
            (false, true) => {
                self.serials_take_defaults(key, Some(&old.name));
                self.active_catalog_mut().register_serial(key, &old.name);
            }
            (true, false) => self.active_catalog_mut().forget_serial(key, &old.name),
            _ => {}
        }
        if columns.iter().any(|c| c.generated_stored_expr.is_some()) {
            self.regenerate_table(key)?;
        }
        self.refuse_shared_keys(key)?;
        self.note_fresh_table(key, false);
        self.measure_rebuilt(key, None, false);
        Ok(())
    }

    /// A column computed when read cannot become a stored one, nor the other
    /// way round, and a plain one becomes neither.
    fn refuse_stored_change(
        &self,
        old: &ColumnSchema,
        new: &ColumnSchema,
        cols: &[ColumnSchema],
    ) -> Result<(), EngineError> {
        let computed = |c: &ColumnSchema| {
            let expr = c.generated_stored_expr.as_ref();
            expr.map(|_| c.mysql.as_ref().is_some_and(|m| m.is_virtual))
        };
        // a stored column may become a plain one, and a plain one a stored one
        if (computed(old) == Some(true)) != (computed(new) == Some(true)) {
            return Err(EngineError::Unsupported(
                "'Changing the STORED status' is not supported for generated columns.".into(),
            ));
        }
        self.refuse_mutable_column(new, cols)
    }
}
