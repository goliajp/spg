//! A `LANGUAGE sql` function's body, checked when the function is made.
//!
//! PostgreSQL 18.6 parses the body and analyses each statement at CREATE
//! FUNCTION unless `check_function_bodies` is off, which pg_dump sets. A
//! PL/pgSQL body is checked there too: its RETURNs and its variables.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    CreateFunctionStatement, Expr, FunctionArgMode, FunctionBody, FunctionReturn, Statement,
};
use spg_sql::lexer::{Dialect, LexErrorKind as K, Token};
use spg_storage::FunctionDef;

use crate::operand_types::constant_calls::keep_calls_of;
use crate::{Engine, EngineError};

mod call_place;
mod nul_verdict;
mod own_calls;
mod params;
pub(crate) mod reading;
mod reg_literals;
mod returns;
pub(crate) mod several;
pub use call_place::refused_in_body;

/// PostgreSQL 18.6 refuses a CALL in a `BEGIN ATOMIC` body, whatever
/// `check_function_bodies` says; a log replays what it once accepted.
fn refuse_call_in_atomic(s: &CreateFunctionStatement) -> Result<(), EngineError> {
    let (FunctionBody::Raw(body), true) = (&s.body, s.body_form.is_standard()) else {
        return Ok(());
    };
    let calls = spg_sql::parser::parse_stored_statements(body)
        .is_ok_and(|st| st.iter().any(|x| matches!(x, Statement::Call { .. })));
    if !calls || !s.language.eq_ignore_ascii_case("sql") || crate::replay_mode::active() {
        return Ok(());
    }
    Err(EngineError::Raised {
        sqlstate: Cow::Borrowed("0A000"),
        message: String::from("CALL is not yet supported in unquoted SQL function body"),
    })
}

/// A `sql` or `plpgsql` body of an older release's log, parsed as a call of
/// it parses it: one refused there would be refused by every later call.
fn refuse_unparsed_body(s: &CreateFunctionStatement) -> Result<(), EngineError> {
    let (FunctionBody::Raw(body) | FunctionBody::PlPgSql { src: body, .. }) = &s.body;
    let refused = match s.language.to_ascii_lowercase().as_str() {
        "sql" => spg_sql::parser::parse_stored_statements(body).err(),
        "plpgsql" => spg_sql::parse_function_body(body).err(),
        _ => None,
    };
    refused.map_or(Ok(()), |e| Err(EngineError::Parse(e)))
}

impl Engine {
    /// The body analysed as PostgreSQL analyses it, then a CALL in a
    /// `BEGIN ATOMIC` body refused. `key` is what the routine is stored under.
    pub(crate) fn check_function_body(
        &self,
        s: &CreateFunctionStatement,
        key: &str,
    ) -> Result<(), EngineError> {
        // a release before 9.2.0 stored the body without judging what it names
        if crate::replay_mode::older_release() {
            return if self.bodies_unchecked() {
                Ok(())
            } else {
                refuse_unparsed_body(s)
            };
        }
        self.analyse_function_body(s, key)?;
        refuse_call_in_atomic(s)
    }

    /// Whether `check_function_bodies` is off.
    fn bodies_unchecked(&self) -> bool {
        self.sess()
            .session_params
            .get("check_function_bodies")
            .is_some_and(|v| {
                matches!(
                    v.to_ascii_lowercase().as_str(),
                    "off" | "false" | "0" | "no"
                )
            })
    }

    fn analyse_function_body(
        &self,
        s: &CreateFunctionStatement,
        key: &str,
    ) -> Result<(), EngineError> {
        let off = self.bodies_unchecked();
        // a VOID function's RETURN carries nothing, nor one returning a set,
        // nor one with OUT parameters (RETURNS TABLE's columns are), whose
        // values are the result
        let returns = match &s.returns {
            FunctionReturn::Other(r) => r.to_ascii_uppercase(),
            _ => String::new(),
        };
        let set = returns.starts_with("SETOF ") || returns.starts_with("TABLE(");
        let outs = returns.starts_with("TABLE(")
            || s.args
                .iter()
                .any(|a| matches!(a.mode, FunctionArgMode::Out | FunctionArgMode::InOut));
        if let (false, FunctionBody::PlPgSql { src, block }) = (off, &s.body) {
            self.resolve_declared_collations(block)?;
            let to = match (set, outs) {
                (true, _) => Some("returning set\nHINT:  Use RETURN NEXT or RETURN QUERY."),
                (false, true) => Some("with OUT parameters"),
                _ => matches!(s.returns, FunctionReturn::Void).then_some("returning void"),
            };
            if let Some((to, at)) = to.zip(returned(src)) {
                let message = alloc::format!("RETURN cannot have a parameter in function {to}");
                return Err(at_body(message, at));
            }
            return_next_fits(src, set, outs)?;
        }
        // a variable a PL/pgSQL body assigns to must be one it declares
        if let (false, FunctionBody::PlPgSql { block, src }) = (off, &s.body) {
            let mut params: Vec<String> = s.args.iter().filter_map(|a| a.name.clone()).collect();
            // and RETURNS TABLE's columns, which it sets as OUT parameters
            if let Some(cols) = returns.strip_prefix("TABLE(") {
                let name = |c: &str| c.split_whitespace().next().map(str::to_ascii_lowercase);
                params.extend(cols.trim_end_matches(')').split(',').filter_map(name));
            }
            spg_sql::plpgsql_scope::check_body(block, src, &params).map_err(EngineError::Parse)?;
        }
        // the body a client wrote is lexed as its statement is; a log keeps what it logged
        if let (false, FunctionBody::Raw(body)) = (off || crate::replay_mode::active(), &s.body)
            && (["sql", "plpgsql"].iter()).any(|l| s.language.eq_ignore_ascii_case(l))
        {
            if let Some(e) = nul_escape(body) {
                // a byte escape is worded with no position, as PG words it
                let at = matches!(e.kind, K::InvalidUnicodeEscapeValue(_)).then_some(e.pos);
                return Err(EngineError::Parse(spg_sql::parser::ParseError {
                    message: alloc::format!("{e}"),
                    token_pos: 0,
                    body_pos: at.and_then(|p| u32::try_from(p).ok()),
                }));
            }
        }
        // a PL/pgSQL body that does not parse is refused here, as PG does
        if let (false, FunctionBody::Raw(body)) = (off, &s.body)
            && s.language.eq_ignore_ascii_case("plpgsql")
        {
            spg_sql::parse_function_body(body).map_err(EngineError::Parse)?;
        }
        if off || !s.language.eq_ignore_ascii_case("sql") {
            return Ok(());
        }
        let FunctionBody::Raw(body) = &s.body else {
            return Ok(());
        };
        // as a call reads it: a SQL-standard body CREATE bound reads by no shadowed names
        let types = if s.body_form.is_standard() {
            Vec::new()
        } else {
            self.parse_types()
        };
        let stmts = spg_sql::parser::parse_stored_statements_reading(body, &types)
            .map_err(EngineError::Parse)?;
        for st in &stmts {
            let refused = self.refuse_duplicate_names_in_body(st);
            // a SQL-standard body stands in the statement's own text
            if s.body_form.is_standard() {
                refused?;
            } else {
                refused.map_err(|e| crate::implicit_alias::nested_write_in_text(e, body))?;
            }
        }
        self.refuse_missing_reg_literals(&stmts, body)?;
        // OUT parameters are the row its last statement answers
        let answers = |st: &Statement| match st {
            Statement::Select(_) => true,
            Statement::Insert(i) => i.returning.is_some(),
            Statement::Update(u) => u.returning.is_some(),
            Statement::Delete(d) => d.returning.is_some(),
            Statement::Merge(m) => m.returning.is_some(),
            _ => false,
        };
        if outs && !stmts.last().is_some_and(answers) {
            return Err(EngineError::Raised {
                sqlstate: alloc::borrow::Cow::Borrowed("42P13"),
                message: alloc::format!(
                    "return type mismatch in function declared to return record\nDETAIL:  \
                     Function's final statement must be SELECT or INSERT/UPDATE/DELETE/MERGE \
                     RETURNING.\nCONTEXT:  SQL function \"{}\"",
                    spg_sql::namespace::bare_of(&s.name)
                ),
            });
        }
        // Each argument as a typed NULL: its name (unless a column of the
        // statement's tables has it, which wins, as in PostgreSQL) and `$n`.
        let args = call_place::typed_nulls(s)?;
        let answering = stmts.last().is_some_and(answers);
        let count = stmts.len();
        let mut last_cols = None;
        // by position, as `bind_args` reads a `$n`
        let params: Vec<String> = s
            .args
            .iter()
            .map(|a| a.name.clone().unwrap_or_default())
            .collect();
        let routine = spg_sql::namespace::relname(&s.name);
        let own = self.reached_from_body(s, key);
        let made = own.filter(|_| s.returns != FunctionReturn::Procedure);
        let cat = self.active_catalog();
        for (i, mut stmt) in stmts.into_iter().enumerate() {
            let qualified = !crate::routine_qualified::lists(&mut stmt, routine);
            let fields =
                crate::routine_qualified::unqualify_parameters(&mut stmt, routine, &params);
            self.refuse_missing_fields(s, body, &fields)?;
            // a schema-written qualifier reads the item it names, as when the body runs
            crate::implicit_alias::bind_implicit_aliases(self.active_catalog(), false, &mut stmt);
            let scope = params::statement_columns(cat, &stmt);
            let doubted = core::cell::RefCell::new(Vec::new());
            let place = params::Place {
                args: &args,
                scope: &scope,
                sure: params::judged(s, &stmt),
                cat,
                doubted: &doubted,
            };
            let mut bind = |e: &mut Expr| {
                params::bind_args(e, &place)?;
                if let Some(name) = made {
                    keep_calls_of(e, name, cat);
                }
                Ok(())
            };
            let walked = match &mut stmt {
                Statement::Select(q) => crate::substitute::walk_select_exprs_mut(q, &mut bind),
                Statement::Insert(i) => crate::substitute::walk_insert_exprs_mut(i, &mut bind),
                Statement::Update(u) => crate::substitute::walk_update_exprs_mut(u, &mut bind),
                Statement::Delete(d) => crate::substitute::walk_delete_exprs_mut(d, &mut bind),
                // DDL and the rest are not analysed before they run.
                _ => continue,
            };
            walked?;
            let (_, cols) = (self.describe_prepared_checked(&stmt)).map_err(|err| {
                let err = own_calls::of_procedure(err, s, own, &stmt, cat);
                call_place::in_statement(err, s, i, &scope, &doubted.borrow(), qualified)
            })?;
            if i + 1 == count {
                last_cols = Some((cols, self.plainly_typed(&stmt)));
            }
        }
        self.sql_result_fits(s, answering, last_cols)
    }
}

/// A body's `RETURN NEXT`s as PG compiles them: only in a function that
/// returns a set, with no value when OUT parameters are the row and with
/// one otherwise.
fn return_next_fits(src: &str, set: bool, outs: bool) -> Result<(), EngineError> {
    let Some((at, then, value)) = returned_next(src) else {
        return Ok(());
    };
    let (message, at) = match value {
        _ if !set => ("cannot use RETURN NEXT in a non-SETOF function", at),
        true if outs => (
            "RETURN NEXT cannot have a parameter in function with OUT parameters",
            then,
        ),
        false if !outs => ("missing expression at or near \";\"", then),
        _ => return Ok(()),
    };
    Err(at_body(String::from(message), at))
}

/// The lexical error a string escape in `body` decoding to NUL draws, the
/// body lexed as a client's statement is; other lexical errors are the
/// body parser's to word.
fn nul_escape(body: &str) -> Option<spg_sql::lexer::LexError> {
    let e = spg_sql::lexer::tokenize(body).err()?;
    matches!(
        e.kind,
        K::InvalidByteSequence(_) | K::InvalidUnicodeEscapeValue(_)
    )
    .then_some(e)
}

/// Refused, as `raised(sqlstate, message)` words it, when a string escape
/// in the body of `def`, which this release stored, decodes to NUL: one
/// made with `check_function_bodies` off is refused when it runs, as
/// PostgreSQL 18.6 refuses it then. A body an older release stored keeps
/// its NUL.
pub(crate) fn nul_refused<E>(
    def: &FunctionDef,
    raised: impl FnOnce(Cow<'static, str>, String) -> E,
) -> Result<(), E> {
    let lexed = ["sql", "plpgsql"]
        .iter()
        .any(|l| def.language.eq_ignore_ascii_case(l));
    if def.older_release || !lexed || !def.body.contains('\\') {
        return Ok(());
    }
    let Some(e) = nul_verdict::nul_escape(&def.body) else {
        return Ok(());
    };
    let code = match e.kind {
        K::InvalidByteSequence(_) => "22021",
        _ => "42601",
    };
    Err(raised(Cow::Borrowed(code), alloc::format!("{e}")))
}

/// An error in a body's text at byte `at`, which the caret points to.
fn at_body(message: String, at: usize) -> EngineError {
    let body_pos = u32::try_from(at).ok();
    EngineError::Parse(spg_sql::parser::ParseError {
        message,
        token_pos: 0,
        body_pos,
    })
}

/// Where a PL/pgSQL body's first `RETURN` with a value has it: `RETURN
/// NULL` and `RETURN;` parse alike, and only the text tells them apart.
fn returned(src: &str) -> Option<usize> {
    let word = |t: &Token, w: &str| matches!(t, Token::Ident(s) if s.eq_ignore_ascii_case(w));
    let (tokens, offsets) = spg_sql::lexer::tokenize_with_offsets(src, Dialect::PG).ok()?;
    let i = tokens.windows(2).position(|p| {
        word(&p[0], "return")
            && p[1] != Token::Semicolon
            && !word(&p[1], "next")
            && !word(&p[1], "query")
    })?;
    offsets.get(i + 1).copied()
}

/// Where a body's first `RETURN NEXT` is, where what follows it is, and
/// whether that is a value rather than the `;`.
fn returned_next(src: &str) -> Option<(usize, usize, bool)> {
    let word = |t: &Token, w: &str| matches!(t, Token::Ident(s) if s.eq_ignore_ascii_case(w));
    let (tokens, offsets) = spg_sql::lexer::tokenize_with_offsets(src, Dialect::PG).ok()?;
    let i = tokens
        .windows(2)
        .position(|p| word(&p[0], "return") && word(&p[1], "next"))?;
    let value = tokens.get(i + 2) != Some(&Token::Semicolon);
    Some((*offsets.get(i)?, *offsets.get(i + 2)?, value))
}
