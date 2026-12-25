//! 9.2.0 — a WITH query that changes rows stands only in the statement's
//! own WITH list, as on PostgreSQL 18.6, which refuses any other (0A000).
//! SPG ran one in the WITH list of another query's INSERT, UPDATE, DELETE
//! or MERGE, let one pass where nothing read it, and stored one in a rule,
//! a policy, a routine or a prepared statement.
//!
//! Every answer is PostgreSQL 18.6's to the same statements.

use crate::e2e_duplicate_table_name_920::{DUP_T, answer, shown};
use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::{Engine, EngineError, QueryResult};

const TOP: &str = "WITH clause containing a data-modifying statement must be at the top level";

/// Where `@` stands, `DELETE FROM t RETURNING a` is written.
const REFUSED: &str = "
with w as (with i as (update t set a = 0) select 1) select 1
with w as (with i as (update t set a = 0) insert into u values (1)) select 1
with w as (with i as (insert into t values (9)) update u set a = 1) select 1
with w as (with i as (delete from t) delete from u) select 1
with w as (with i as (merge into t using (select 1 as k) x on a = k when matched then delete) delete from u) select 1
with w as (with i as (delete from t) merge into u using (select 1 as k) x on a = k when matched then delete) select 1
with w as (with i as (delete from t) insert into u values (1)) insert into u values (2)
with w as (with i as (delete from t) insert into u values (1)) update u set a = 3
with w as (with i as (delete from t) insert into u values (1)) delete from u
with w as (with i as (delete from t) insert into u values (1)) merge into u using (select 1 as k) x on a = k when matched then delete
with w as (with i as (with j as (delete from t) select 1) insert into u values (1)) select 1
with w as (with i as (select 1), j as (delete from t) insert into u values (1)) select 1
with w as (insert into t values (9)), v as (with i as (delete from t) insert into u values (1)) select 1
with recursive w as (with i as (delete from t) insert into u values (1)) select 1
select * from (with d as (@) select * from d) x
select * from u, lateral (with d as (@) select * from d) x
select * from u where false and exists (with d as (@) select * from d)
select * from u where a in (with d as (@) select * from d)
select (with d as (@) select count(*) from d)
select a from u limit (with d as (@) select count(*) from d)
select 1 from u window w as (order by (with d as (@) select count(*) from d))
select * from u join u v on u.a = (with d as (@) select count(*) from d)
values ((with d as (@) select count(*) from d))
insert into u values ((with d as (@) select count(*) from d))
insert into u with d as (@) select a from d
with c as (insert into t values (9) returning a) insert into u with d as (@) select a from d
insert into u values (1) returning (with d as (@) select count(*) from d)
insert into p values (1) on conflict (a) do update set a = (with d as (@) select max(a) from d)
update u set a = (with d as (@) select max(a) from d)
update u set a = x.a from (with d as (@) select a from d) x
update u set a = 1 where a in (with d as (@) select a from d)
delete from u using (with d as (@) select a from d) x
delete from u where a in (with d as (@) select a from d)
merge into u using t on u.a = (with d as (@) select max(a) from d) when matched then delete
merge into u using t on u.a = t.a when matched then update set a = (with d as (@) select max(a) from d)
merge into u using t on u.a = t.a when matched and exists (with d as (@) select max(a) from d) then delete
create view vv as select * from (with d as (@) select a from d) x
create view vv as with w as (with i as (delete from t) insert into u values (1) returning a) select a from w
create materialized view mm as select * from (with d as (@) select a from d) x with no data
create materialized view mm as with w as (with i as (delete from t) insert into u values (1) returning a) select a from w
create table cc as select * from (with d as (@) select a from d) x
create rule rr as on insert to p do also insert into u with d as (@) select a from d
create rule rr as on insert to p do also with w as (with i as (delete from t) insert into u values (1)) delete from u
create rule rr as on insert to p where exists (with d as (@) select 1 from d) do also delete from u
create function ff() returns int language sql as 'select a from (with d as (@) select a from d) x'
create function ff() returns int language sql as 'with w as (with i as (delete from t) insert into u values (1)) select 1'
create function ff() returns int language sql return (with d as (@) select a from d)
create procedure pp() language sql as 'with w as (with i as (delete from t) insert into u values (1)) delete from u'
create schema ss create view vv as select * from (with d as (@) select a from d) x
create schema ss create view vv as select * from u where false and exists (with d as (@) select 1 from d)
create schema ss create table nt (a int) create view vv as select * from nt, (with d as (@) select a from d) x
create policy po on u using (a in (with d as (@) select a from d))
create policy po on u with check (a in (with d as (@) select a from d))
explain with w as (with i as (update t set a = 0) insert into u values (1)) select 1
explain analyze with w as (with i as (update t set a = 0) insert into u values (1)) select 1
explain select * from (with d as (@) select a from d) x
explain insert into u with d as (@) select a from d
prepare ps as with w as (with i as (delete from t) insert into u values (1)) select 1
prepare ps as insert into u with d as (@) select a from d
do 'begin with w as (with i as (delete from t) insert into u values (1)) delete from u; end'
with w as (with i as (update t set a = 0) insert into u values (1)), z as (select * from nope) select 1
with w as (with i as (update t set a = 0) insert into u values (1)) select * from nope
update u set nope = (with d as (@) select max(a) from d)";

/// `;;` stands between statements: all but the last run, and the last, which
/// runs the body, is refused.
const ROUTINES: &str = "
set check_function_bodies = off;;create function ff() returns int language sql as 'with w as (with i as (delete from t) insert into u values (1) returning a) select a from w';;select ff()
set check_function_bodies = off;;create procedure pp() language sql as 'with w as (with i as (delete from t) insert into u values (1)) delete from u';;call pp()
create function ff() returns int language plpgsql as 'begin with w as (with i as (delete from t) insert into u values (1)) delete from u; return 1; end';;select ff()
create function ff() returns int language plpgsql as 'begin return (with d as (@) select a from d); end';;select ff()
create function ff() returns int language plpgsql as 'begin perform * from (with d as (@) select a from d) x; return 1; end';;select ff()
create function ff() returns int language plpgsql as 'begin execute ''with w as (with i as (delete from t) insert into u values (1)) select 1''; return 1; end';;select ff()
create procedure pp() language plpgsql as 'begin with w as (with i as (delete from t) insert into u values (1)) delete from u; end';;call pp()
create function ff() returns trigger language plpgsql as 'begin with w as (with i as (delete from t) insert into u values (1)) delete from u; return new; end';;create trigger tr before insert on p for each row execute function ff();;insert into p values (2)
create function ff() returns trigger language plpgsql as 'begin with w as (with i as (delete from t) insert into u values (1)) delete from u; return new; end';;create trigger tr before insert on p for each statement execute function ff();;insert into p values (2)
create function ff() returns trigger language plpgsql as 'begin perform * from (with d as (@) select a from d) x; return new; end';;create trigger tr before insert on p for each statement execute function ff();;insert into p values (2)";

/// What the statement leaves in `t` and in `u`.
const RUN: &str = "
with w as (insert into t values (9) returning a) select a from w	1,9 1
with w as (insert into t values (9)) insert into u values (1)	1,9 1,1
with w as (insert into t values (9)) update u set a = 2	1,9 2
with w as (insert into t values (9)) delete from u	1,9 -
with w as (insert into t values (9)) merge into u using (select 1 as k) x on a = k when matched then delete	1,9 -
with d as (@) select a from d union all select 1	- 1
with d as (@) insert into u select a from d	- 1,1
with d as (@) insert into u with e as (select a from d) select a from e	- 1,1
with d as (@) update u set a = 5 from d where u.a = d.a	- 5
with w as (with i as (select 7 as k) insert into u select k from i) select 1	1 1,7
explain with d as (@) select a from d	1 1
prepare ps as with d as (@) select a from d	1 1
create rule rr as on insert to p do also with d as (@) insert into u select a from d	1 1
create function ff() returns int language sql as 'with d as (@) select a from d'	1 1
do 'begin with i as (delete from t) insert into u values (1); end'	- 1,1";

/// PostgreSQL reads a statement's parts in order and stops at the first
/// error: a relation that is not there, met before the WITH query, or read
/// by its body.
const MISSING: &str = "
select (with d as (delete from nope returning a) select max(a) from d)
select * from nope, (with d as (@) select a from d) x
select (with d as (@) select a from d) x from nope
insert into nope with d as (@) select a from d
with z as (select * from nope), w as (with i as (update t set a = 0) insert into u values (1)) select 1
with w as (with i as (select * from nope), j as (update t set a = 0) insert into u values (1)) select 1";

fn lines(cases: &str) -> impl Iterator<Item = String> + '_ {
    let written = |l: &str| l.replace('@', "delete from t returning a");
    cases.lines().filter(|l| !l.is_empty()).map(written)
}

fn engine() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "create table t (a int)",
        "create table u (a int)",
        "create table p (a int primary key)",
        "insert into t values (1)",
        "insert into u values (1)",
        "insert into p values (1)",
    ] {
        e.execute(sql).unwrap();
    }
    e
}

/// The rows of `t` and of `u`.
fn rows(e: &mut Engine) -> String {
    ["t", "u"]
        .map(|t| {
            let sql = format!("select coalesce(string_agg(a::text, ',' order by a), '-') from {t}");
            match e.execute(&sql).unwrap() {
                QueryResult::Rows { rows, .. } => match &rows[0].values[0] {
                    spg_storage::Value::Text(s) => s.to_string(),
                    v => panic!("{v:?}"),
                },
                r => panic!("{r:?}"),
            }
        })
        .join(" ")
}

fn wrong(sql: &str, r: Result<QueryResult, EngineError>, text: &str) -> Option<String> {
    match r {
        Err(e) if e.to_string().contains(text) => None,
        Err(e) => Some(format!("{sql}: {e}")),
        Ok(_) => Some(format!("{sql}: ran")),
    }
}

#[test]
fn a_nested_write_is_refused_before_anything_runs() {
    let mut found = Vec::new();
    for sql in lines(REFUSED) {
        let mut e = engine();
        let r = e.execute(&sql);
        if let Err(e) = &r {
            assert_eq!(
                spg_engine::sqlstate::error_to_wire(e).0,
                "0A000",
                "{sql}: {e}"
            );
        }
        found.extend(wrong(&sql, r, TOP));
        if rows(&mut e) != "1 1" {
            found.push(format!("{sql}: left {}", rows(&mut e)));
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn a_nested_write_in_a_body_is_refused_as_it_runs() {
    let mut found = Vec::new();
    for sql in lines(ROUTINES) {
        let mut e = engine();
        let (made, call) = sql.rsplit_once(";;").unwrap();
        for statement in made.split(";;") {
            e.execute(statement).unwrap();
        }
        let r = e.execute(call);
        found.extend(wrong(&sql, r, TOP));
        if rows(&mut e) != "1 1" {
            found.push(format!("{sql}: left {}", rows(&mut e)));
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

/// A set-returning body whose own list changes rows is not run yet, and the
/// refusal says which function it met it in; PostgreSQL runs these.
#[test]
fn a_set_returning_bodys_own_write_is_refused_in_its_context() {
    let mut e = engine();
    for sql in [
        "create function s1() returns setof int language sql as \
         'with i as (insert into t values (9) returning a) select a from i'",
        "create function s2(out x int, out y int) returns setof record language sql as \
         'with i as (insert into t values (9)) select 1, 2'",
        "create function s3() returns setof int language sql as \
         'with i as (insert into t values (9)) select 1'",
    ] {
        e.execute(sql).unwrap();
    }
    for f in ["s1", "s2", "s3"] {
        for sql in [format!("select {f}()"), format!("select * from {f}()")] {
            let want = format!("ERROR:  0A000: {TOP}\nCONTEXT:  SQL function \"{f}\" statement 1");
            assert_eq!(run(&mut e, &sql), want, "{sql}");
        }
    }
    assert_eq!(rows(&mut e), "1 1");
}

#[test]
fn a_write_in_the_statements_own_list_runs() {
    let mut found = Vec::new();
    for case in lines(RUN) {
        let (sql, want) = case.split_once('\t').unwrap();
        let mut e = engine();
        if let Err(err) = e.execute(sql) {
            found.push(format!("{sql}: {err}"));
        } else if rows(&mut e) != want {
            found.push(format!("{sql}: left {}, not {want}", rows(&mut e)));
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn a_missing_relation_met_first_is_refused_first() {
    let mut found = Vec::new();
    for sql in lines(MISSING) {
        let mut e = engine();
        let r = e.execute(&sql);
        found.extend(wrong(&sql, r, "relation \"nope\" does not exist"));
        assert_eq!(rows(&mut e), "1 1", "{sql}");
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

/// The read-only entry and Parse refuse it too.
#[test]
fn a_nested_write_is_refused_at_parse_and_when_only_read() {
    let e = engine();
    let sql = "select * from u where false and exists \
               (with d as (delete from t returning a) select * from d)";
    assert_eq!(wrong(sql, e.execute_readonly(sql), TOP), None);
    let refused = e.prepare(sql).unwrap_err();
    assert_eq!(refused.message, TOP);
}

/// PostgreSQL's refusal of a FROM name given twice, if `r` is that.
fn judged_by_name(r: Result<QueryResult, EngineError>) -> Option<String> {
    (r.err().map(|e| e.to_string())).filter(|e| e.contains("table name \""))
}

/// A MySQL session, whose names are read by another rule.
#[test]
fn a_mysql_session_refuses_a_nested_write() {
    let mut e = engine();
    e.set_mysql_wire_session();
    let sql = "with w as (with i as (update t set a = 0) insert into u values (1)) select 1";
    assert_eq!(wrong(sql, e.execute(sql), TOP), None);
    e.execute("update t join u on t.a = u.a set t.a = 5")
        .unwrap();
    e.execute("delete u from u join p on u.a = p.a").unwrap();
    // a missing table is no answer to what MySQL's grammar stops at
    for sql in [
        "with w as (with i as (delete from nope) select 1) select 1",
        "with w as (with i as (delete from public.nope) select 1) select 1",
        "with z as (select * from nope), w as (with i as (delete from u) select 1) select 1",
    ] {
        assert_eq!(wrong(sql, e.execute(sql), TOP), None);
    }
    let sql = "select 1 from t a, u a";
    assert_eq!(judged_by_name(e.execute(sql)), None);
    e.set_mysql_dialect(false);
    assert_eq!(rows(&mut e), "5 -");
}

/// `COPY (query) TO` a file, as a host hands the parsed query over.
fn copied(e: &mut Engine, query: &str) -> Result<(String, usize), EngineError> {
    let sql = format!("copy ({query}) to '/tmp/x'");
    let spec = spg_engine::copy::parse_copy_to_file(&sql).unwrap();
    e.copy_to_buffer(
        spg_engine::IMPLICIT_TX,
        &spec.table,
        spec.table_qualified,
        spec.columns.as_deref(),
        spec.query.as_deref(),
        &spec.options,
    )
}

#[test]
fn a_copied_query_handed_over_parsed_is_refused() {
    let mut e = engine();
    for (query, refused) in [
        (
            "with w as (with i as (delete from t) insert into u values (1) returning a) \
             select a from w",
            true,
        ),
        (
            "with w as (delete from t returning a) select a from w",
            false,
        ),
    ] {
        let r = copied(&mut e, query);
        if refused {
            assert!(r.unwrap_err().to_string().contains(TOP), "{query}");
            assert_eq!(rows(&mut e), "1 1");
        } else {
            assert_eq!(r.unwrap(), ("1\n".to_string(), 1));
        }
    }
}

/// A rule made before the refusal is refused as it is fired, and runs when
/// a log that fired it is replayed.
#[test]
fn a_stored_rules_nested_write_is_refused_as_it_fires() {
    let mut e = engine();
    spg_engine::replaying_committed(|| {
        e.execute(
            "create rule rr as on insert to p do also \
             with w as (with i as (insert into t values (13)) insert into u values (13)) \
             insert into u values (14)",
        )
        .unwrap();
        e.execute(
            "create rule rd as on delete to p do also delete from u using t a, t a where false",
        )
        .unwrap();
    });
    // its names were judged when it was made
    assert_eq!(judged_by_name(e.execute("delete from p where a = 1")), None);
    let fire = "insert into p values (2)";
    assert_eq!(wrong(fire, e.execute(fire), TOP), None);
    assert_eq!(rows(&mut e), "1 1");
    e.execute("alter table p disable rule rr").unwrap();
    // the row the refused statement wrote is gone
    e.execute(fire).unwrap();
    e.execute("alter table p enable rule rr").unwrap();
    spg_engine::replaying_committed(|| e.execute("insert into p values (3)").map(drop)).unwrap();
    assert_eq!(rows(&mut e), "1,13 1,13,14");
}

/// The elements made before the refused view are taken back with the schema.
#[test]
fn a_refused_schema_leaves_nothing() {
    let mut e = engine();
    let sql = "create schema ss create table nt (a int) create view vv as \
               select * from nt, (with d as (delete from t returning a) select a from d) x";
    assert_eq!(wrong(sql, e.execute(sql), TOP), None);
    e.execute("create schema ss create table nt (a int) create view vv as select * from nt")
        .unwrap();
}

/// A FROM name given twice in a view inside CREATE SCHEMA; the schema's own
/// `t` and `public.t` are different relations.
#[test]
fn a_name_given_twice_in_a_schemas_view_is_refused() {
    let mut e = engine();
    let sql = "create schema d1 create view v as select 1 as c from t x, u x";
    assert_eq!(
        answer(&mut e, sql),
        "ERROR: 42712: table name \"x\" specified more than once"
    );
    e.execute(
        "create schema c2 create table t (a int) \
         create view v as select 1 as c from t, public.t",
    )
    .unwrap();
}

/// The same in the query of a `COPY … TO` a file.
#[test]
fn a_name_given_twice_in_a_copied_query_is_refused() {
    let mut e = engine();
    for sql in [
        "create schema s2",
        "create table s2.t (a int)",
        "insert into s2.t values (1)",
    ] {
        e.execute(sql).unwrap();
    }
    let refused = copied(&mut e, "select 1 from t, t").unwrap_err();
    assert_eq!(shown(Err(refused)), DUP_T);
    assert_eq!(
        copied(&mut e, "select 1 from t, s2.t").unwrap(),
        ("1\n".to_string(), 1)
    );
}

/// A log written before the refusal replays what it holds.
#[test]
fn a_replayed_nested_write_runs() {
    let mut e = engine();
    spg_engine::replaying_committed(|| {
        for sql in [
            "with w as (with i as (update t set a = 4) insert into u values (2)) select 1",
            "create function ff() returns int language sql as \
             'with w as (with i as (delete from t) insert into u values (1)) select 1'",
            "do 'begin with w as (with i as (insert into t values (5)) insert into u \
             values (3)) insert into u values (6); end'",
        ] {
            e.execute(sql).unwrap();
        }
    });
    assert_eq!(rows(&mut e), "4,5 1,2,3,6");
}
