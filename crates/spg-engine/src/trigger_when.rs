//! A trigger's WHEN reads the row its event changes, as NEW and OLD, and
//! nothing else. It was stored unchecked and re-read on every firing, so
//! a column it named that did not exist made each later INSERT fail;
//! PostgreSQL 18.6 refuses it at CREATE TRIGGER, before the function.

use alloc::boxed::Box;

use spg_sql::ast::{CreateTriggerStatement, TriggerEvent, TriggerForEach};

use crate::eval::EvalError;
use crate::{Engine, EngineError};

impl Engine {
    pub(crate) fn check_trigger_when(&self, s: &CreateTriggerStatement) -> Result<(), EngineError> {
        let (Some(when), Some(table)) = (&s.when_condition, self.active_catalog().get(&s.table))
        else {
            return Ok(());
        };
        let mut refs = alloc::vec::Vec::new();
        crate::select::collect_plain_column_refs(when, &mut refs);
        let has = |e: TriggerEvent| s.events.contains(&e);
        for c in refs.into_iter().filter(|c| !c.name.is_empty()) {
            let at = |m: &str| EngineError::At {
                token: c.token,
                inner: Box::new(EngineError::Unsupported(m.into())),
            };
            let whole_row =
                |n: &str| n.eq_ignore_ascii_case("new") || n.eq_ignore_ascii_case("old");
            // the whole row: `NEW`, and `OLD` of `OLD.*`
            let (row, whole) = match c.qualifier.as_deref().map(str::to_ascii_lowercase) {
                None if whole_row(&c.name) => (c.name.to_ascii_lowercase(), true),
                None => {
                    return Err(EngineError::Eval(EvalError::ColumnNotFound {
                        name: c.name,
                        token: c.token,
                    }));
                }
                Some(q) if q == "new" || q == "old" => (q, false),
                Some(q) => {
                    return Err(EngineError::Eval(EvalError::UnknownQualifier {
                        qualifier: q,
                        column: c.name,
                        token: c.token,
                    }));
                }
            };
            if s.for_each == TriggerForEach::Statement {
                return Err(at(
                    "statement trigger's WHEN condition cannot reference column values",
                ));
            }
            if row == "old" && has(TriggerEvent::Insert) {
                return Err(at(
                    "INSERT trigger's WHEN condition cannot reference OLD values",
                ));
            }
            if row == "new" && has(TriggerEvent::Delete) {
                return Err(at(
                    "DELETE trigger's WHEN condition cannot reference NEW values",
                ));
            }
            if !whole
                && !table
                    .schema()
                    .columns
                    .iter()
                    .any(|k| self.col_name_eq(&k.name, &c.name))
            {
                return Err(EngineError::Eval(EvalError::QualifiedColumnNotFound {
                    qualifier: row,
                    column: c.name,
                    token: c.token,
                }));
            }
        }
        Ok(())
    }
}
