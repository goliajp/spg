//! 9.2.0 — a FROM name given twice at one level, on the paths a statement
//! reaches the engine by besides the client's own: a row trigger fired
//! off the live path (a cascade's, a BEFORE trigger's), whose reads and
//! put-off writes PostgreSQL 18.6 analyses as the body runs; a catalog
//! relation's written name kept through a body stored as text; and the
//! order PostgreSQL analyses an UPDATE's RETURNING and a set operation's
//! LIMIT in.

use spg_engine::Engine;

use crate::e2e_duplicate_table_name_920::{answer, run_cases};

/// The answer without the CONTEXT line a trigger's error carries.
fn primary(e: &mut Engine, sql: &str) -> String {
    let got = answer(e, sql);
    String::from(got.split("\nCONTEXT:").next().unwrap_or_default())
}

const TRIGGERS: &str = r#"
create table t (v int)
insert into t values (1), (2)
create table log (x int)
create table parent (id int primary key)
create table c (id int, pid int references parent on delete cascade)
create function trg() returns trigger language plpgsql as $$ begin insert into log select 1 from t, t; return old; end $$
create trigger tg before delete on c for each row execute function trg()
insert into parent values (1)
insert into c values (10, 1)
delete from parent where id = 1	DUP_T
select (select count(*) from parent), (select count(*) from c), (select count(*) from log)	1|1|0
create function trg2() returns trigger language plpgsql as $$ declare n int; begin select count(*) into n from t, t; return new; end $$
create table d (id int)
create trigger tg2 before insert on d for each row execute function trg2()
insert into d values (1)	DUP_T
select count(*) from d	0
create table e (v int)
create function trs() returns trigger language plpgsql as $$ begin insert into log select count(*) from nt; return null; end $$
create trigger tgs after insert on e referencing new table as nt for each statement execute function trs()
insert into e values (1), (2)
select * from log	2
create table e2 (v int)
create function trs2() returns trigger language plpgsql as $$ declare n int; begin select count(*) into n from nt, nt; return null; end $$
create trigger tgs2 after insert on e2 referencing new table as nt for each statement execute function trs2()
insert into e2 values (1)	ERROR: 42712: table name "nt" specified more than once
select count(*) from e2	0
"#;

#[test]
fn a_trigger_body_off_the_live_path_is_refused() {
    run_cases(TRIGGERS, primary);
}

/// A write a trigger's body puts off is refused where the body reaches
/// it, so the body's EXCEPTION clause catches it, as in PostgreSQL 18.6;
/// a body with no SELECT is checked too.
const CAUGHT: &str = r#"
create table t (v int)
insert into t values (1), (2)
create table log (x int)
create table parent (id int primary key)
create table c (id int, pid int references parent on delete cascade)
create function trg() returns trigger language plpgsql as $$ begin begin insert into log select 1 from t, t; exception when duplicate_alias then insert into log values (-1); end; return old; end $$
create trigger tg before delete on c for each row execute function trg()
insert into parent values (1)
insert into c values (10, 1)
delete from parent where id = 1
select (select count(*) from parent), (select count(*) from c), (select string_agg(x::text, ',') from log)	0|0|-1
create table c2 (id int, pid int references parent on delete cascade)
create function trg2() returns trigger language plpgsql as $$ begin begin delete from log using t, t; exception when duplicate_alias then insert into log values (-2); end; begin execute 'insert into log select 1 from t, t'; exception when duplicate_alias then insert into log values (-3); end; return old; end $$
create trigger tg2 before delete on c2 for each row execute function trg2()
insert into parent values (2)
insert into c2 values (20, 2)
delete from parent where id = 2
select (select count(*) from parent), (select count(*) from c2), (select string_agg(x::text, ',' order by x) from log)	0|0|-3,-2,-1
create table c3 (id int, pid int references parent on delete cascade)
create function trg3() returns trigger language plpgsql as $$ begin update log set x = 0 from t, t; return old; end $$
create trigger tg3 before delete on c3 for each row execute function trg3()
insert into parent values (3)
insert into c3 values (30, 3)
delete from parent where id = 3	DUP_T
select (select count(*) from parent), (select count(*) from c3), (select string_agg(x::text, ',' order by x) from log)	1|1|-3,-2,-1
"#;

#[test]
fn a_put_off_trigger_write_is_refused_inside_the_body() {
    run_cases(CAUGHT, primary);
}

/// A FROM inside an expression (IS DISTINCT FROM, extract, substring,
/// trim) leaves the body's writes as they were, and a write that gives a
/// name twice with no SELECT written (UPDATE … FROM, DELETE …
/// USING under a WITH, EXECUTE) is caught by the body, as in PostgreSQL
/// 18.6.
const NO_SELECT: &str = r#"
create table t (v int)
insert into t values (1), (2)
create table log (x int)
create table parent (id int primary key)
create table c (id int, pid int references parent on delete cascade)
create function trg() returns trigger language plpgsql as $$ begin if old.id is distinct from 0 then insert into log values (extract(year from date '2026-01-01')::int / 1000); end if; insert into log values (length(substring('xyz' from 2)) * 10 + length(trim(both from ' x '))); begin update log set x = 0 from t, t; exception when duplicate_alias then insert into log values (-1); end; begin with w as (values (1)) delete from log using t, t; exception when duplicate_alias then insert into log values (-3); end; begin execute 'update log set x = 0 from t, t'; exception when duplicate_alias then insert into log values (-4); end; return old; end $$
create trigger tg before delete on c for each row execute function trg()
insert into parent values (1)
insert into c values (10, 1)
delete from parent where id = 1
select (select count(*) from parent), (select count(*) from c), (select string_agg(x::text, ',' order by x) from log)	0|0|-4,-3,-1,2,21
"#;

#[test]
fn a_put_off_write_with_no_select_is_caught_by_the_body() {
    run_cases(NO_SELECT, primary);
}

/// A transition table a put-off write names twice is refused as 42712
/// where the body reaches it, with the transition tables in scope, as in
/// PostgreSQL 18.6.
const TRANSITION: &str = r#"
create table log (x int)
create table e (v int)
create function st() returns trigger language plpgsql as $$ begin begin insert into log select count(*) from nt, nt; exception when duplicate_alias then insert into log values (-1); end; return null; end $$
create trigger tg after insert on e referencing new table as nt for each statement execute function st()
insert into e values (1), (2)
select (select count(*) from e), (select string_agg(x::text, ',' order by x) from log)	2|-1
create table e2 (v int)
create function st2() returns trigger language plpgsql as $$ begin insert into log select count(*) from nt, nt; return null; end $$
create trigger tg2 after insert on e2 referencing new table as nt for each statement execute function st2()
insert into e2 values (1)	ERROR: 42712: table name "nt" specified more than once
select (select count(*) from e2), (select string_agg(x::text, ',' order by x) from log)	0|-1
create table e3 (v int)
insert into e3 values (1), (2)
create function st3() returns trigger language plpgsql as $$ begin begin insert into log select count(*) from ot, ot; exception when duplicate_alias then insert into log values (-3); end; return null; end $$
create trigger tg3 after delete on e3 referencing old table as ot for each statement execute function st3()
delete from e3 where v = 1
select (select count(*) from e3), (select string_agg(x::text, ',' order by x) from log)	1|-3,-1
create function st4() returns trigger language plpgsql as $$ begin insert into log select count(*) from ot, ot; return null; end $$
create trigger tg4 after delete on e3 referencing old table as ot for each statement execute function st4()
delete from e3 where v = 2	ERROR: 42712: table name "ot" specified more than once
select (select count(*) from e3), (select string_agg(x::text, ',' order by x) from log)	1|-3,-1
create table e5 (v int)
create function rt() returns trigger language plpgsql as $$ begin begin insert into log select count(*) from nt, nt; exception when duplicate_alias then insert into log values (-5); end; return null; end $$
create trigger tg5 after insert on e5 referencing new table as nt for each row execute function rt()
insert into e5 values (1)
select (select count(*) from e5), (select string_agg(x::text, ',' order by x) from log)	1|-5,-3,-1
"#;

#[test]
fn a_put_off_write_naming_a_transition_table_twice_is_caught() {
    run_cases(TRANSITION, primary);
}

/// A catalog relation the parser renames is stored in a body's text as it
/// was written, so it is still the unaliased relation read back.
const STORED: &str = r#"
create table columns (a int)
create table public.pg_class (a int)
create function fc() returns bigint language sql begin atomic select count(*) from information_schema.columns, columns where false; end
select fc()	0
create function fp() returns bigint language sql begin atomic select count(*) from pg_class, public.pg_class where false; end
select fp()	0
create function fq() returns bigint language sql begin atomic select count(*) from information_schema.columns columns, columns where false; end	ERROR: 42712: table name "columns" specified more than once
create view vc as select count(*) as n from information_schema.columns, columns where false
select n from vc	0
select pg_get_viewdef('vc')	 SELECT count(*) AS n\n   FROM information_schema.columns,\n    columns\n  WHERE false;
create view vp as select c.relname from pg_catalog.pg_class c, pg_class where false
select pg_get_viewdef('vp')	 SELECT c.relname\n   FROM pg_class c,\n    pg_class\n  WHERE false;
select count(*) from vp	0
"#;

/// The answer on one line, a view's definition with its line breaks as `\n`.
fn one_line(e: &mut Engine, sql: &str) -> String {
    answer(e, sql).replace('\n', "\\n")
}

#[test]
fn a_catalog_relation_keeps_its_written_name_in_a_stored_body() {
    run_cases(STORED, one_line);
}

const ORDER: &str = r#"
create table t (v int)
create table u (v int)
insert into t values (1)
update t set v = (select 1 from nosuch) returning (select 1 from u, u)	DUP_U
update t set v = (select 1 from u, u) where (select 1 from nosuch1) = 1 returning (select 1 from nosuch2)	ERROR: 42P01: relation "nosuch1" does not exist
select 1 from t union select 1 from nosuch limit (select 1 from u, u)	ERROR: 42P01: relation "nosuch" does not exist
select 1 from t union select 1 from nosuch order by (select 1 from u, u)	ERROR: 42P01: relation "nosuch" does not exist
select 1 from t union select 1 from u, u offset (select 1 from nosuch)	DUP_U
"#;

/// PostgreSQL analyses an UPDATE's RETURNING before its SET, and a set
/// operation's branches before its ORDER BY, OFFSET and LIMIT.
#[test]
fn returning_and_a_set_operations_limit_are_analysed_in_pg_order() {
    run_cases(ORDER, answer);
}

/// The check walks a statement's subqueries; at the deepest nesting the
/// parser accepts, an innermost name given twice is refused on a quarter
/// of a connection's stack. (A debug build's parser alone needs more than
/// 2 MiB at that depth, so the depth tests' 512 KiB cannot hold it.)
#[test]
fn the_deepest_nested_subquery_is_checked() {
    std::thread::Builder::new()
        .stack_size(4 * 1024 * 1024)
        .spawn(|| {
            let mut e = Engine::new();
            assert_eq!(answer(&mut e, "create table t (v int)"), "");
            let nested = |n: usize| {
                let open = "(select ".repeat(n);
                format!("select {open}1 from t, t{}", ")".repeat(n))
            };
            let deepest = (1..=64)
                .rev()
                .find(|n| !answer(&mut e, &nested(*n)).contains("nests deeper"))
                .expect("a depth the parser accepts");
            assert!(deepest >= 20, "{deepest}");
            let got = answer(&mut e, &nested(deepest));
            assert_eq!(got, crate::e2e_duplicate_table_name_920::DUP_T);
        })
        .expect("spawn")
        .join()
        .expect("join");
}

/// Every catalog relation the parser renames, printed and read back, is
/// the same relation and still written without an alias.
#[test]
fn a_renamed_catalog_relation_reads_back_as_written() {
    use spg_sql::ast::Statement;
    let info = [
        "attributes",
        "check_constraints",
        "column_privileges",
        "columns",
        "constraint_column_usage",
        "key_column_usage",
        "referential_constraints",
        "role_column_grants",
        "role_table_grants",
        "routines",
        "schemata",
        "sequences",
        "statistics",
        "table_constraints",
        "table_privileges",
        "tables",
        "triggers",
        "views",
    ];
    let pg = (spg_sql::catalog_registry::CATALOG_RELATIONS.iter())
        .filter(|(_, _, _, rewrite)| *rewrite)
        .map(|(name, ..)| format!("pg_catalog.{name}"));
    let written = (info.iter().map(|n| format!("information_schema.{n}")))
        .chain(pg)
        .chain(["mysql.user", "mysql.db"].map(String::from));
    let first = |sql: &str| match spg_sql::parser::parse_statement(sql) {
        Ok(Statement::Select(s)) => s.from.expect("a FROM").primary,
        other => panic!("{sql}: {other:?}"),
    };
    let mut wrong = Vec::new();
    for name in written {
        let t = first(&format!("SELECT 1 FROM {name}"));
        let printed = format!("{t}");
        let back = first(&format!("SELECT 1 FROM {printed}"));
        let kept = (back.name == t.name && back.alias == t.alias)
            && back.alias_is_written_name
            && t.alias_is_written_name;
        if !kept {
            wrong.push(format!("{name} printed as {printed}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A catalog relation of a subquery that shares its written name with one
/// of the enclosing query is written under a name of its own, as
/// PostgreSQL 18.6 writes it (`FROM pg_class pg_class_1`), in a view, a
/// routine body and a rule action.
const SHADOWED: &str = r#"
create view v as select relname, (select count(*) from pg_class where pg_class.relnatts > 100) as n from pg_class
select pg_get_viewdef('v')	 SELECT relname,\n    ( SELECT count(*) AS count\n           FROM pg_class pg_class_1\n          WHERE (pg_class_1.relnatts > 100)) AS n\n   FROM pg_class;
create view v2 as select table_name, (select count(*) from information_schema.columns where columns.ordinal_position > 100) as n from information_schema.columns
select pg_get_viewdef('v2')	 SELECT table_name,\n    ( SELECT count(*) AS count\n           FROM information_schema.columns columns_1\n          WHERE ((columns_1.ordinal_position)::integer > 100)) AS n\n   FROM information_schema.columns;
create function fb() returns bigint language sql begin atomic select (select count(*) from pg_class where pg_class.relnatts > 100) from pg_class limit 1; end
select pg_get_functiondef('fb'::regproc)	CREATE OR REPLACE FUNCTION public.fb()\n RETURNS bigint\n LANGUAGE sql\nBEGIN ATOMIC\n SELECT ( SELECT count(*) AS count\n            FROM pg_class pg_class_1\n           WHERE (pg_class_1.relnatts > 100)) AS count\n    FROM pg_class\n  LIMIT 1;\nEND\n
create table rt (a int)
create table rlog (n bigint)
create rule r1 as on insert to rt do also insert into rlog select (select count(*) from pg_class where pg_class.relnatts > 100) from pg_class limit 1
select pg_get_ruledef(oid) from pg_rewrite where rulename = 'r1'	CREATE RULE r1 AS\n    ON INSERT TO public.rt DO  INSERT INTO rlog (n)  SELECT ( SELECT count(*) AS count\n                   FROM pg_class pg_class_1\n                  WHERE (pg_class_1.relnatts > 100)) AS count\n           FROM pg_class\n         LIMIT 1;
"#;

#[test]
fn a_shadowed_catalog_relation_is_renamed_in_stored_text() {
    run_cases(SHADOWED, one_line);
}

/// The definition of such a view reads back.
#[test]
fn a_shadowed_catalog_relation_reads_back() {
    let mut e = Engine::new();
    let views = [
        "create view v as select relname, (select count(*) from pg_class where pg_class.relnatts > 100) as n from pg_class",
        "create view v2 as select table_name, (select count(*) from information_schema.columns where columns.ordinal_position > 100) as n from information_schema.columns",
    ];
    for (make, name) in views.iter().zip(["v", "v2"]) {
        assert_eq!(answer(&mut e, make), "");
        let def = answer(&mut e, &format!("select pg_get_viewdef('{name}')"));
        let def = def.replace("\\n", "\n");
        let back = format!(
            "select count(*) from ({}) q",
            def.trim().trim_end_matches(';')
        );
        let got = answer(&mut e, &back);
        assert!(!got.starts_with("ERROR"), "{back}\n  {got}");
    }
}
