//! The character position PostgreSQL reports for an error: the token the
//! engine carried, or the name the message mentions, found in the text.

use super::engine_error_to_wire;
use spg_engine::EngineError;
use spg_engine::aggregate::is_aggregate_name;
use spg_sql::ast::{Expr, Statement};
use spg_sql::element_position::{Element, ungrouped_column_position};

mod aggregates;
#[cfg(test)]
mod call_tests;
mod collate_refusal;
mod conflict_target;
mod literals;
mod unlocated;
pub(super) use conflict_target::widen;
pub(super) use literals::raised_position;
use literals::{
    array_literal_holding, cast_elsewhere, cast_spellings, reg_cast_literal_position,
    reg_input_position, some_cast_elsewhere,
};
pub(super) use unlocated::unlocated;

const PG: spg_sql::lexer::Dialect = spg_sql::lexer::Dialect::PG;

/// The first call of `word` in `sql` that, as written, is refused with `said`.
fn written_call(sql: &str, word: &str, said: &str) -> Option<usize> {
    let refused =
        |x: &Expr| spg_engine::written_call_refusal(x).is_some_and(|r| format!("{r}") == said);
    spg_sql::element_position::call_position(sql, PG, word, &refused)
}

/// A refused call the engine named: found as written, else where the
/// engine counted it, else as its error alone.
fn located_call(sql: &str, at: &Element, word: &str, inner: &EngineError) -> Option<usize> {
    let EngineError::Eval(v) = inner else {
        return raw_error_position(inner, sql);
    };
    written_call(sql, word, &format!("{v}"))
        .or_else(|| spg_sql::element_position::element_position(sql, PG, at))
        .or_else(|| raw_error_position(inner, sql))
}

/// A call a routine's body check refused: read in the statement of the
/// body it is in, else where the engine counted it among that statement's
/// calls of the name. Nothing outside that statement is looked at.
fn body_call(sql: &str, at: &Element, inner: &EngineError) -> Option<usize> {
    let Element::BodyCall {
        word,
        statement,
        hidden,
        qualified,
        ..
    } = at
    else {
        return None;
    };
    let read = match (inner, spg_sql::parser::parse_statement(sql)) {
        (EngineError::Eval(v), Ok(Statement::CreateFunction(made))) => {
            let said = format!("{v}");
            let refused =
                |x: &Expr| spg_engine::refused_in_body(&made, hidden, *qualified, x, &said);
            spg_sql::element_position::body_call_position(sql, PG, word, *statement, &refused)
        }
        _ => None,
    };
    read.or_else(|| spg_sql::element_position::element_position(sql, PG, at))
}

/// The function `function f(...) does not exist` / `is not unique` names,
/// unquoted, as written (with its schema, if any).
fn called_function(msg: &str) -> Option<&str> {
    let rest = msg.strip_prefix("function ")?;
    if !(msg.contains("does not exist") || msg.contains("is not unique")) {
        return None;
    }
    Some(rest.split_once('(')?.0.trim())
}

/// Under the name of the function `written`, refused with `e`.
fn function_position(e: &EngineError, written: &str, sql: &str) -> Option<usize> {
    // under the schema written; `pg_catalog.extract` written `extract`
    let fname = written.rsplit('.').next().unwrap_or(written);
    // a refusal a row raised, at the call written that way
    if let EngineError::Eval(v) = e
        && let Some(p) = written_call(sql, fname, &format!("{v}"))
    {
        return Some(p);
    }
    spg_sql::parser::identifier_position(sql, PG, written)
        .or_else(|| spg_sql::element_position::word_position(sql, PG, fname))
        // AT TIME ZONE's call is under its AT
        .or_else(|| {
            (fname == "timezone")
                .then(|| spg_sql::parser::identifier_position(sql, PG, "at"))
                .flatten()
        })
}

pub(super) fn raw_error_position(e: &EngineError, sql: &str) -> Option<usize> {
    // An error that states its own code (RAISE, a setting's check) has no position in PG.
    if let EngineError::Raised { .. } = e {
        return None;
    }
    if let EngineError::Located { at, inner } = e {
        return match at {
            Element::Call { word, .. } => located_call(sql, at, word, inner),
            Element::BodyCall { .. } => body_call(sql, at, inner),
            _ => spg_sql::element_position::element_position(sql, PG, at),
        };
    }
    if let Some(site) = aggregates::misplaced_call(e) {
        return site.position(sql);
    }
    // in a PL/pgSQL body: its token in this statement plus the offset inside the body
    if let EngineError::Parse(pe) = e
        && let Some(body_off) = pe.body_pos
    {
        return super::missing::plpgsql_body_position(sql, pe.token_pos, body_off as usize);
    }
    // 9.0.0 — a name the engine could not resolve carries the token of the
    // reference that named it, so it gets a `Position`, as on PostgreSQL.
    let token = match e {
        EngineError::Parse(pe) if pe.message == spg_sql::element_position::NESTED_WRITE => {
            return spg_sql::element_position::modifying_with_position(sql, PG);
        }
        // a relation found missing where the statement holds no token for it (a DML target)
        EngineError::Parse(pe) if pe.token_pos == usize::MAX => {
            let name = (pe.message.strip_prefix("relation \""))
                .and_then(|m| m.strip_suffix("\" does not exist"))?;
            // a name written with its schema is pointed at by the schema
            if name.contains('.') {
                return spg_sql::parser::identifier_position(sql, PG, name);
            }
            return spg_sql::parser::relation_name_position(sql, PG, name);
        }
        EngineError::Parse(pe) => pe.token_pos,
        other => match other.error_token() {
            Some(t) => t,
            // a relation the engine could not find, located by its name
            None => {
                if let EngineError::Storage(spg_storage::StorageError::TableNotFound { name }) =
                    other
                {
                    return spg_sql::parser::relation_name_position(sql, PG, name);
                }
                // an allow-list of other messages naming what they could not
                // resolve, located by that name (a qualified one's qualifier)
                let (_, msg) = engine_error_to_wire(other);
                // `invalid input syntax for type T: "v"` points at the
                // LITERAL, not the call (`SELECT abs('x')`, PG 18.6).
                // an INITCOND is an attribute, not an expression: no caret
                let initcond = sql
                    .split_whitespace()
                    .take(4)
                    .any(|w| w.eq_ignore_ascii_case("aggregate"));
                // a JSON input error is under the literal that reads that way
                let bare_msg = crate::strip_internal_error_prefixes(&msg);
                if bare_msg == "number of array dimensions exceeds the maximum allowed (6)" {
                    let rejects =
                        |lit: &str| spg_engine::eval::dimension_input_error(lit) == Some(bare_msg);
                    return spg_sql::parser::string_literal_position_where(sql, PG, rejects);
                }
                if bare_msg.starts_with("invalid input syntax for type json")
                    || bare_msg.starts_with("unsupported Unicode escape sequence")
                {
                    let explains = |lit: &str| {
                        [true, false].into_iter().any(|jsonb| {
                            spg_engine::json_errors::explain(lit, jsonb).as_deref()
                                == Some(bare_msg)
                        })
                    };
                    return spg_sql::parser::string_literal_position_where(sql, PG, explains);
                }
                // hstore's message names no text: the first literal it is about
                if bare_msg.starts_with("syntax error in hstore") {
                    let same =
                        |s: &str| spg_engine::hstore_input_error(s).as_deref() == Some(bare_msg);
                    return spg_sql::parser::string_literal_position_where(sql, PG, same);
                }
                if spg_engine::eval::vector_text::sqlstate(bare_msg).is_some() {
                    return literals::vector_input_position(sql, bare_msg);
                }
                // misordered bounds sit under the range literal that has them
                if bare_msg == "range lower bound must be less than or equal to range upper bound" {
                    return literals::range_literal_holding(sql, None);
                }
                let input_type = bare_msg
                    .strip_prefix("invalid input syntax for type ")
                    .and_then(|r| r.split_once(':'))
                    .map(|(t, _)| t);
                if let Some(v) = crate::strip_internal_error_prefixes(&msg)
                    .strip_prefix("invalid input syntax for type ")
                    .filter(|_| !initcond)
                    .or_else(|| msg.strip_prefix("invalid input value for enum "))
                    .or_else(|| {
                        literals::LITERAL_REFUSALS
                            .iter()
                            .find_map(|p| bare_msg.strip_prefix(p))
                    })
                    .or_else(|| {
                        let out_of_range = |r: &&str| r.contains("\" is out of range for type ");
                        // `value "1e9" is out of …`, and a float's `"1e400" is out of …`
                        (bare_msg.strip_prefix("value ").or(Some(bare_msg))).filter(out_of_range)
                    })
                    // the text between its first quote and its last, which may hold quotes
                    .map(|rest| spg_engine::sqlstate::split_detail_and_hint(rest).0)
                    .and_then(|rest| rest.get(rest.find('"')? + 1..rest.rfind('"')?))
                {
                    // or an element of an array literal (`'{1,zzz}'`)
                    let Some(at) = (input_type.and_then(|t| literals::literal_cast_to(sql, v, t)))
                        .or_else(|| spg_sql::parser::string_literal_position(sql, PG, v))
                        .or_else(|| array_literal_holding(sql, v))
                    else {
                        // a bound of a range literal, which its range type reads
                        return literals::range_literal_holding(sql, Some(v));
                    };
                    // a literal read as another type converted later, at run
                    // time, where PostgreSQL has no position
                    return match input_type {
                        Some(t)
                            if cast_elsewhere(sql, at, t) || some_cast_elsewhere(sql, at, v, t) =>
                        {
                            None
                        }
                        _ => Some(at),
                    };
                }
                if let Some(zone) = literals::unrecognized_zone(bare_msg) {
                    return literals::zone_literal(sql, zone);
                }
                // A reg* literal that names no single object: the caret is
                // under the literal (`'abs'::regproc`, `'+'::regoper`).
                let reg_name = msg
                    .strip_prefix("more than one function named ")
                    .or_else(|| msg.strip_prefix("more than one operator named "))
                    .or_else(|| msg.strip_prefix("operator does not exist: "))
                    // a cast's literal; `to_regproc`'s argument has no caret
                    .or_else(|| {
                        msg.strip_prefix("cross-database references are not implemented: ")
                            .filter(|n| sql.contains(&format!("'{n}'::")))
                    })
                    .map(|n| n.trim_matches('"'));
                if let Some(pos) =
                    reg_name.and_then(|n| spg_sql::parser::string_literal_position(sql, PG, n))
                {
                    return Some(pos);
                }
                let bare = crate::strip_internal_error_prefixes(&msg);
                if bare == spg_sql::element_position::NESTED_WRITE {
                    return spg_sql::element_position::modifying_with_position(sql, PG);
                }
                // an operator no types match: at the operator
                if bare.starts_with("collations are not supported by type ") {
                    return collate_refusal::position(sql);
                }
                // an ORDER BY key's collation has no token: at the COLLATE naming it
                if let Some(name) = bare
                    .strip_prefix("collation \"")
                    .and_then(|r| r.strip_suffix("\" for encoding \"UTF8\" does not exist"))
                    && let Some(pos) = spg_sql::element_position::collate_naming(sql, PG, name)
                {
                    return Some(pos);
                }
                // `OPERATOR(s.===)` is named `s.===`
                if let Some(op) = bare
                    .strip_prefix("operator does not exist: ")
                    .or_else(|| bare.strip_prefix("operator is not unique: "))
                    .and_then(|r| r.lines().next())
                    .and_then(|r| {
                        r.split(' ')
                            .map(|w| w.rsplit('.').next().unwrap_or(w))
                            .find(|w| {
                                !w.is_empty() && w.chars().all(|c| "+-*/<>=~!@#%^&|`?".contains(c))
                            })
                    })
                {
                    // `x IN (…)` and `x IS DISTINCT FROM y` compare with an `=` nobody
                    // wrote: at the IN, at the IS
                    let unwritten = || {
                        let in_at = spg_sql::element_position::in_position(sql, PG);
                        in_at.or_else(|| spg_sql::element_position::word_position(sql, PG, "is"))
                    };
                    return spg_sql::element_position::operator_position(sql, PG, op)
                        .or_else(|| (op == "=").then(unwritten).flatten());
                }
                // a missing schema an operator is written with: at its OPERATOR
                if let Some(schema) = bare
                    .strip_prefix("schema \"")
                    .and_then(|r| r.strip_suffix("\" does not exist"))
                    && let Some(p) =
                        spg_sql::element_position::operator_schema_position(sql, PG, schema)
                {
                    return Some(p);
                }
                if bare == "cannot use subquery in DEFAULT expression" {
                    return spg_sql::element_position::subquery_position(sql);
                }
                // the schema a name is written with, or the literal naming it
                if let Some(schema) = bare.strip_prefix("permission denied for schema ") {
                    return spg_sql::parser::identifier_position(sql, PG, schema)
                        .or_else(|| spg_sql::element_position::literal_naming(sql, PG, schema));
                }
                // a row that cannot become a composite type: at the `::`
                if let Some(rest) = bare.strip_prefix("cannot cast type record to ") {
                    let ty = rest.split('\n').next().unwrap_or(rest);
                    let bare_ty = ty.rsplit('.').next().unwrap_or(ty).trim_matches('"');
                    return spg_sql::element_position::cast_position(sql, PG, bare_ty);
                }
                // any other cast with no conversion: at the `::` naming the target, or at `CAST`
                if let Some((_, to)) = bare
                    .strip_prefix("cannot cast type ")
                    .and_then(|r| r.rsplit_once(" to "))
                {
                    return cast_spellings(to)
                        .iter()
                        .find_map(|n| spg_sql::element_position::cast_position(sql, PG, n))
                        .or_else(|| spg_sql::element_position::cast_call_position(sql, PG));
                }
                let malformed = bare.ends_with("expected a left parenthesis")
                    || bare.ends_with("expected a right parenthesis")
                    || (bare.starts_with("type \"") && bare.ends_with("does not exist"));
                let quoted = msg.split('"').nth(1).unwrap_or("");
                if malformed && let Some(pos) = reg_cast_literal_position(sql, quoted) {
                    let named = spg_sql::parser::identifier_position(sql, PG, quoted);
                    return named.or(Some(pos));
                }
                if let Some(pos) = reg_input_position(sql, bare) {
                    return Some(pos);
                }
                if let Some(written) = called_function(&msg) {
                    return function_position(other, written, sql);
                }
                // a CALL that names no procedure: at the procedure's name (a
                // DROP, a utility statement, has no position)
                let call = spg_sql::tx_control::statement_text(sql)
                    .get(..4)
                    .is_some_and(|w| w.eq_ignore_ascii_case("call"));
                if call
                    && let Some(name) = bare
                        .strip_prefix("procedure ")
                        .filter(|r| r.contains(") does not exist"))
                        .or_else(|| bare.contains(") is not a procedure").then_some(bare))
                        .and_then(|r| r.split('(').next())
                {
                    let first = name.split('.').next().unwrap_or(name);
                    return spg_sql::parser::identifier_position(sql, PG, first);
                }
                if let Some(at) = super::field_position::message_position(sql, bare) {
                    return Some(at);
                }
                if bare.starts_with("RETURN cannot have a parameter in function ") {
                    return super::missing::void_return_position(sql);
                }
                if let Some(n) = bare.strip_prefix("ORDER BY position ") {
                    let n = n.strip_suffix(" is not in select list")?.parse().ok()?;
                    return super::missing::order_position(sql, n);
                }
                let positioned = msg.contains("does not exist")
                    || msg.contains("is ambiguous")
                    || msg.contains("missing FROM-clause entry")
                    || msg.contains("invalid reference to FROM-clause entry")
                    || msg.contains("clause not found in FROM clause")
                    || msg.contains("must appear in the GROUP BY clause")
                    || bare.starts_with("collation attribute \"");
                if !positioned {
                    return None;
                }
                let quoted = msg.split('"').nth(1)?;
                let at = msg
                    .contains("must appear in the GROUP BY clause")
                    .then(|| ungrouped_column_position(sql, PG, quoted, is_aggregate_name))
                    .flatten()
                    .or_else(|| super::field_position::qualifier_position(sql, quoted, &msg))
                    .or_else(|| spg_sql::parser::identifier_position(sql, PG, quoted))?;
                // a name a COLLATE clause gives is pointed at the COLLATE
                let before: String = sql.chars().take(at - 1).collect();
                // `public.u.*` is pointed at where the qualified name starts
                if let Some(head) = before.strip_suffix('.')
                    && msg.contains("FROM-clause entry")
                {
                    let schema = head
                        .chars()
                        .rev()
                        .take_while(|c| c.is_alphanumeric() || *c == '_');
                    return Some(at - 1 - schema.count());
                }
                let lead = before.trim_end().to_ascii_lowercase();
                if lead.ends_with("collate") {
                    return Some(lead.len() - "collate".len() + 1);
                }
                return Some(at);
            }
        },
    };
    spg_sql::parser::syntax_error_position(sql, PG, token)
}
