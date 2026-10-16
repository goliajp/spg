//! The character position PostgreSQL reports for an error: the token the
//! engine carried, or the name the message mentions, found in the text.

use super::engine_error_to_wire;
use spg_engine::EngineError;

mod literals;
use literals::{cast_elsewhere, cast_spellings, reg_cast_literal_position};

pub(super) fn raw_error_position(e: &EngineError, sql: &str) -> Option<usize> {
    // An error that states its own code (RAISE, a setting's check) carries
    // no position in PostgreSQL.
    if let EngineError::Raised { .. } = e {
        return None;
    }
    if let EngineError::Located { at, .. } = e {
        return spg_sql::element_position::element_position(sql, spg_sql::lexer::Dialect::PG, at);
    }
    // 9.0.0 (N17) — an error from inside a PL/pgSQL body. `token_pos` is
    // the body TOKEN in this statement and `body_pos` the byte offset
    // inside the body, so the caret lands where PostgreSQL's does:
    // measured on 18.6, `DO $$ … END LOOP zz; END $$` draws
    // `LINE 4:   END LOOP zz;` under the `zz`.
    if let EngineError::Parse(pe) = e
        && let Some(body_off) = pe.body_pos
    {
        return super::missing::plpgsql_body_position(sql, pe.token_pos, body_off as usize);
    }
    // 9.0.0 — a name the engine could not resolve carries the token of the
    // reference that named it, so it gets a `Position`, as on PostgreSQL.
    let token = match e {
        EngineError::Parse(pe) => pe.token_pos,
        other => match other.error_token() {
            Some(t) => t,
            // A relation the engine could not find: the error is raised
            // from a hundred places, none of which holds the statement, so
            // the name is read back out of the message and located in the
            // text (`relation_name_position`).
            None => {
                if let EngineError::Storage(spg_storage::StorageError::TableNotFound { name }) =
                    other
                {
                    return spg_sql::parser::relation_name_position(
                        sql,
                        spg_sql::lexer::Dialect::PG,
                        name,
                    );
                }
                // Anything else that NAMES what it could not resolve:
                // `column reference "id" is ambiguous`, `missing
                // FROM-clause entry for table "x"`, `column "t.c" must
                // appear in the GROUP BY clause`. The engine raises these
                // from places that do not hold the reference, so the name
                // is read out of the message and located in the text. A
                // qualified name points at its qualifier, which is where
                // PostgreSQL's caret sits too (measured on 18.6).
                //
                // 9.0.0 — an ALLOW-LIST, not every message with a quoted
                // word in it. Locating any quoted identifier drew a caret
                // PostgreSQL does not draw: measured on 18.6,
                // `cannot insert a non-DEFAULT value into column "id"` and
                // `column "a" of relation "t" is not an identity column`
                // carry no position at all, and SPG pointed at the column
                // in both. A deny-list would give every message added
                // later a caret by default; this way a new message has to
                // ask for one.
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
                if bare_msg.starts_with("invalid input syntax for type json")
                    || bare_msg.starts_with("unsupported Unicode escape sequence")
                {
                    let explains = |lit: &str| {
                        [true, false].into_iter().any(|jsonb| {
                            spg_engine::json_errors::explain(lit, jsonb).as_deref()
                                == Some(bare_msg)
                        })
                    };
                    return spg_sql::parser::string_literal_position_where(
                        sql,
                        spg_sql::lexer::Dialect::PG,
                        explains,
                    );
                }
                // hstore's message names no text: the first literal it is about
                if bare_msg.starts_with("syntax error in hstore") {
                    let pg = spg_sql::lexer::Dialect::PG;
                    let same =
                        |s: &str| spg_engine::hstore_input_error(s).as_deref() == Some(bare_msg);
                    return spg_sql::parser::string_literal_position_where(sql, pg, same);
                }
                let input_type = bare_msg
                    .strip_prefix("invalid input syntax for type ")
                    .and_then(|r| r.split_once(':'))
                    .map(|(t, _)| t);
                if let Some(v) = crate::strip_internal_error_prefixes(&msg)
                    .strip_prefix("invalid input syntax for type ")
                    .filter(|_| !initcond)
                    .or_else(|| msg.strip_prefix("invalid input value for enum "))
                    .or_else(|| bare_msg.strip_prefix("malformed array literal: "))
                    .or_else(|| bare_msg.strip_prefix("date/time field value out of range: "))
                    .or_else(|| {
                        let out_of_range = |r: &&str| r.contains("\" is out of range for type ");
                        bare_msg.strip_prefix("value ").filter(out_of_range)
                    })
                    .and_then(|rest| rest.split('"').nth(1))
                {
                    let at = spg_sql::parser::string_literal_position(
                        sql,
                        spg_sql::lexer::Dialect::PG,
                        v,
                    )?;
                    // a literal read as another type converted later, at run
                    // time, where PostgreSQL has no position
                    return match input_type {
                        Some(t) if cast_elsewhere(sql, at, t) => None,
                        _ => Some(at),
                    };
                }
                // A reg* literal that names no single object: the caret is
                // under the literal (`'abs'::regproc`, `'+'::regoper`).
                let reg_name = msg
                    .strip_prefix("more than one function named ")
                    .or_else(|| msg.strip_prefix("more than one operator named "))
                    .or_else(|| msg.strip_prefix("operator does not exist: "))
                    .map(|n| n.trim_matches('"'));
                if let Some(pos) = reg_name.and_then(|n| {
                    spg_sql::parser::string_literal_position(sql, spg_sql::lexer::Dialect::PG, n)
                }) {
                    return Some(pos);
                }
                // A malformed reg* literal: the caret is under the literal.
                let bare = crate::strip_internal_error_prefixes(&msg);
                // an aggregate grouped by: at the aggregate call
                if bare == "aggregate functions are not allowed in GROUP BY" {
                    return spg_sql::element_position::call_position_preferring_group_by(
                        sql,
                        spg_sql::lexer::Dialect::PG,
                        spg_engine::aggregate::is_aggregate_name,
                    );
                }
                // an aggregate or a window function filtered on: at the call
                let clause = bare
                    .strip_prefix("aggregate functions are not allowed in ")
                    .or_else(|| bare.strip_prefix("window functions are not allowed in "))
                    .filter(|c| matches!(*c, "WHERE" | "HAVING"));
                if let Some(clause) = clause {
                    const WINDOW: [&str; 11] = [
                        "row_number",
                        "rank",
                        "dense_rank",
                        "percent_rank",
                        "cume_dist",
                        "ntile",
                        "lag",
                        "lead",
                        "first_value",
                        "last_value",
                        "nth_value",
                    ];
                    return spg_sql::element_position::call_position_after(
                        sql,
                        spg_sql::lexer::Dialect::PG,
                        |t| match clause {
                            "WHERE" => matches!(t, spg_sql::lexer::Token::Where),
                            _ => matches!(t, spg_sql::lexer::Token::Having),
                        },
                        |n| {
                            spg_engine::aggregate::is_aggregate_name(n)
                                || WINDOW.iter().any(|w| n.eq_ignore_ascii_case(w))
                        },
                    );
                }
                // an operator no types match: at the operator
                if bare.starts_with("collations are not supported by type ") {
                    let pg = spg_sql::lexer::Dialect::PG;
                    return spg_sql::element_position::word_position(sql, pg, "collate");
                }
                if let Some(op) = bare
                    .strip_prefix("operator does not exist: ")
                    .or_else(|| bare.strip_prefix("operator is not unique: "))
                    .and_then(|r| r.lines().next())
                    .and_then(|r| {
                        r.split(' ').find(|w| {
                            !w.is_empty() && w.chars().all(|c| "+-*/<>=~!@#%^&|`?".contains(c))
                        })
                    })
                {
                    let pg = spg_sql::lexer::Dialect::PG;
                    return spg_sql::element_position::operator_position(sql, pg, op);
                }
                // the schema a name is written with, or the literal naming it
                if let Some(schema) = bare.strip_prefix("permission denied for schema ") {
                    let pg = spg_sql::lexer::Dialect::PG;
                    return spg_sql::parser::identifier_position(sql, pg, schema)
                        .or_else(|| spg_sql::element_position::literal_naming(sql, pg, schema));
                }
                // a row that cannot become a composite type: at the `::`
                if let Some(rest) = bare.strip_prefix("cannot cast type record to ") {
                    let ty = rest.split('\n').next().unwrap_or(rest);
                    let bare_ty = ty.rsplit('.').next().unwrap_or(ty).trim_matches('"');
                    let pg = spg_sql::lexer::Dialect::PG;
                    return spg_sql::element_position::cast_position(sql, pg, bare_ty);
                }
                // any other cast with no conversion: at the `::` naming the
                // target, or at `CAST`
                if let Some((_, to)) = bare
                    .strip_prefix("cannot cast type ")
                    .and_then(|r| r.rsplit_once(" to "))
                {
                    let pg = spg_sql::lexer::Dialect::PG;
                    return cast_spellings(to)
                        .iter()
                        .find_map(|n| spg_sql::element_position::cast_position(sql, pg, n))
                        .or_else(|| spg_sql::element_position::cast_call_position(sql, pg));
                }
                let malformed = bare.ends_with("expected a left parenthesis")
                    || bare.ends_with("expected a right parenthesis")
                    || (bare.starts_with("type \"") && bare.ends_with("does not exist"));
                let quoted = msg.split('"').nth(1).unwrap_or("");
                if malformed && let Some(pos) = reg_cast_literal_position(sql, quoted) {
                    let named = spg_sql::parser::identifier_position(
                        sql,
                        spg_sql::lexer::Dialect::PG,
                        quoted,
                    );
                    return named.or(Some(pos));
                }
                // 9.0.0 — `function f(...) does not exist` and
                // `function f(...) is not unique` point at the NAME, which
                // the message carries unquoted. Measured: `SELECT upper(1)`
                // and `SELECT unnest('x')` both draw their caret under the
                // function name.
                if let Some(rest) = msg.strip_prefix("function ")
                    && (msg.contains("does not exist") || msg.contains("is not unique"))
                    && let Some((fname, _)) = rest.split_once('(')
                {
                    // `pg_catalog.extract` is written `extract`
                    let fname = fname.trim().rsplit('.').next().unwrap_or(fname);
                    let pg = spg_sql::lexer::Dialect::PG;
                    return spg_sql::parser::identifier_position(sql, pg, fname)
                        .or_else(|| spg_sql::element_position::word_position(sql, pg, fname));
                }
                // a CALL that names no procedure: at the procedure's name (a
                // DROP, a utility statement, has no position)
                let call = sql
                    .trim_start()
                    .get(..4)
                    .is_some_and(|w| w.eq_ignore_ascii_case("call"));
                if call
                    && let Some(name) = bare
                        .strip_prefix("procedure ")
                        .filter(|r| r.contains(") does not exist"))
                        .or_else(|| bare.contains(") is not a procedure").then_some(bare))
                        .and_then(|r| r.split('(').next())
                {
                    let pg = spg_sql::lexer::Dialect::PG;
                    let first = name.split('.').next().unwrap_or(name);
                    return spg_sql::parser::identifier_position(sql, pg, first);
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
                    || msg.contains("clause not found in FROM clause")
                    || msg.contains("must appear in the GROUP BY clause")
                    || bare.starts_with("collation attribute \"");
                if !positioned {
                    return None;
                }
                let quoted = msg.split('"').nth(1)?;
                let at =
                    spg_sql::parser::identifier_position(sql, spg_sql::lexer::Dialect::PG, quoted)?;
                // a name a COLLATE clause gives is pointed at the COLLATE
                let before: String = sql.chars().take(at - 1).collect();
                let lead = before.trim_end().to_ascii_lowercase();
                if lead.ends_with("collate") {
                    return Some(lead.len() - "collate".len() + 1);
                }
                return Some(at);
            }
        },
    };
    spg_sql::parser::syntax_error_position(sql, spg_sql::lexer::Dialect::PG, token)
}
