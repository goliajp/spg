//! 9.2.0 — a statement's own relation names are bound when it starts.
//! A function or trigger the statement calls can move the search path
//! (`set_config('search_path', 'nowhere', true)`) before the executor
//! reads a bare name; PostgreSQL 18.6 has resolved every relation the
//! statement names by then, so the write, its RETURNING and its subqueries
//! still read the table the path reached at the start. SPG looked the bare
//! name up again and said relation "d" does not exist. Every expected
//! answer is PostgreSQL 18.6's.

use spg_engine::{Engine, QueryResult};

pub(crate) fn answer(e: &mut Engine, sql: &str) -> String {
    shown(e.execute(sql))
}

/// A statement through the plan cache, as a host's Parse sends it.
fn answer_prepared(e: &mut Engine, sql: &str) -> String {
    let stmt = e.prepare_cached(sql).unwrap();
    shown(e.execute_prepared(stmt, &[]))
}

fn shown(result: Result<QueryResult, spg_engine::EngineError>) -> String {
    match result {
        Ok(QueryResult::Rows { rows, .. }) => (rows.iter())
            .map(|r| {
                (r.values.iter())
                    .map(|v| match v {
                        spg_storage::Value::Null => String::new(),
                        spg_storage::Value::Bool(b) => String::from(if *b { "t" } else { "f" }),
                        // a value of several lines, as rows are
                        v => spg_engine::eval::value_to_text(v).replace('\n', "\\n"),
                    })
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect::<Vec<_>>()
            .join("\\n"),
        Ok(_) => String::new(),
        Err(err) => {
            let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
            let (primary, detail, _) = spg_engine::sqlstate::split_detail_and_hint(&msg);
            let primary = spg_engine::sqlstate::without_table_suffix(&code, primary);
            // the engine's class prefix, which the wire drops
            let primary = primary.trim_start_matches("eval: ");
            let detail = detail.and_then(|d| d.lines().next());
            let detail = detail.map_or(String::new(), |d| format!("\\nDETAIL: {d}"));
            format!("ERROR: {code}: {primary}{detail}")
        }
    }
}

pub(crate) fn setup(e: &mut Engine, sqls: &[&str]) {
    for sql in sqls {
        assert_eq!(answer(e, sql), "", "{sql}");
    }
}

/// Each statement against its answer; `in_block` wraps each in
/// `begin` … `rollback`, so a path the call moved is put back after it.
pub(crate) fn check(e: &mut Engine, cases: &[(&str, &str)], in_block: bool, prepared: bool) {
    let mut wrong = Vec::new();
    for (sql, want) in cases {
        if in_block {
            assert_eq!(answer(e, "begin"), "");
        }
        let got = if prepared {
            answer_prepared(e, sql)
        } else {
            answer(e, sql)
        };
        if in_block {
            assert_eq!(answer(e, "rollback"), "");
        }
        if got != *want {
            wrong.push(format!("{sql}\n  want {want}\n  got  {got}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

const PATH_MOVER: &str = "create function f_path() returns int language plpgsql as \
    $$begin perform set_config('search_path','nowhere',true); return 1; end$$";

fn setup_public(e: &mut Engine) {
    setup(
        e,
        &[
            "create table d (id int)",
            "insert into public.d values (1),(2),(3),(4),(5),(6),(7),(8)",
            PATH_MOVER,
            "create function trg() returns trigger language plpgsql as $$begin perform \
         set_config('search_path','nowhere',true); if tg_op = 'DELETE' then return old; \
         end if; return new; end$$",
            "create trigger tg before insert or update or delete on d for each row execute function trg()",
            "create table plain (id int)",
            "insert into plain values (1),(2)",
        ],
    );
}

const WRITES: [(&str, &str); 3] = [
    (
        "insert into d values (100),(101) returning 'B', id",
        "B|100\\nB|101",
    ),
    (
        "update d set id = id + 1000 where id = 4 returning 'C', id",
        "C|1004",
    ),
    (
        "delete from d where id in (5,6) returning 'D', id",
        "D|5\\nD|6",
    ),
];

const CTE_DELETE: (&str, &str) = (
    "with x as (delete from d where id <= 2 returning id) select 'A', count(*) from x",
    "A|2",
);

const AROUND_A_CALL: (&str, &str) = (
    "select 'G', (select count(*) from plain), f_path(), (select count(*) from plain p2)",
    "G|2|1|2",
);

#[test]
fn a_trigger_moving_the_path_leaves_the_written_table_bound() {
    let mut e = Engine::new();
    setup_public(&mut e);
    check(&mut e, &[CTE_DELETE], true, false);
    check(&mut e, &WRITES, true, false);
    check(&mut e, &WRITES, false, false);
    assert_eq!(answer(&mut e, "show search_path"), "\"$user\", public");
}

#[test]
fn a_call_moving_the_path_leaves_the_statements_reads_bound() {
    let mut e = Engine::new();
    setup_public(&mut e);
    check(
        &mut e,
        &[
            AROUND_A_CALL,
            // a function reading a name at run time reads the path of that moment
            (
                "select 'F', f_path(), to_regclass('plain') is null",
                "F|1|t",
            ),
        ],
        true,
        false,
    );
    assert_eq!(answer(&mut e, "begin"), "");
    let plan = answer(
        &mut e,
        "explain (analyze, costs off, timing off, summary off, buffers off) delete from d where id = 3",
    );
    assert_eq!(answer(&mut e, "rollback"), "");
    assert_eq!(
        plan.split("\\n").next(),
        Some("Delete on d (actual rows=0.00 loops=1)"),
        "{plan}"
    );
}

#[test]
fn one_call_per_statement_moving_the_path() {
    let mut e = Engine::new();
    setup(
        &mut e,
        &[
            "create table d (id int primary key, v int)",
            "create table src (id int, v int)",
            "insert into src values (1, 10), (2, 20)",
            PATH_MOVER,
        ],
    );
    check(
        &mut e,
        &[
            (
                "insert into d values (f_path(), 0) returning 'r1', id, v",
                "r1|1|0",
            ),
            (
                "insert into d values (2, f_path()) returning 'r2', id, (select count(*) from src)",
                "r2|2|2",
            ),
            (
                "insert into d values (1, f_path()) on conflict (id) do update set v = excluded.v + 100 \
             returning 'r3', id, v",
                "r3|1|101",
            ),
            (
                "update d set v = f_path() + 1 where id = 1 returning 'r5', id, v",
                "r5|1|2",
            ),
        ],
        false,
        false,
    );
    setup(
        &mut e,
        &[
            "create table e (id int primary key, v int)",
            "insert into e values (1, 1), (2, 2)",
            "create function trg() returns trigger language plpgsql as $$begin perform \
         set_config('search_path','nowhere',true); return new; end$$",
            "create trigger tg before update on e for each row execute function trg()",
            "create table g (id int primary key)",
            "create function trgd() returns trigger language plpgsql as $$begin perform \
         set_config('search_path','nowhere',true); return old; end$$",
            "create trigger tg before delete on g for each row execute function trgd()",
            "insert into g values (1), (2)",
        ],
    );
    check(
        &mut e,
        &[
            (
                "update e set v = v + 1 returning 'r11', id, v",
                "r11|1|2\\nr11|2|3",
            ),
            ("delete from g returning 'r13', id", "r13|1\\nr13|2"),
        ],
        false,
        false,
    );
}

#[test]
fn a_prepared_statement_binds_its_names_when_it_runs() {
    let mut e = Engine::new();
    setup_public(&mut e);
    check(&mut e, &[CTE_DELETE, WRITES[0], AROUND_A_CALL], true, true);
    setup(
        &mut e,
        &[
            "create schema s2",
            "create table s2.plain (id int)",
            "insert into s2.plain values (9)",
            "set search_path = s2, public",
        ],
    );
    check(&mut e, &[(AROUND_A_CALL.0, "G|1|1|1")], true, true);
}

fn setup_s2(e: &mut Engine) {
    setup(
        e,
        &[
            "create schema s2",
            "create table s2.d (id int primary key, v int)",
            "create table s2.plain (id int)",
            "create table public.plain (id int, note text)",
            "insert into s2.d values (1,1),(2,2),(3,3),(4,4)",
            "insert into s2.plain values (1),(2)",
            "create function public.f_path() returns int language plpgsql as \
         $$begin perform set_config('search_path','nowhere',true); return 1; end$$",
            "create function public.trg() returns trigger language plpgsql as $$begin perform \
         set_config('search_path','nowhere',true); if tg_op = 'DELETE' then return old; \
         end if; return new; end$$",
            "create trigger tg before insert or update or delete on s2.d for each row \
         execute function public.trg()",
            "create view s2.dv as select id, v from s2.d",
            "create sequence s2.sq start 5",
            "set search_path = s2, public",
        ],
    );
}

#[test]
fn names_the_path_reaches_in_another_schema() {
    let mut e = Engine::new();
    setup_s2(&mut e);
    check(
        &mut e,
        &[
            CTE_DELETE,
            (
                "insert into d values (100,1),(101,1) returning 'B', id, d.v",
                "B|100|1\\nB|101|1",
            ),
            (
                "update d set v = d.v + 10 where d.id >= 3 returning 'C', id, v, d.id",
                "C|3|13|3\\nC|4|14|4",
            ),
            (
                "delete from d where s2.d.id in (1,2) returning 'D', id",
                "D|1\\nD|2",
            ),
            (
                "select 'K', plain.id, d.v, public.f_path() from plain, d where plain.id = d.id order by 2",
                "K|1|1|1\\nK|2|2|1",
            ),
            (
                "select 'L', plain.id, s2.d.v, public.f_path() from plain join d on s2.plain.id = d.id \
             order by 2",
                "L|1|1|1\\nL|2|2|1",
            ),
            (
                "insert into d values (1, 9) on conflict (id) do update set v = excluded.v + d.v \
             returning 'M', id, v",
                "M|1|10",
            ),
            (
                "update d set v = public.f_path() + 1 where id = 1 returning 'r5', id, v",
                "r5|1|2",
            ),
            // the FROM / USING list and an INSERT's SELECT name `plain` too
            (
                "update d set v = plain.id + 10 from plain where plain.id = d.id returning 'J', d.id, v",
                "J|1|11\\nJ|2|12",
            ),
            (
                "insert into d select id + 200, 0 from plain returning 'I', id",
                "I|201\\nI|202",
            ),
            (
                "insert into d select 300 + public.f_path(), (select count(*) from plain) \
             returning 'I3', id, v",
                "I3|301|2",
            ),
            (
                "insert into d select p.id + 300, public.f_path() + (select count(*) from plain q \
             where q.id <= p.id) from plain p returning 'I4', id, v",
                "I4|301|2\\nI4|302|3",
            ),
            (
                "delete from d using plain where plain.id = d.id returning 'H', d.id",
                "H|1\\nH|2",
            ),
            // a view and a sequence of `s2` read by their bare names
            (
                "update dv set v = dv.v + 10 where dv.id = 3 returning 'U', id, v, dv.id",
                "U|3|13|3",
            ),
            ("delete from dv where s2.dv.id = 4 returning 'V', id", "V|4"),
        ],
        true,
        false,
    );
    check(
        &mut e,
        &[
            (
                "select dv.v, s2.dv.v from dv where dv.id <= 2 order by 1",
                "1|1\\n2|2",
            ),
            (
                "select count(*) from dv, public.plain where s2.dv.id = public.plain.id",
                "0",
            ),
            ("select count(*) from dv, plain where dv.id = plain.id", "2"),
            (
                "select dv.nosuch from dv",
                "ERROR: 42703: column dv.nosuch does not exist",
            ),
            ("select sq.last_value, sq.is_called from sq", "5|f"),
            ("explain (costs off) select * from sq", "Seq Scan on sq"),
        ],
        false,
        false,
    );
    assert_eq!(answer(&mut e, "begin"), "");
    let plan = answer(
        &mut e,
        "explain (analyze, costs off, timing off, summary off, buffers off) delete from d where d.id = 3",
    );
    assert_eq!(answer(&mut e, "rollback"), "");
    let head: Vec<&str> = plan.split("\\n").take(3).collect();
    assert_eq!(
        head,
        [
            "Delete on d (actual rows=0.00 loops=1)",
            "  ->  Index Scan using d_pkey on d (actual rows=1.00 loops=1)",
            "        Index Cond: (id = 3)",
        ],
        "{plan}"
    );
    // SPG's own plan for the view (PostgreSQL scans the table under it):
    // the bound name still joins on its key
    let plan = answer(
        &mut e,
        "explain (costs off) select dv.v from dv, plain where dv.id = plain.id",
    );
    assert!(
        plan.contains("Hash Cond: (dv.id = plain.id)") && !plan.contains("Nested Loop"),
        "{plan}"
    );
}

#[test]
fn a_bound_name_is_shown_as_it_was_written() {
    let mut e = Engine::new();
    setup(
        &mut e,
        &[
            "create schema s2",
            "create table t (v int, w text)",
            "create table s2.t (v int)",
            "create table s2.u (v int)",
            "insert into t values (1,'a'),(2,'b')",
            "insert into s2.t values (2),(10)",
            "insert into s2.u values (20),(2)",
            "create function fx() returns int language sql as 'select 1'",
            "set search_path = s2, public",
        ],
    );
    check(
        &mut e,
        &[
            ("explain (costs off) select * from u", "Seq Scan on u"),
            ("select u.v, s2.u.v from u order by 1", "2|2\\n20|20"),
            (
                "select count(*) from u, public.t where s2.u.v = public.t.v",
                "1",
            ),
            (
                "select u.nosuch from u",
                "ERROR: 42703: column u.nosuch does not exist",
            ),
            (
                "insert into u (nosuch) values (1)",
                "ERROR: 42703: column \"nosuch\" of relation \"u\" does not exist",
            ),
            ("alter table u alter v set not null", ""),
            (
                "insert into u values (null)",
                "ERROR: 23502: null value in column \"v\" of relation \"u\" violates not-null constraint\\nDETAIL: Failing row contains (null).",
            ),
        ],
        false,
        false,
    );
    // SPG's own plan; PostgreSQL picks a Merge Join for these two rows. A
    // bound name the join no longer recognised would fall to a Nested Loop.
    let plan = answer(
        &mut e,
        "explain (costs off) select * from u, public.t where u.v = public.t.v",
    );
    assert!(
        plan.contains("Hash Cond: (u.v = t.v)") && !plan.contains("Nested Loop"),
        "{plan}"
    );
    setup(&mut e, &["reset search_path", "create table t1 (id int)"]);
    assert_eq!(
        answer(&mut e, "explain (costs off) select * from t1"),
        "Seq Scan on t1"
    );
}

#[test]
fn names_that_are_not_bound_still_read() {
    let mut e = Engine::new();
    setup(
        &mut e,
        &[
            "create table plain (id int)",
            "create function fx() returns int language sql as 'select 1'",
        ],
    );
    check(
        &mut e,
        &[
            ("select count(*) >= 0 from pg_locks", "t"),
            ("select count(*) >= 0 from pg_stat_activity", "t"),
            // SPG's own views; PostgreSQL has them only with an extension
            ("select count(*) >= 0 from pg_stat_statements", "t"),
            ("select count(*) >= 0 from spg_stat_query", "t"),
            ("select count(*) >= 0 from pg_statio_user_tables", "t"),
            ("select count(*) >= 1 from pg_class", "t"),
            ("with w as (select 1 as a) select * from w", "1"),
            ("create temp table tt (a int)", ""),
            ("select count(*) from tt", "0"),
            ("set search_path = ''", ""),
            ("select count(*) from tt", "0"),
            (
                "select count(*) from nosuch",
                "ERROR: 42P01: relation \"nosuch\" does not exist",
            ),
        ],
        false,
        false,
    );
}
