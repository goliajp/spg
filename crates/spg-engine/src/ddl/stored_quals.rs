//! A partial index's predicate and a policy's USING and WITH CHECK are
//! analysed when they are created, whether or not the table has rows: a
//! name they cannot resolve, a literal its column's type cannot read, an
//! operator no types match, a condition that is not boolean. A column's
//! constant default is computed when it is declared, except where one of its
//! operators fails, which each INSERT using it reports (matches PG18
//! behavior).

use alloc::string::String;
use spg_sql::ast::{CreateIndexStatement, Expr};
use spg_storage::ColumnSchema;

use crate::{Engine, EngineError};

impl Engine {
    pub(super) fn check_index_predicate(
        &self,
        stmt: &CreateIndexStatement,
    ) -> Result<(), EngineError> {
        // a logged index committed under a build that did not analyse it
        let Some(pred) = stmt
            .partial_predicate
            .as_ref()
            .filter(|_| !crate::replay_mode::active())
        else {
            return Ok(());
        };
        let cat = self.active_catalog();
        let Some(t) = cat.get_written(&stmt.table, stmt.table_qualified) else {
            return Ok(());
        };
        let cols = &t.schema().columns;
        self.check_expr_names(pred, cols, crate::expr_names::Place::Row)?;
        self.check_qual(pred, cols, "WHERE")
    }

    /// A policy's USING or WITH CHECK over table `key`, its names already
    /// checked.
    pub(super) fn check_policy_qual(&self, key: &str, e: &Expr) -> Result<(), EngineError> {
        if crate::replay_mode::active() {
            return Ok(());
        }
        match self.active_catalog().get(key) {
            Some(t) => self.check_qual(e, &t.schema().columns, "POLICY"),
            None => Ok(()),
        }
    }

    fn check_qual(
        &self,
        e: &Expr,
        cols: &[ColumnSchema],
        clause: &'static str,
    ) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        crate::operand_types::check_stored(e, cols, cat, self.sess().speaks_mysql)?;
        crate::operand_types::boolean(clause, e, cols, cat)
    }
}

/// `schema` with the constant `default` computed once now, or, where an
/// operator in it fails, computed by each INSERT that uses it.
pub(super) fn constant_default(
    mut schema: ColumnSchema,
    default: Expr,
    written: Option<String>,
    mysql: bool,
    catalog: Option<&spg_storage::Catalog>,
) -> Result<ColumnSchema, EngineError> {
    let folded = crate::dml::mysql_assign::constant(default.clone(), mysql, catalog);
    // a user-typed column is still the parser's Text placeholder
    // here; its default is coerced once the type is bound
    let coerced = match folded {
        Ok(raw) if schema.user_enum_type.is_some() => Ok(raw),
        Ok(raw) if mysql => {
            let (v, text) = crate::dml::mysql_assign::default(raw, &schema)?;
            schema.default_text = written.or(text);
            Ok(v)
        }
        Ok(raw) => crate::coerce_value(raw, schema.ty, &schema.name, 0),
        Err(e) => Err(e),
    };
    match coerced {
        Ok(v) => Ok(schema.with_default(v)),
        Err(e) if !mysql && computed_later(&e) => {
            Ok(schema.with_runtime_default(alloc::format!("{default}")))
        }
        Err(e) => Err(e),
    }
}

/// The error the constant `default` of the column `schema` raises when it
/// is computed, of the kind CREATE TABLE leaves to each INSERT; ADD COLUMN
/// computes the default once, with or without rows (matches PG18 behavior).
pub(super) fn failing_constant_default(
    default: &Expr,
    schema: &ColumnSchema,
    catalog: &spg_storage::Catalog,
) -> Option<EngineError> {
    let folded = crate::dml::mysql_assign::constant(default.clone(), false, Some(catalog));
    let coerced = folded.and_then(|raw| crate::coerce_value(raw, schema.ty, &schema.name, 0));
    coerced.err().filter(computed_later)
}

/// Whether `e`, refused computing a default once when its column was
/// declared, is raised by what the default applies (an operator, a cast
/// between types, the column's length or precision), which every INSERT
/// computing the default raises instead, rather than by a literal the
/// declaration reads (`DEFAULT 1/0` and `smallint DEFAULT 100000` are
/// declared, `int DEFAULT 'abc'` is not; matches PG18 behavior).
pub(crate) fn computed_later(e: &EngineError) -> bool {
    let (code, msg) = crate::sqlstate::error_to_wire(e);
    match &*code {
        "22012" | "22001" => true,
        "22003" => !msg.contains("\" is out of range for type "),
        _ => false,
    }
}
