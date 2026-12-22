//! The semantic checks a SELECT owes before a row is read, in the one list
//! every route calls, the read-only streaming entry points too.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectItem, SelectStatement};

use super::{call_names, from_columns, oid_comparison, record_unnest};
use crate::{Engine, EngineError};

impl Engine {
    pub(crate) fn validate_before_scan(&self, stmt: &SelectStatement) -> Result<(), EngineError> {
        if crate::replay_mode::older_release() {
            return self.validate_as_older_release(stmt);
        }
        self.refuse_sets_in_predicates(stmt)?;
        record_unnest::defs_refused_by_type(stmt)?;
        self.validate_clause_columns(stmt)?;
        self.validate_function_names(stmt)?;
        self.validate_literal_coercions(stmt)?;
        self.validate_function_arity(stmt)?;
        self.validate_cast_targets(stmt)?;
        self.validate_predicate_is_boolean(stmt)?;
        oid_comparison::validate(stmt, self.active_catalog())?;
        self.check_wildcard_positions(stmt)?;
        let cat = self.active_catalog();
        crate::operand_types::check(
            stmt,
            &from_columns(cat, stmt),
            cat,
            self.sess().speaks_mysql,
        )?;
        crate::collate_assign::check_select(self, stmt)?;
        self.validate_subquery_qualified_columns(stmt)?;
        self.refuse_unknown_subquery_names(stmt)?;
        self.plan_errors(stmt).map_err(EngineError::Eval)?;
        self.validate_builtin_sums(stmt)
    }

    /// The checks a release before 9.2.0 made, for a statement of its log:
    /// one it ran is not refused here, and one it refused, whose error a
    /// block of the log caught, still is.
    fn validate_as_older_release(&self, stmt: &SelectStatement) -> Result<(), EngineError> {
        self.validate_clause_columns(stmt)?;
        self.older_function_names(stmt)?;
        self.validate_literal_coercions(stmt)?;
        self.validate_function_arity(stmt)?;
        self.validate_cast_targets(stmt)?;
        self.validate_predicate_is_boolean(stmt)?;
        oid_comparison::validate(stmt, self.active_catalog())?;
        self.validate_subquery_qualified_columns(stmt)
    }

    /// The names such a release judged: those `stmt`'s own list, WHERE,
    /// HAVING and ORDER BY call outside a CASE and the like, by the bare
    /// name, whatever schema was written.
    fn older_function_names(&self, stmt: &SelectStatement) -> Result<(), EngineError> {
        let items = stmt.items.iter().filter_map(|i| match i {
            SelectItem::Expr { expr, .. } => Some(expr),
            _ => None,
        });
        let mut calls: Vec<(String, Vec<Expr>)> = Vec::new();
        for e in items
            .chain(&stmt.where_)
            .chain(&stmt.having)
            .chain(stmt.order_by.iter().map(|o| &o.expr))
        {
            call_names::collect_function_calls(e, &mut calls);
        }
        let cat = self.active_catalog();
        let cols = crate::describe::columns::named(cat, stmt);
        for (name, args) in calls {
            let bare = spg_sql::namespace::bare_of(&name);
            let made = |f: &spg_storage::FunctionDef| f.name.eq_ignore_ascii_case(bare);
            if crate::eval::arity::KNOWN_FUNCTION_NAMES
                .binary_search(&bare)
                .is_err()
                && !cat.functions().values().any(made)
                // an argument is a column or a literal, whose type it knew
                && args.iter().all(|a| super::static_arg_type(a, &cols).is_some())
                && let Some(e) = self.unresolved_call_in(bare, &args, &cols, &[])
            {
                return Err(e);
            }
        }
        Ok(())
    }
}
