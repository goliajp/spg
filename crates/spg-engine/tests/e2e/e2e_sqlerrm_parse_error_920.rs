//! 9.2.0 — an error the parser raises reaches a PL/pgSQL handler with
//! PostgreSQL's words alone: SQLERRM and GET STACKED DIAGNOSTICS
//! MESSAGE_TEXT carry no `parse: ` of SPG's own. Expected text is
//! PostgreSQL 18.6's output.

use spg_engine::Engine;
use spg_engine::error_fields::WireError;

use crate::e2e_fk_internal_triggers_920::run;

fn engine() -> Engine {
    let mut e = Engine::new();
    for sql in ["create table t(a int)", "create table msg(m text)"] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    e
}

fn caught(body: &str) -> String {
    let mut e = engine();
    let sql = format!("do $$ declare m text; begin begin {body}; end; end $$");
    assert_eq!(run(&mut e, &sql), "", "{sql}");
    run(&mut e, "select m from msg")
}

#[test]
fn sqlerrm_of_a_duplicate_alias_is_pg_text() {
    assert_eq!(
        caught(
            "perform 1 from t, t; exception when duplicate_alias then \
             insert into msg values (sqlerrm)"
        ),
        "table name \"t\" specified more than once"
    );
}

#[test]
fn message_text_of_a_duplicate_alias_is_pg_text() {
    assert_eq!(
        caught(
            "perform 1 from t, t; exception when duplicate_alias then \
             get stacked diagnostics m = message_text; insert into msg values (m)"
        ),
        "table name \"t\" specified more than once"
    );
}

#[test]
fn sqlerrm_of_an_executed_syntax_error_is_pg_text() {
    assert_eq!(
        caught(
            "execute 'selec 1'; exception when syntax_error then \
             insert into msg values (sqlerrm)"
        ),
        "syntax error at or near \"selec\""
    );
}

#[test]
fn message_text_of_an_executed_syntax_error_is_pg_text() {
    assert_eq!(
        caught(
            "execute 'selec 1'; exception when syntax_error then \
             get stacked diagnostics m = message_text; insert into msg values (m)"
        ),
        "syntax error at or near \"selec\""
    );
}

fn caught_from_a_function(handler: &str) -> String {
    let mut e = engine();
    for sql in [
        "set check_function_bodies = off",
        "create function f() returns int language sql as 'select 1 from t, t'",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    let sql = format!(
        "do $$ declare m text; begin begin perform f(); \
         exception when duplicate_alias then {handler}; end; end $$"
    );
    assert_eq!(run(&mut e, &sql), "", "{sql}");
    run(&mut e, "select m from msg")
}

#[test]
fn sqlerrm_of_a_duplicate_alias_in_a_called_function_is_pg_text() {
    assert_eq!(
        caught_from_a_function("insert into msg values (sqlerrm)"),
        "table name \"t\" specified more than once"
    );
}

#[test]
fn message_text_of_a_duplicate_alias_in_a_called_function_is_pg_text() {
    assert_eq!(
        caught_from_a_function(
            "get stacked diagnostics m = message_text; insert into msg values (m)"
        ),
        "table name \"t\" specified more than once"
    );
}

#[test]
fn sqlerrm_of_a_missing_relation_is_unchanged() {
    assert_eq!(
        caught(
            "perform 1 from nosuch; exception when others then \
             insert into msg values (sqlerrm)"
        ),
        "relation \"nosuch\" does not exist"
    );
}

#[test]
fn a_raised_message_that_starts_with_parse_keeps_it() {
    assert_eq!(
        caught(
            "raise exception 'parse: mine'; exception when others then \
             insert into msg values (sqlerrm)"
        ),
        "parse: mine"
    );
}

#[test]
fn uncaught_parse_errors_reach_the_client_as_pg_text() {
    for (body, code, message) in [
        (
            "perform 1 from t, t",
            "42712",
            "table name \"t\" specified more than once",
        ),
        (
            "execute 'selec 1'",
            "42601",
            "syntax error at or near \"selec\"",
        ),
    ] {
        let mut e = engine();
        let err = e
            .execute(&format!("do $$ begin {body}; end $$"))
            .expect_err(body);
        let wire = WireError::of(&err);
        assert_eq!(
            (wire.sqlstate.as_str(), wire.message.as_str()),
            (code, message),
            "{body}"
        );
    }
}
