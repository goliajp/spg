//! 9.2.0 — an exclusion constraint DEFERRABLE [INITIALLY DEFERRED], as
//! PostgreSQL 18.6 takes it: written in CREATE TABLE and ALTER TABLE, shown
//! in pg_constraint and pg_get_constraintdef, checked at COMMIT or at SET
//! CONSTRAINTS … IMMEDIATE when deferred, named in SET CONSTRAINTS. SPG
//! refused the clause as a syntax error, showed USING gist for an
//! exclusion that named no method, and named a temporary table's
//! constraint with the session's internal prefix.

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL 18.6's answer: its rows, columns joined
/// by `|` and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
drop table if exists xd, xe, xf, xg, xh, xi	
create table xd (a int, exclude (a with =) deferrable initially deferred)	
begin	
insert into xd values (1), (1)	
select count(*) from xd	2
delete from xd where ctid = (select min(ctid) from xd)	
commit	
select count(*) from xd	1
begin	
insert into xd values (1)	
commit	ERROR: 23P01: conflicting key value violates exclusion constraint "xd_a_excl"\nDETAIL: Key (a)=(1) conflicts with existing key (a)=(1).
select count(*) from xd	1
create table xe (a int, constraint xe_c exclude (a with =) deferrable)	
begin	
set constraints xe_c deferred	
insert into xe values (5), (5)	
set constraints xe_c immediate	ERROR: 23P01: conflicting key value violates exclusion constraint "xe_c"\nDETAIL: Key (a)=(5) conflicts with existing key (a)=(5).
rollback	
begin	
set constraints all deferred	
insert into xe values (6), (6)	
update xe set a = 7 where ctid = (select min(ctid) from xe)	
commit	
select a from xe order by a	6\n7
begin	
insert into xe values (6)	ERROR: 23P01: conflicting key value violates exclusion constraint "xe_c"\nDETAIL: Key (a)=(6) conflicts with existing key (a)=(6).
rollback	
insert into xd values (2), (2)	ERROR: 23P01: conflicting key value violates exclusion constraint "xd_a_excl"\nDETAIL: Key (a)=(2) conflicts with existing key (a)=(2).
select count(*) from xd	1
create table xf (a int4range, exclude using gist (a with &&) deferrable initially deferred)	
begin	
insert into xf values ('[1,5)'), ('[3,8)')	
update xf set a = '[5,8)' where a = '[3,8)'	
commit	
select a from xf order by a	[1,5)\n[5,8)
begin	
insert into xf values ('[4,6)')	
commit	ERROR: 23P01: conflicting key value violates exclusion constraint "xf_a_excl"\nDETAIL: Key (a)=([4,6)) conflicts with existing key (a)=([1,5)).
create table xg (a int, constraint xg_c exclude (a with =))	
begin	
set constraints xg_c deferred	ERROR: 42809: constraint "xg_c" is not deferrable
rollback	
begin	
set constraints xg_nope deferred	ERROR: 42704: constraint "xg_nope" does not exist
rollback	
create table xh (a int, exclude (a with =) deferrable, exclude using gist (b with &&) initially deferred, b int4range)	
create table xh (a int, b int4range, exclude (a with =) deferrable, exclude using gist (b with &&) initially deferred)	ERROR: 42P07: relation "xh" already exists
select conname, condeferrable, condeferred, pg_get_constraintdef(oid) from pg_constraint where conrelid = 'xh'::regclass order by conname	xh_a_excl|t|f|EXCLUDE USING btree (a WITH =) DEFERRABLE\nxh_b_excl|t|t|EXCLUDE USING gist (b WITH &&) DEFERRABLE INITIALLY DEFERRED
create table xi (a int)	
alter table xi add constraint xi_c exclude (a with =) deferrable initially deferred	
select conname, condeferrable, condeferred, pg_get_constraintdef(oid) from pg_constraint where conrelid = 'xi'::regclass	xi_c|t|t|EXCLUDE USING btree (a WITH =) DEFERRABLE INITIALLY DEFERRED
begin	
insert into xi values (3), (3)	
set constraints all immediate	ERROR: 23P01: conflicting key value violates exclusion constraint "xi_c"\nDETAIL: Key (a)=(3) conflicts with existing key (a)=(3).
rollback	
create temp table xt (a int, exclude (a with =))	
select conname from pg_constraint where conrelid = 'xt'::regclass	xt_a_excl
insert into xt values (1)	
insert into xt values (1)	ERROR: 23P01: conflicting key value violates exclusion constraint "xt_a_excl"\nDETAIL: Key (a)=(1) conflicts with existing key (a)=(1).
create table xq (a int, exclude (zz with =))	ERROR: 42703: column "zz" named in key does not exist
create table xq (a int)	
alter table xq add exclude (zz with =)	ERROR: 42703: column "zz" named in key does not exist
create table xu ("A" int, exclude (a with =))	ERROR: 42703: column "a" named in key does not exist
create table xu ("A" int, exclude ("A" with =))	
select conname from pg_constraint where conrelid = 'xu'::regclass	xu_A_excl
drop table xq, xu	
drop table xd, xe, xf, xg, xh, xi, xt	
"#;

fn answer(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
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
            let detail = detail.and_then(|d| d.lines().next());
            let detail = detail.map_or(String::new(), |d| format!("\\nDETAIL: {d}"));
            format!("ERROR: {code}: {primary}{detail}")
        }
    }
}

#[test]
fn a_deferrable_exclusion_waits_for_commit_as_in_postgres() {
    let mut e = Engine::new();
    let mut wrong = Vec::new();
    for line in CASES.lines().filter(|l| !l.is_empty()) {
        let (sql, want) = line.split_once('\t').unwrap();
        let got = answer(&mut e, sql);
        if got != want {
            wrong.push(format!("{sql}\n  want {want}\n  got  {got}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn the_timing_survives_a_catalog_round_trip() {
    let mut e = Engine::new();
    e.execute(
        "create table xr (a int, b int4range, c int, exclude (a with =) deferrable, \
         exclude using gist (b with &&) deferrable initially deferred, exclude (c with =))",
    )
    .unwrap();
    let restored = spg_storage::Catalog::deserialize(&e.catalog().serialize()).unwrap();
    let timing: Vec<(bool, bool)> = (restored.get("xr").unwrap().schema())
        .exclusion_constraints
        .iter()
        .map(|ex| (ex.deferrable, ex.initially_deferred))
        .collect();
    assert_eq!(timing, [(true, false), (true, true), (false, false)]);
}

#[test]
fn exclusion_index_is_numbered_after_legacy_oid_renumbering() {
    let mut engine = Engine::new();
    assert_eq!(
        answer(&mut engine, "create table control (a int unique)"),
        ""
    );
    assert_eq!(
        answer(
            &mut engine,
            "create table qe (r int4range, exclude using gist (r with &&))"
        ),
        ""
    );
    assert!(engine.renumber_legacy_oids_if(false));
    assert_eq!(
        answer(
            &mut engine,
            "select c.conindid > 0, i.indisexclusion
             from pg_constraint c join pg_index i on i.indexrelid = c.conindid
             where c.conname = 'qe_r_excl'"
        ),
        "t|t"
    );
    assert_eq!(
        answer(
            &mut engine,
            "select conindid from pg_constraint where conname = 'control_a_key'"
        ),
        "100001"
    );
}
