//! PL/pgSQL's GET DIAGNOSTICS, and what an exception handler knows of the
//! error it caught.

use alloc::borrow::Cow;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::Value;

use super::{BodyCtx, TriggerError};

/// Where a CONTEXT line puts an error raised by a DECLARE's initial value.
const INITIALIZING: &str = "during statement block local variable initialization";

/// The items a handler records of the error it caught.
const CAUGHT: [&str; 10] = [
    "RETURNED_SQLSTATE",
    "MESSAGE_TEXT",
    "PG_EXCEPTION_DETAIL",
    "PG_EXCEPTION_HINT",
    "PG_EXCEPTION_CONTEXT",
    "SCHEMA_NAME",
    "TABLE_NAME",
    "COLUMN_NAME",
    "CONSTRAINT_NAME",
    "PG_DATATYPE_NAME",
];

/// Where a live body is: the statement it is on (the innermost wins, so an
/// error's CONTEXT names it), the rows its last write processed, and its name in a CONTEXT line.
pub(crate) struct Trace<'a> {
    pub(crate) at: core::cell::Cell<(u32, &'static str)>,
    /// what the statement there ran, for the CONTEXT line it starts with
    pub(crate) text: core::cell::RefCell<Option<String>>,
    pub(crate) rows: core::cell::Cell<u64>,
    pub(crate) routine: &'a str,
    /// whether the error now leaving a statement has been given its QUERY
    pub(crate) settled: core::cell::Cell<bool>,
    /// what finds a variable a query names where a column has its name
    pub(crate) conflicts: Option<&'a crate::plpgsql::conflicts::Conflicts<'a>>,
    /// what reads a statement again once the search path moved
    pub(crate) follow: Option<&'a super::moved_path::Follow<'a>>,
    /// the shadowed names a body not run live was read by: see [`Self::reading`]
    pub(crate) names: Option<&'a [(String, String)]>,
    /// what refuses an EXECUTE's text that calls `position` as an older
    /// release's, where a user has a set-returning function of that name
    pub(crate) two_positions: Option<&'a TwoPositions<'a>>,
}

/// See [`crate::Engine::refuse_executed_position`].
pub(crate) type TwoPositions<'a> =
    dyn Fn(&spg_sql::ast::Statement, usize) -> Result<(), spg_sql::parser::ParseError> + 'a;

impl<'a> Trace<'a> {
    /// A body named `routine` in CONTEXT lines, before its first statement.
    pub(crate) fn new(routine: &'a str) -> Self {
        let (at, rows) = (core::cell::Cell::new((0, "")), core::cell::Cell::new(0));
        let text = core::cell::RefCell::new(None);
        Self {
            at,
            text,
            rows,
            routine,
            settled: core::cell::Cell::new(false),
            conflicts: None,
            follow: None,
            names: None,
            two_positions: None,
        }
    }
}

/// FOUND: whether the last SQL statement or FOR loop met a row; a body
/// starts with it false.
pub(crate) fn set_found(locals: &mut BTreeMap<String, Value<'static>>, found: bool) {
    locals.insert("found".into(), Value::Bool(found));
}

fn caught_key(item: &str) -> String {
    alloc::format!("\0caught {item}")
}

/// An error's SQLSTATE and its whole text, DETAIL and HINT lines included.
pub(crate) fn full_error(err: &TriggerError) -> (Cow<'static, str>, String) {
    match err {
        // a RAISE may name its own code
        TriggerError::RaiseException {
            message, sqlstate, ..
        } => (
            sqlstate.clone().map_or(Cow::Borrowed("P0001"), Into::into),
            message.clone(),
        ),
        TriggerError::Sql {
            sqlstate, message, ..
        } => (sqlstate.clone(), message.clone()),
        TriggerError::EvalFailed { cause, .. } => {
            crate::sqlstate::error_to_wire(&crate::EngineError::Eval(cause.clone()))
        }
        other => crate::sqlstate::error_to_wire(&crate::EngineError::Unsupported(alloc::format!(
            "{other}"
        ))),
    }
}

/// `e`, raised by a statement PostgreSQL parses as `queries`, with the
/// QUERY it carries when PG raises it while parsing one of them.
pub(crate) fn with_query(e: TriggerError, queries: &[String]) -> TriggerError {
    let (code, full) = full_error(&e);
    let Some(query) = crate::plpgsql::errors::query_suffix(&code, &full, queries) else {
        return e;
    };
    match e {
        TriggerError::EvalFailed { function, .. } => TriggerError::EvalFailed {
            function,
            cause: crate::eval::EvalError::Raised {
                sqlstate: code,
                message: full + &query,
            },
        },
        TriggerError::Sql {
            function,
            sqlstate,
            message,
        } => TriggerError::Sql {
            function,
            sqlstate,
            message: message + &query,
        },
        other => other,
    }
}

/// `PL/pgSQL function f(integer) line 3 at RAISE`, for where `trace` is.
fn context_line(trace: Option<&Trace<'_>>) -> String {
    trace.map_or_else(String::new, Trace::context)
}

impl<'a> Trace<'a> {
    /// The same, refusing a query that names a variable where a column has
    /// its name, as `find` finds it.
    pub(crate) fn checked(
        routine: &'a str,
        find: &'a crate::plpgsql::conflicts::Conflicts<'a>,
    ) -> Self {
        Self {
            conflicts: Some(find),
            ..Self::new(routine)
        }
    }
}

impl Trace<'_> {
    /// The walk is at `stmt`.
    pub(crate) fn note(&self, stmt: &spg_sql::ast::PlPgSqlStmt) {
        let kind = super::plpgsql_stmt_kind_name(&stmt.kind);
        let (text, kind) = super::context_text::describe(stmt, kind);
        self.at.set((stmt.line, kind));
        *self.text.borrow_mut() = text;
        self.settled.set(false);
    }

    /// The walk is at declaration `d`, about to give it its initial value.
    pub(crate) fn note_declaration(&self, d: &spg_sql::ast::PlPgSqlDeclare) {
        self.at.set((d.line, INITIALIZING));
        *self.text.borrow_mut() = super::context_text::declaration(d);
        self.settled.set(false);
    }

    /// The texts PostgreSQL parses for `stmt`, which the walk is at: an
    /// EXECUTE's is the string it ran.
    pub(crate) fn queries(&self, stmt: &spg_sql::ast::PlPgSqlStmt) -> Vec<String> {
        if !matches!(
            stmt.kind,
            spg_sql::ast::PlPgSqlStmtKind::ExecuteDynamic { .. }
        ) {
            return super::context_text::queries(stmt);
        }
        let ran = self.text.borrow();
        let sql = ran
            .as_deref()
            .and_then(|t| t.strip_prefix("SQL statement \""));
        sql.and_then(|t| t.strip_suffix('"'))
            .map(String::from)
            .into_iter()
            .collect()
    }

    /// PostgreSQL's CONTEXT for where the body is: what the statement ran,
    /// then `PL/pgSQL function f(integer) line 3 at RAISE`.
    pub(crate) fn context(&self) -> String {
        let (line, kind) = self.at.get();
        let at = if kind == INITIALIZING { "" } else { "at " };
        let first = self
            .text
            .borrow()
            .clone()
            .map(|t| t + "\n")
            .unwrap_or_default();
        alloc::format!(
            "{first}PL/pgSQL function {} line {line} {at}{kind}",
            self.routine
        )
    }
}

/// A handler starts on `err`: SQLSTATE and SQLERRM, and what GET STACKED
/// DIAGNOSTICS reads. Returns what the handler's end puts back.
pub(crate) fn enter_handler(
    locals: &mut BTreeMap<String, Value<'static>>,
    err: &TriggerError,
    trace: Option<&Trace<'_>>,
) -> Vec<(String, Option<Value<'static>>)> {
    let (code, full) = full_error(err);
    // the routines the error came up through, innermost first
    let (full, inner) = full.split_once("\nCONTEXT:  ").unwrap_or((&full, ""));
    let (full, query) = crate::error_fields::take_internal_query(full);
    // an error PG reports with a QUERY has no line quoting the statement
    if let Some(t) = trace
        && (query.is_some() || crate::plpgsql::errors::quoted_as_query(&code, t.at.get().1))
    {
        *t.text.borrow_mut() = None;
    }
    let (main, detail, hint) = crate::sqlstate::split_detail_and_hint(full);
    let (main, named) = crate::error_fields::take_named(main);
    let fields = named.or(crate::error_fields::error_fields(&code, main, None));
    let main = crate::sqlstate::without_table_suffix(&code, main);
    locals.insert("sqlerrm".into(), Value::text(String::from(main)));
    locals.insert("sqlstate".into(), Value::text(String::from(&*code)));
    let field = |f: Option<String>| f.unwrap_or_default();
    let values = [
        String::from(&*code),
        String::from(main),
        String::from(detail.unwrap_or("")),
        String::from(hint.unwrap_or("")),
        [inner, &context_line(trace)]
            .iter()
            .filter(|c| !c.is_empty())
            .copied()
            .collect::<alloc::vec::Vec<_>>()
            .join("\n"),
        field(fields.schema),
        field(fields.table),
        field(fields.column),
        field(fields.constraint),
        field(fields.datatype),
    ];
    CAUGHT
        .iter()
        .zip(values)
        .map(|(item, v)| {
            let key = caught_key(item);
            let before = locals.insert(key.clone(), Value::text(v));
            (key, before)
        })
        .collect()
}

/// The handler ended: what an enclosing one caught is back.
pub(crate) fn leave_handler(
    locals: &mut BTreeMap<String, Value<'static>>,
    saved: Vec<(String, Option<Value<'static>>)>,
) {
    for (key, before) in saved {
        match before {
            Some(v) => locals.insert(key, v),
            None => locals.remove(&key),
        };
    }
}

/// `GET [STACKED] DIAGNOSTICS var = ITEM, …` on `line` of the body.
pub(crate) fn get(
    stacked: bool,
    items: &[(String, String)],
    line: u32,
    locals: &mut BTreeMap<String, Value<'static>>,
    ctx: &BodyCtx<'_>,
) -> Result<(), TriggerError> {
    let fail = |sqlstate: &'static str, message: String| TriggerError::Sql {
        function: ctx.function.into(),
        sqlstate: Cow::Borrowed(sqlstate),
        message,
    };
    if stacked && !locals.contains_key(&caught_key(CAUGHT[0])) {
        let msg = "GET STACKED DIAGNOSTICS cannot be used outside an exception handler";
        return Err(fail("0Z002", msg.into()));
    }
    for (var, item) in items {
        let v = match item.as_str() {
            "ROW_COUNT" => Value::BigInt(i64::try_from(ctx.rows.get()).unwrap_or(i64::MAX)),
            "PG_ROUTINE_OID" => match locals.get(crate::plpgsql::ROUTINE_OID) {
                Some(Value::Text(o)) => Value::BigInt(o.parse().unwrap_or(0)),
                _ => Value::BigInt(0),
            },
            "PG_CONTEXT" => {
                let here = ctx.trace.map(|t| Trace::new(t.routine));
                if let Some(h) = &here {
                    h.at.set((line, "GET DIAGNOSTICS"));
                }
                Value::text(context_line(here.as_ref()))
            }
            i if stacked && CAUGHT.contains(&i) => locals[&caught_key(i)].clone(),
            other => {
                let msg = alloc::format!("GET DIAGNOSTICS item {other} is not supported");
                return Err(fail("0A000", msg));
            }
        };
        crate::plpgsql::set_local(locals, var, v).map_err(|c| ctx.failed(c))?;
    }
    Ok(())
}
