//! 9.2.0 — a trigger never runs an overload of its function. SPG
//! kept the name alone and ran the overload whose key sorts first: with a
//! function `tf("!T")` beside the trigger function `tf()`, every kind of
//! trigger ran `tf("!T")`. Expected answers are PostgreSQL 18.6's.

use spg_engine::Engine;
use spg_storage::TriggerDef;

use crate::e2e_duplicate_table_name_920::{answer, run_cases};
use crate::e2e_mysql_index_if_not_exists_920 as my;

fn run(e: &mut Engine, sqls: &[&str]) {
    for sql in sqls {
        let got = answer(e, sql);
        assert!(!got.starts_with("ERROR"), "{sql}: {got}");
    }
}

/// What depends on the function, an overload that sorts ahead beside it.
const DEPENDS: &str = r#"
create schema app	
create table public.log (n serial, kind text)	
create type public."!T" as enum ('a')	
create table app.c1 (id int)	
create function app.cf() returns trigger language plpgsql as $$ begin insert into public.log(kind) values ('right'); return NULL; end $$	
create function app.cf(public."!T") returns int language plpgsql as $$ begin insert into public.log(kind) values ('OVERLOAD'); return 1; end $$	
create trigger x after insert on app.c1 for each row execute function app.cf()	
select tgfoid::regprocedure from pg_trigger where tgrelid = 'app.c1'::regclass	app.cf()
drop function app.cf()	ERROR: 2BP01: cannot drop function app.cf() because other objects depend on it
drop function app.cf	ERROR: 42725: function name "app.cf" is not unique
select count(*) from pg_proc where proname = 'cf' and pronargs = 0	1
alter function app.cf() rename to cg	
insert into app.c1 values (1)	
select pg_get_triggerdef(oid) from pg_trigger where tgrelid = 'app.c1'::regclass	CREATE TRIGGER x AFTER INSERT ON app.c1 FOR EACH ROW EXECUTE FUNCTION app.cg()
alter function app.cg() rename to cf	
alter function app.cf(public."!T") rename to ch	
insert into app.c1 values (2)	
select pg_get_triggerdef(oid) from pg_trigger where tgrelid = 'app.c1'::regclass	CREATE TRIGGER x AFTER INSERT ON app.c1 FOR EACH ROW EXECUTE FUNCTION app.cf()
alter function app.ch(public."!T") rename to cf	
drop function app.cf(public."!T")	
insert into app.c1 values (3)	
select kind from public.log order by n	right\nright\nright
create function app.cf(public."!T") returns int language plpgsql as $$ begin insert into public.log(kind) values ('OVERLOAD'); return 1; end $$	
drop function app.cf() cascade	
select count(*) from pg_trigger where tgrelid = 'app.c1'::regclass	0
select count(*) from pg_proc where proname = 'cf'	1
"#;

/// What `CREATE TRIGGER` binds a name to, and what it refuses.
const CREATED: &str = r#"
create schema app	
create table public.log (n serial, kind text)	
create type public."!T" as enum ('a')	
create schema a	
create schema b	
create function a.pf(int) returns int language plpgsql as $$ begin insert into public.log(kind) values ('OVERLOAD in a'); return 1; end $$	
create function b.pf() returns trigger language plpgsql as $$ begin insert into public.log(kind) values ('right b.pf'); return NULL; end $$	
create table app.p1 (id int)	
set search_path = a, b, public	
create trigger x after insert on app.p1 for each row execute function pf()	
select tgfoid::regprocedure, pg_get_triggerdef(oid) from pg_trigger where tgrelid = 'app.p1'::regclass	pf()|CREATE TRIGGER x AFTER INSERT ON app.p1 FOR EACH ROW EXECUTE FUNCTION pf()
reset search_path	
insert into app.p1 values (1)	
select tgfoid::regprocedure, pg_get_triggerdef(oid) from pg_trigger where tgrelid = 'app.p1'::regclass	b.pf()|CREATE TRIGGER x AFTER INSERT ON app.p1 FOR EACH ROW EXECUTE FUNCTION b.pf()
create function app.only_int(int) returns int language plpgsql as $$ begin insert into public.log(kind) values ('OVERLOAD'); return 1; end $$	
create function app.notrig() returns int language sql as 'select 1'	
create trigger y after insert on app.p1 for each row execute function app.only_int()	ERROR: 42883: function app.only_int() does not exist
create trigger y2 after insert on app.p1 for each row execute function app.notrig()	ERROR: 42P17: function app.notrig must return type trigger
create trigger y3 after insert on app.p1 for each row execute function app.nosuch()	ERROR: 42883: function app.nosuch() does not exist
select count(*) from pg_trigger where tgrelid = 'app.p1'::regclass	1
select kind from public.log order by n	right b.pf
"#;

/// The function in a schema of its own, the table outside it.
const SCHEMA_DROPPED: &str = r#"
create schema app	
create table public.log (n serial, kind text)	
create type public."!T" as enum ('a')	
create schema fs	
create table app.o (id int)	
create function fs.sf() returns trigger language plpgsql as $$ begin insert into public.log(kind) values ('right'); return NULL; end $$	
create function fs.sf(public."!T") returns int language plpgsql as $$ begin insert into public.log(kind) values ('OVERLOAD'); return 1; end $$	
create trigger x after insert on app.o for each row execute function fs.sf()	
drop schema fs	ERROR: 2BP01: cannot drop schema fs because other objects depend on it
drop schema fs restrict	ERROR: 2BP01: cannot drop schema fs because other objects depend on it
select count(*) from pg_trigger where tgrelid = 'app.o'::regclass	1
insert into app.o values (1)	
drop schema fs cascade	
select count(*) from pg_trigger where tgrelid = 'app.o'::regclass	0
insert into app.o values (2)	
select kind from public.log order by n	right
"#;

/// The function goes with its schema; the name left behind is another one.
const SCHEMA_RENAMED: &str = r#"
create schema app	
create table public.log (n serial, kind text)	
create type public."!T" as enum ('a')	
create schema two	
create table app.r (id int)	
create function two.rf() returns trigger language plpgsql as $$ begin insert into public.log(kind) values ('right'); return NULL; end $$	
create function two.rf(public."!T") returns int language plpgsql as $$ begin insert into public.log(kind) values ('OVERLOAD'); return 1; end $$	
create trigger x after insert on app.r for each row execute function two.rf()	
alter schema two rename to three	
create schema two	
create function two.rf() returns trigger language plpgsql as $$ begin insert into public.log(kind) values ('NAMESAKE'); return NULL; end $$	
insert into app.r values (1)	
select tgfoid::regprocedure from pg_trigger where tgrelid = 'app.r'::regclass	three.rf()
select kind from public.log order by n	right
"#;

/// An INSTEAD OF trigger, its function overloaded.
const INSTEAD_OF: &str = r#"
create schema app	
create table public.log (n serial, kind text)	
create type public."!T" as enum ('a')	
create table app.b (id int)	
create view app.v as select id from app.b	
create function app.vf() returns trigger language plpgsql as $$ begin insert into public.log(kind) values ('right'); return new; end $$	
create function app.vf(public."!T") returns int language plpgsql as $$ begin insert into public.log(kind) values ('OVERLOAD'); return 1; end $$	
create trigger io instead of insert on app.v for each row execute function app.vf()	
insert into app.v values (1)	
select kind from public.log order by n	right
"#;

/// Tables, a log, and the types the overloads take.
const SETUP: &[&str] = &[
    "create schema app",
    "create table public.log (kind text, who text)",
    "create type public.\"$t\" as enum ('a')",
    "create type public.\"!T\" as enum ('a')",
    "create table app.t1 (id int)",
    "create table app.t2 (id int)",
    "create table app.t3 (id int)",
    "create table app.t4 (id int)",
    "create table app.t5 (id int)",
];

const RIGHT: &str = "create function app.tf() returns trigger language plpgsql as $$ begin \
     insert into public.log values ('right function', tg_name); \
     if tg_level = 'ROW' and tg_when = 'BEFORE' then return new; end if; return null; end $$";

/// A trigger of each kind, on a table of its own.
const TRIGGERS: &[&str] = &[
    "create trigger row_with_table after insert on app.t1 referencing new table as nt \
     for each row execute function app.tf()",
    "create trigger statement_with_table after insert on app.t2 referencing new table as nt \
     for each statement execute function app.tf()",
    "create trigger after_row after insert on app.t3 for each row execute function app.tf()",
    "create trigger before_row before insert on app.t4 for each row execute function app.tf()",
    "create trigger before_statement before insert on app.t5 \
     for each statement execute function app.tf()",
];

fn overload(e: &mut Engine) {
    for args in [
        "a int",
        "a text",
        "a public.\"$t\"",
        "a public.\"!T\"",
        "a \"char\"",
        "variadic a int[]",
    ] {
        let sql = format!(
            "create function app.tf({args}) returns int language plpgsql as $$ begin \
             insert into public.log values ('OVERLOAD', 'x'); return null; end $$"
        );
        run(e, &[&sql]);
    }
}

fn each_kind_runs_the_right_function(e: &mut Engine) {
    for n in 1..=5 {
        run(e, &[&format!("insert into app.t{n} values (1)")]);
    }
    assert_eq!(
        answer(e, "select who, kind from public.log order by who, kind"),
        "after_row|right function\\nbefore_row|right function\\n\
         before_statement|right function\\nrow_with_table|right function\\n\
         statement_with_table|right function"
    );
}

#[test]
fn overloads_made_first() {
    let mut e = Engine::new();
    run(&mut e, SETUP);
    overload(&mut e);
    run(&mut e, &[RIGHT]);
    run(&mut e, TRIGGERS);
    each_kind_runs_the_right_function(&mut e);
}

#[test]
fn overloads_made_after_the_function() {
    let mut e = Engine::new();
    run(&mut e, SETUP);
    run(&mut e, &[RIGHT]);
    overload(&mut e);
    run(&mut e, TRIGGERS);
    each_kind_runs_the_right_function(&mut e);
}

#[test]
fn overloads_made_after_the_triggers() {
    let mut e = Engine::new();
    run(&mut e, SETUP);
    run(&mut e, &[RIGHT]);
    run(&mut e, TRIGGERS);
    overload(&mut e);
    each_kind_runs_the_right_function(&mut e);
}

#[test]
fn the_function_and_not_its_overload_is_depended_on() {
    run_cases(DEPENDS, answer);
}

#[test]
fn create_trigger_binds_the_function_without_arguments() {
    run_cases(CREATED, answer);
}

#[test]
fn a_schema_with_the_function_takes_the_trigger_along() {
    run_cases(SCHEMA_DROPPED, answer);
}

#[test]
fn the_refused_drop_of_a_schema_names_the_function_the_trigger_runs() {
    let mut e = Engine::new();
    for line in SCHEMA_DROPPED.lines().skip(1).take(8) {
        run(&mut e, &[line.trim_end()]);
    }
    let err = e.execute("drop schema fs").unwrap_err().to_string();
    let line = "trigger x on table app.o depends on function fs.sf()";
    assert!(err.lines().any(|l| l == line), "{err}");
}

#[test]
fn a_renamed_schema_keeps_the_trigger_on_its_function() {
    run_cases(SCHEMA_RENAMED, answer);
}

#[test]
fn an_instead_of_trigger_runs_its_own_function() {
    run_cases(INSTEAD_OF, answer);
}

#[test]
fn a_mysql_trigger_runs_its_own_body() {
    let mut e = my::mysql();
    my::run(
        &mut e,
        &["create table t (id int primary key, b varchar(20))"],
    );
    my::run_pg(
        &mut e,
        &[
            "create function mt() returns trigger language plpgsql as $$ begin \
             new.b := 'FUNCTION'; return new; end $$",
            "create function mt(a int) returns int language plpgsql as $$ begin return 1; end $$",
        ],
    );
    my::run(
        &mut e,
        &[
            "create trigger mt before insert on t for each row set new.b = 'right'",
            "insert into t (id) values (1)",
        ],
    );
    assert_eq!(my::rows(&mut e, "select b from t"), ["right"]);
}

/// A trigger on `app.only_int()`, where only `app.only_int(int)` exists: a
/// directory an earlier build wrote can hold one.
fn without_its_function(timing: &str, level: &str, new_table: &str, when: &str) -> Engine {
    let mut e = Engine::new();
    run(
        &mut e,
        &[
            "create schema app",
            "create table public.log (kind text)",
            "create table app.t (id int)",
            "create function app.only_int(int) returns int language plpgsql as $$ begin \
             insert into public.log values ('OVERLOAD'); return null; end $$",
        ],
    );
    let mut cat = e.catalog().clone();
    let table = cat.stored_relation_key("app\0t");
    let def = TriggerDef {
        name: "x".into(),
        table,
        timing: timing.into(),
        events: vec!["INSERT".into()],
        for_each: level.into(),
        function: "app\0only_int".into(),
        update_columns: Vec::new(),
        enabled: b'O',
        when_condition: when.into(),
        old_table: String::new(),
        new_table: new_table.into(),
        mysql: None,
    };
    cat.create_trigger(def, false).unwrap();
    Engine::restore(cat)
}

fn fails_when_it_fires(timing: &str, level: &str, new_table: &str) {
    let mut e = without_its_function(timing, level, new_table, "");
    assert_eq!(answer(&mut e, "select tgfoid from pg_trigger"), "0");
    let refused = answer(&mut e, "insert into app.t values (1)");
    assert_eq!(
        refused.lines().next(),
        Some("ERROR: 42883: function app.only_int() does not exist")
    );
    assert_eq!(answer(&mut e, "select count(*) from app.t"), "0");
    assert_eq!(answer(&mut e, "select count(*) from public.log"), "0");
}

#[test]
fn a_row_trigger_without_its_function_fails() {
    fails_when_it_fires("AFTER", "ROW", "");
}

#[test]
fn a_before_statement_trigger_without_its_function_fails() {
    fails_when_it_fires("BEFORE", "STATEMENT", "");
}

#[test]
fn a_after_statement_trigger_without_its_function_fails() {
    fails_when_it_fires("AFTER", "STATEMENT", "");
}

#[test]
fn a_row_with_table_trigger_without_its_function_fails() {
    fails_when_it_fires("AFTER", "ROW", "nt");
}

#[test]
fn a_statement_with_table_trigger_without_its_function_fails() {
    fails_when_it_fires("AFTER", "STATEMENT", "nt");
}

fn quiet_when_it_does_not_fire(timing: &str, level: &str, new_table: &str) {
    let mut e = without_its_function(timing, level, new_table, "false");
    run(&mut e, &["insert into app.t values (1)"]);
    assert_eq!(answer(&mut e, "select count(*) from app.t"), "1");
}

#[test]
fn a_row_trigger_without_its_function_that_does_not_fire_does_not_fail() {
    quiet_when_it_does_not_fire("AFTER", "ROW", "");
}

#[test]
fn a_statement_trigger_without_its_function_that_does_not_fire_does_not_fail() {
    quiet_when_it_does_not_fire("BEFORE", "STATEMENT", "");
}

#[test]
fn a_row_with_table_trigger_without_its_function_that_does_not_fire_does_not_fail() {
    quiet_when_it_does_not_fire("AFTER", "ROW", "nt");
}

/// The function of an event trigger renamed, moved and its schema renamed,
/// another one made each time under the name it had.
const EVENT_TRIGGER: &str = r#"
create table lg (n serial, k text)	
create schema app	
create schema app2	
create function app.ef() returns event_trigger language plpgsql as $$ begin insert into public.lg(k) values ('right'); end $$	
create event trigger e on sql_drop execute function app.ef()	
alter function app.ef() rename to eg	
select evtfoid::regprocedure from pg_event_trigger	app.eg()
create function app.ef() returns event_trigger language plpgsql as $$ begin insert into public.lg(k) values ('WRONG'); end $$	
create table d1 (a int)	
drop table d1	
alter function app.eg() set schema app2	
create function app.eg() returns event_trigger language plpgsql as $$ begin insert into public.lg(k) values ('WRONG'); end $$	
create table d1 (a int)	
drop table d1	
select evtfoid::regprocedure from pg_event_trigger	app2.eg()
alter schema app2 rename to app3	
create schema app2	
create function app2.eg() returns event_trigger language plpgsql as $$ begin insert into public.lg(k) values ('WRONG'); end $$	
create table d1 (a int)	
drop table d1	
select evtfoid::regprocedure from pg_event_trigger	app3.eg()
select k from lg order by n	right\nright\nright
create function app.zf() returns event_trigger language plpgsql as $$ begin insert into public.lg(k) values ('zf'); end $$	
create event trigger z on ddl_command_end execute function app.zf()	
alter function app.zf() rename to zg	
create table d2 (a int)	
select k from lg order by n	right\nright\nright\nzf\nzf
"#;

#[test]
fn an_event_trigger_stays_with_its_function() {
    run_cases(EVENT_TRIGGER, answer);
}

/// `"TF"` and `tf` are one function to SPG, so the trigger made on the first
/// goes with the second when it is renamed.
#[test]
fn a_trigger_on_a_name_in_another_case_stays_with_its_function() {
    let mut e = Engine::new();
    let made = |name: &str, kind: &str| {
        format!(
            "create or replace function app.{name}() returns trigger language plpgsql as $$ \
             begin insert into public.lg values ('{kind}'); return null; end $$"
        )
    };
    run(
        &mut e,
        &[
            "create table lg (k text)",
            "create schema app",
            "create table t (a int)",
            &made("\"TF\"", "first"),
            "create trigger x after insert on t for each row execute function app.\"TF\"()",
            &made("tf", "right"),
            "alter function app.tf() rename to tg",
            &made("tf", "WRONG"),
            "insert into t values (1)",
        ],
    );
    assert_eq!(answer(&mut e, "select k from lg"), "right");
}
