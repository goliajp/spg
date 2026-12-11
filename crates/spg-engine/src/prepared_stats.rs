//! What `pg_prepared_statements` tells of a SQL-level prepared statement
//! beyond its text: the types its result has, and which plans its
//! executions took, counted as PostgreSQL 18.6 counts them.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Statement;
use spg_storage::{ColumnSchema, DataType, Row, Value};

use crate::{CancelToken, Engine, EngineError, QueryResult};

mod reread;
pub use reread::TypeReading;
pub(crate) use reread::write_section_ended;
mod result_types;
mod wire;
pub(crate) use result_types::result_types;
pub(crate) use wire::WireNames;

/// One SQL-level prepared statement.
#[derive(Debug, Clone)]
pub(crate) struct PreparedSqlStatement {
    /// The body with its `$N` placeholders still in place.
    pub(crate) body: spg_sql::ast::Statement,
    /// Declared parameter type names, in order; empty when PG would have inferred them.
    pub(crate) param_types: alloc::vec::Vec<String>,
    /// The whole `PREPARE …` text, which `pg_prepared_statements` reports verbatim.
    pub(crate) source: String,
    /// When it was prepared, the result's type names (none for no result),
    /// and the generic and custom plans its executions took.
    pub(crate) prepared_at: Option<i64>,
    pub(crate) result_types: Option<alloc::vec::Vec<(i64, String)>>,
    pub(crate) plans: (i64, i64),
    /// The types EXECUTE binds its arguments as when one is declared timestamp, date or
    /// timestamptz (empty otherwise), and whether one then meets the other kind.
    pub(crate) zone_bind: (Vec<u32>, bool),
    /// The search path read two of its FROM names apart: EXECUTE checks
    /// them again under the path it runs under.
    pub(crate) names_by_path: bool,
    /// The built-in type names the search path shadowed when the body was read.
    pub(crate) types: Vec<(String, String)>,
    /// The parameter types PREPARE fixed, which a later reading keeps.
    pub(crate) fixed: Vec<String>,
    /// The `PREPARE …` statement's own text, which a later reading parses.
    pub(crate) text: String,
    /// The schemas its bare names were looked for in, which a later
    /// reading is made for only once they changed.
    pub(crate) path: Vec<String>,
}

/// Count one execution of `name`'s plan: a statement with no parameter is
/// always planned generically; one with parameters by `plan_cache_mode`,
/// and under `auto` custom the first five times, then generic.
pub(crate) fn count_plan(engine: &mut Engine, name: &str, mode: Option<&str>) {
    let Some(entry) =
        alloc::sync::Arc::make_mut(&mut engine.sess_mut().prepared_statements).get_mut(name)
    else {
        return;
    };
    let parameters = crate::describe::max_placeholder(&entry.body) > 0;
    let generic = match mode {
        _ if !parameters => true,
        Some("force_generic_plan") => true,
        Some("force_custom_plan") => false,
        _ => entry.plans.1 >= 5,
    };
    if generic {
        entry.plans.0 += 1;
    } else {
        entry.plans.1 += 1;
    }
}

impl Engine {
    /// `PREPARE`, for this session; a name taken already is an error.
    pub(crate) fn exec_prepare(
        &mut self,
        name: String,
        param_types: alloc::vec::Vec<String>,
        mut body: Statement,
        source: String,
    ) -> Result<QueryResult, EngineError> {
        let names_by_path = self.refuse_duplicate_names(&body)?;
        // analysed with its names bound as a statement sent alone is; kept as parsed for EXECUTE
        let bound = self.bound(&body);
        crate::nested_joins::rewrite(self.active_catalog(), &mut body);
        let sess = self.sess();
        if sess.prepared_statements.contains_key(&name) || sess.wire.statements.contains_key(&name)
        {
            return Err(wire::already_exists(&name));
        }
        // PG refuses a PREPARE whose parameter is deduced as two types (`$4` in a bigint column and
        // in `CASE WHEN $4 > 0`), but only when the type was not declared: sqlx always declares,
        // and a declared parameter runs on PG.
        if let Some((n, first, second)) =
            crate::describe::conflicting_parameter_deductions(&body, self.active_catalog())
            && param_types.get((n as usize).saturating_sub(1)).is_none()
        {
            return Err(EngineError::Unsupported(alloc::format!(
                "inconsistent types deduced for parameter ${n} DETAIL: {first} versus {second}"
            )));
        }
        // v7.40.11 — PG runs parse analysis at PREPARE: `PREPARE p AS
        // SELECT * FROM no_such_table` is an error there (measured on
        // 18.6), and so is a statement naming a column no source has. SPG accepted both and failed
        // at EXECUTE instead. Same entry point the wire's Parse uses, so the two cannot disagree
        // about which statements are preparable.
        let (inferred, result) = self.describe_prepared_typed(&bound, &param_types)?;
        let types = self.parse_types();
        let fixed = reread::fixed_types(self.active_catalog(), &param_types, &inferred, &types);
        let zone_bind = self.zone_bind(&body, &param_types, inferred);
        self.check_prepared(&bound, &param_types)?;
        let (text, path) = (source.clone(), self.read_path());
        let result_types = crate::prepared_stats::result_types(&body, &result, &param_types);
        let prepared_at = self.clock.map(|f| f());
        alloc::sync::Arc::make_mut(&mut self.sess_mut().prepared_statements).insert(
            name,
            crate::PreparedSqlStatement {
                body,
                param_types,
                source,
                prepared_at,
                result_types,
                plans: (0, 0),
                zone_bind,
                names_by_path,
                types,
                fixed,
                text,
                path,
            },
        );
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: false,
        })
    }

    /// The tag verb of the statement prepared under `name`, for the
    /// wire's `CommandComplete`: `EXECUTE p` answers with the prepared
    /// statement's own tag, as PostgreSQL 18.6 does (`INSERT 0 1`, not
    /// `EXECUTE`), which is where a driver reads its row count. The verb
    /// only; the count belongs to the caller.
    #[must_use]
    pub fn prepared_statement_verb(&self, name: &str) -> Option<&'static str> {
        use spg_sql::ast::Statement as S;
        let entry = self.sess().prepared_statements.get(name)?;
        Some(match &entry.body {
            S::Insert(_) => "INSERT",
            S::Update(_) => "UPDATE",
            S::Delete(_) => "DELETE",
            S::Merge(_) => "MERGE",
            S::Select(_) => "SELECT",
            _ => return None,
        })
    }

    pub(crate) fn exec_execute(
        &mut self,
        name: &str,
        args: &[spg_sql::ast::Expr],
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        let early = self.reread_prepared(name, args)?;
        let Some(entry) = self.sess().prepared_statements.get(name) else {
            return Err(EngineError::Unsupported(alloc::format!(
                "prepared statement \"{name}\" does not exist"
            )));
        };
        if entry.names_by_path {
            self.refuse_duplicate_names(&entry.body)?;
        }
        let mut body = entry.body.clone();
        let declared = entry.param_types.clone();
        let (mut oids, zone_sites) = entry.zone_bind.clone();
        let mode = self.session_param("plan_cache_mode").map(String::from);
        crate::prepared_stats::count_plan(self, name, mode.as_deref());
        // the body was stored as parsed, before the pre-passes; the clock
        // fold among them reads the instant of each EXECUTE, as on PG 18.6
        self.preprocess(&mut body);
        let params = match early {
            Some(params) => params,
            None => self.execute_arguments(args, &declared, &body)?,
        };
        crate::describe_prepared::type_null_arguments(&mut body, &declared, &params);
        crate::describe_prepared::type_string_parameters(&mut body, &declared, &params);
        // in the transaction the EXECUTE runs in
        let tx = self.current_tx.unwrap_or(crate::IMPLICIT_TX);
        // a timestamp, date or timestamptz declared is bound as one, whatever its place implies
        if oids.is_empty() || crate::replay_mode::older_release() {
            return self.execute_prepared_in_with_cancel(body, &params, tx, cancel);
        }
        oids.resize(params.len(), 0);
        self.bind_parameters_at(&mut body, &params, &oids, zone_sites)?;
        self.execute_prepared_in_with_cancel(body, &[], tx, cancel)
    }

    /// `DEALLOCATE <name>`, an error for a name not prepared, or `ALL`;
    /// either drops Parse-named statements too.
    pub(crate) fn exec_deallocate(
        &mut self,
        name: Option<&str>,
    ) -> Result<QueryResult, EngineError> {
        match name {
            None => {
                self.sess_mut().prepared_statements = alloc::sync::Arc::default();
                self.sess_mut().wire.drop_all();
                Ok(QueryResult::CommandOk {
                    affected: 0,
                    modified_catalog: false,
                })
            }
            Some(n) => {
                if alloc::sync::Arc::make_mut(&mut self.sess_mut().prepared_statements)
                    .remove(n)
                    .is_none()
                    && !self.sess_mut().wire.drop_one(n)
                {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "prepared statement \"{n}\" does not exist"
                    )));
                }
                Ok(QueryResult::CommandOk {
                    affected: 0,
                    modified_catalog: false,
                })
            }
        }
    }

    /// Report the prepared statement `name` as the whole multi-statement
    /// message the client sent it in, as PostgreSQL 18.6 reports a PREPARE
    /// sent at top level; one a DO block or a function runs reports its own.
    pub(crate) fn report_message_text(&mut self, name: &str) {
        let Some(script) = self.sess().script_text.clone() else {
            return;
        };
        let prepared = alloc::sync::Arc::make_mut(&mut self.sess_mut().prepared_statements);
        if let Some(entry) = prepared.get_mut(name) {
            entry.source = script;
        }
    }

    /// The host runs the statements of the multi-statement message `text`
    /// one by one; `None` when it is done.
    pub fn set_script_text(&mut self, text: Option<String>) {
        self.sess_mut().script_text = text;
    }
}

/// The columns of `pg_prepared_statements`, which lists this session's
/// SQL-level prepared statements; the catalog lists them without the rows.
pub(crate) fn pg_prepared_statements_schema() -> Vec<ColumnSchema> {
    alloc::vec![
        ColumnSchema::new("name", DataType::Text, false),
        ColumnSchema::new("statement", DataType::Text, false),
        ColumnSchema::new("prepare_time", DataType::Timestamptz, true),
        ColumnSchema::new(
            "parameter_types",
            DataType::RegArray(spg_storage::RegElem::Type),
            false,
        ),
        ColumnSchema::new(
            "result_types",
            DataType::RegArray(spg_storage::RegElem::Type),
            true
        ),
        ColumnSchema::new("from_sql", DataType::Bool, false),
        ColumnSchema::new("generic_plans", DataType::BigInt, false),
        ColumnSchema::new("custom_plans", DataType::BigInt, false),
    ]
}

pub(crate) fn synth_pg_prepared_statements(
    sess: &crate::SessionBag,
) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
    let schema = pg_prepared_statements_schema();
    let mut rows: Vec<Row<'static>> = (sess.prepared_statements.iter())
        .map(|(name, p)| {
            Row::new(alloc::vec![
                Value::text(name.clone()),
                Value::text(p.source.clone()),
                p.prepared_at.map_or(Value::Null, Value::Timestamp),
                Value::RegArray(
                    spg_storage::RegElem::Type,
                    p.param_types
                        .iter()
                        // the CANONICAL name (`int` is `integer`), as on PG
                        .map(|t| {
                            let name = crate::conversions::type_name_to_data_type(t).map_or_else(
                                || t.clone(),
                                crate::system_catalog::pg_data_type_text,
                            );
                            let oid = crate::conversions::regtype_name_to_oid(&name).unwrap_or(0);
                            Some((oid, name.into_boxed_str()))
                        })
                        .collect(),
                ),
                p.result_types.as_ref().map_or(Value::Null, |types| {
                    let named = types
                        .iter()
                        .map(|(o, n)| Some((*o, n.clone().into_boxed_str())));
                    Value::RegArray(spg_storage::RegElem::Type, named.collect())
                }),
                // every entry here arrived through SQL PREPARE
                Value::Bool(true),
                Value::BigInt(p.plans.0),
                Value::BigInt(p.plans.1),
            ])
        })
        .collect();
    rows.extend(sess.wire.statements.iter().map(wire::row));
    (schema, rows)
}
