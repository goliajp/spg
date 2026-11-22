//! `set_config`, and `UPDATE pg_settings SET setting = … WHERE …`, which
//! PostgreSQL 18.6's rule `pg_settings_u` turns into `set_config(name,
//! setting, false)` for each row it matches whose name the SET leaves as it
//! was, the rows themselves unchanged by `pg_settings_n` (`UPDATE 0`).

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, UpdateStatement};
use spg_storage::Value;

use crate::{Engine, EngineError, QueryResult};

/// `UPDATE` of `pg_settings` itself, no relation of the path answering to it first.
pub(crate) fn targets_pg_settings(s: &UpdateStatement, cat: &spg_storage::Catalog) -> bool {
    use spg_sql::namespace::{bare_of, is_qualified, schema_of};
    let catalog = if is_qualified(&s.table) {
        schema_of(&s.table) == "pg_catalog"
    } else {
        cat.get(&s.table).is_none()
    };
    catalog && bare_of(&s.table) == "pg_settings" && s.ctes.is_empty() && s.from_sources.is_none()
}

impl Engine {
    /// `set_config(name, value, is_local)`: the value as `SHOW` now reads it,
    /// NULL resetting it; `None` for a value that is not text.
    pub(crate) fn apply_set_config(
        &mut self,
        pname: String,
        value: Value<'static>,
        is_local: bool,
    ) -> Result<Option<Value<'static>>, EngineError> {
        let pval = match value {
            Value::Text(s) => s.into_owned(),
            Value::Null => {
                self.clear_param_in_session(&pname);
                return Ok(Some(Value::Null));
            }
            _ => return Ok(None),
        };
        // `SET` in function form: it refuses what `SET` refuses, and answers
        // the value as `SHOW` now reads it (`8192kB` reads `8MB`)
        self.check_parameter_change(&pname, crate::parameter_acls::Via::Set)?;
        crate::guc_values::validate(&pname, &pval)?;
        let pval = if pname.eq_ignore_ascii_case("timezone") {
            self.canonicalize_timezone(&pval)?
        } else {
            pval
        };
        // outside a transaction a local change lasts no longer than the
        // routine making it, and the call when none is
        let passing =
            is_local && self.own_open_tx().is_none() && !crate::routine_settings::in_frame();
        let before = self.session_param(&pname).map(String::from);
        if is_local && !passing {
            self.set_local_param(pname.clone(), spg_sql::ast::SetValue::String(pval));
        } else {
            self.set_param_in_session(pname.clone(), spg_sql::ast::SetValue::String(pval));
        }
        let shown = match self.exec_show_parameter(pname.clone())? {
            QueryResult::Rows { mut rows, .. } if rows.len() == 1 => {
                rows.remove(0).values.remove(0)
            }
            _ => {
                return Err(EngineError::Internal(alloc::format!(
                    "SHOW {pname} is not one value"
                )));
            }
        };
        if passing {
            match before {
                Some(v) => self.set_session_param(pname, spg_sql::ast::SetValue::String(v)),
                None => self.clear_session_param(&pname),
            }
        }
        Ok(Some(shown))
    }

    /// See the module comment.
    pub(crate) fn exec_update_pg_settings(
        &mut self,
        s: &UpdateStatement,
    ) -> Result<QueryResult, EngineError> {
        if s.returning.is_some() {
            return Err(crate::rules::rule_returning_error("UPDATE", "pg_settings"));
        }
        const COLUMNS: [&str; 17] = [
            "name",
            "setting",
            "unit",
            "category",
            "short_desc",
            "extra_desc",
            "context",
            "vartype",
            "source",
            "min_val",
            "max_val",
            "enumvals",
            "boot_val",
            "reset_val",
            "sourcefile",
            "sourceline",
            "pending_restart",
        ];
        if let Some((c, _)) = s
            .assignments
            .iter()
            .find(|(c, _)| !COLUMNS.contains(&c.as_str()))
        {
            return Err(EngineError::Unsupported(alloc::format!(
                "column \"{c}\" of relation \"pg_settings\" does not exist"
            )));
        }
        // each matched row's name, and its name and setting as the SET leaves them
        let new = |col: &str| {
            s.assignments.iter().find(|(c, _)| c == col).map_or_else(
                || String::from(col),
                |(_, e): &(String, Expr)| alloc::format!("{e}"),
            )
        };
        let alias = s
            .alias
            .as_ref()
            .map_or_else(String::new, |a| alloc::format!(" AS {a}"));
        let filter = s
            .where_
            .as_ref()
            .map_or_else(String::new, |w| alloc::format!(" WHERE {w}"));
        let sql = alloc::format!(
            "SELECT name, ({})::text, ({})::text FROM pg_catalog.pg_settings{alias}{filter}",
            new("name"),
            new("setting"),
        );
        let QueryResult::Rows { rows, .. } = self.execute(&sql)? else {
            return Ok(QueryResult::CommandOk {
                affected: 0,
                modified_catalog: false,
            });
        };
        let calls: Vec<(String, Value<'static>)> = rows
            .into_iter()
            .filter_map(|mut r| {
                let setting = r.values.pop()?;
                let name = r.values.pop()?;
                match (r.values.pop()?, name) {
                    (Value::Text(old), Value::Text(n)) if old == n => {
                        Some((old.into_owned(), setting))
                    }
                    _ => None,
                }
            })
            .collect();
        for (name, setting) in calls {
            self.apply_set_config(name, setting, false)?;
        }
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: false,
        })
    }
}
