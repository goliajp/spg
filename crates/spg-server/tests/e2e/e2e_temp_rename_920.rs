//! A temporary relation renamed stays in the session's temporary namespace,
//! as on PostgreSQL 18.6: `ALTER TABLE/SEQUENCE/VIEW … RENAME TO` moved it
//! into `public` and made it permanent (9.1.0 too), so it outlived the
//! session and a restart, and the rename never collided with another of
//! the session's temporary relations. A duplicate name is reported by the
//! name the session wrote, and `current_schemas` lists the session's
//! `pg_temp_N` where PostgreSQL does. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{reconnect, start};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

const LISTED: &str = "select c.relname, n.nspname like 'pg_temp%', c.relpersistence \
                      from pg_class c join pg_namespace n on n.oid = c.relnamespace \
                      where c.relname in ('r1', 'r2', 'q1', 'q2', 'w1', 'w2') order by 1";

#[test]
fn a_renamed_temporary_relation_stays_temporary() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create temp table r1 (a int)",
        "insert into r1 values (1)",
        "alter table r1 rename to r2",
        "create temp sequence q1",
        "alter sequence q1 rename to q2",
        "create temp view w1 as select 5 as x",
        "alter view w1 rename to w2",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(ok(&mut s, LISTED), vec!["q2|t|t", "r2|t|t", "w2|t|t"]);
    assert_eq!(ok(&mut s, "select count(*) from r2"), vec!["1"]);
    assert_eq!(ok(&mut s, "select nextval('q2'), x from w2"), vec!["1|5"]);
    // a rename onto another of the session's temporary relations collides
    for (sql, want) in [
        ("create temp table r3 (a int)", None),
        (
            "alter table r3 rename to r2",
            Some("42P07 relation \"r2\" already exists"),
        ),
        ("create temp sequence q3", None),
        (
            "alter sequence q3 rename to q2",
            Some("42P07 relation \"q2\" already exists"),
        ),
        (
            "create temp table r2 (a int)",
            Some("42P07 relation \"r2\" already exists"),
        ),
        (
            "create temp sequence q2",
            Some("42P07 relation \"q2\" already exists"),
        ),
        (
            "create temp view w2 as select 1",
            Some("42P07 relation \"w2\" already exists"),
        ),
    ] {
        match want {
            None => {
                ok(&mut s, sql);
            }
            Some(want) => assert_eq!(err_detail(&mut s, sql).0, want, "{sql}"),
        }
    }
    assert_eq!(
        ok(
            &mut s,
            "select count(*) from pg_class where relname in ('r3', 'q3')"
        ),
        vec!["2"]
    );
    // gone with the session: the next session in its namespace finds none of them
    drop(s);
    let mut s = reconnect(&dir);
    assert_eq!(ok(&mut s, LISTED), Vec::<String>::new());
    ok(&mut s, "create temp table z (a int)");
    assert_eq!(
        ok(&mut s, "select pg_my_temp_schema()::regnamespace"),
        vec!["pg_temp_1"]
    );
    assert_eq!(ok(&mut s, LISTED), Vec::<String>::new());
}

#[test]
fn current_schemas_lists_the_sessions_temporary_namespace() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for (sql, want) in [
        (
            "select current_schemas(true), pg_typeof(current_schemas(true))",
            "{pg_catalog,public}|name[]",
        ),
        (
            "select (current_schemas(true))[1], pg_typeof((current_schemas(true))[1])",
            "pg_catalog|name",
        ),
        ("select current_schemas(null) is null", "t"),
        ("set search_path = public, pg_temp", ""),
        (
            "select current_schemas(true), current_schemas(false)",
            "{pg_catalog,public}|{public}",
        ),
        ("create temp table ct (a int)", ""),
        (
            "select current_schemas(true), current_schemas(false)",
            "{pg_catalog,public,pg_temp_1}|{public,pg_temp_1}",
        ),
        ("set search_path = public, pg_temp, pg_catalog", ""),
        (
            "select current_schemas(true)",
            "{public,pg_temp_1,pg_catalog}",
        ),
        ("reset search_path", ""),
        (
            "select current_schemas(true), current_schemas(false)",
            "{pg_temp_1,pg_catalog,public}|{public}",
        ),
        ("drop table ct", ""),
        // the namespace stays the session's past its objects
        (
            "select pg_my_temp_schema()::regnamespace, pg_typeof(pg_my_temp_schema()), \
             pg_typeof(pg_relation_filenode('pg_class'))",
            "pg_temp_1|oid|oid",
        ),
        (
            "select nspname from pg_namespace where oid = pg_my_temp_schema()",
            "pg_temp_1",
        ),
        (
            "select current_schemas(true)",
            "{pg_temp_1,pg_catalog,public}",
        ),
    ] {
        assert_eq!(ok(&mut s, sql).join("\n"), want, "{sql}");
    }
    // another session has made none
    let mut other = reconnect(&dir);
    assert_eq!(
        ok(&mut other, "select current_schemas(true)"),
        vec!["{pg_catalog,public}"]
    );
}

/// A key another transaction holds uncommitted in `public.uw` is waited
/// for by a session with a temporary `uw`, then refused (23505), as on
/// PostgreSQL 18.6: the session looked the key up in its temporary table,
/// did not wait, and both rows committed under one primary key.
#[test]
fn a_temporary_namesake_still_waits_for_public_ts_uncommitted_key() {
    let dir = unique_dir();
    let (child, mut a) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create table uw (id int primary key)",
        "begin",
        "insert into uw values (1)",
    ] {
        ok(&mut a, sql);
    }
    let mut b = reconnect(&dir);
    ok(&mut b, "create temp table uw (id int)");
    let waiter = std::thread::spawn(move || {
        let started = std::time::Instant::now();
        let e = err_detail(&mut b, "insert into public.uw values (1)").0;
        (e, started.elapsed())
    });
    std::thread::sleep(std::time::Duration::from_millis(800));
    ok(&mut a, "commit");
    let (e, waited) = waiter.join().unwrap();
    assert_eq!(
        e,
        "23505 duplicate key value violates unique constraint \"uw_pkey\""
    );
    assert!(
        waited >= std::time::Duration::from_millis(700),
        "{waited:?}"
    );
    assert_eq!(ok(&mut a, "select count(*) from public.uw"), vec!["1"]);
}

/// A view over a temporary table, and one made in `pg_temp`, go with the
/// session, as on PostgreSQL 18.6: SPG kept the first as a permanent view
/// over a relation that was gone, past the session and a restart.
#[test]
fn a_view_over_a_temporary_table_goes_with_the_session() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create temp table ta (id int)",
        "create view v1 as select * from ta",
        "create table pg_temp.tb (id int)",
        "create view pg_temp.v2 as select 1 as one",
    ] {
        ok(&mut s, sql);
    }
    let listed = "select string_agg(relname || ':' || relpersistence::text, ' ' order by relname) \
                  from pg_class where relname in ('ta', 'tb', 'v1', 'v2')";
    assert_eq!(ok(&mut s, listed), vec!["ta:t tb:t v1:t v2:t"]);
    drop(s);
    let mut s = reconnect(&dir);
    assert_eq!(
        ok(
            &mut s,
            "select count(*) from pg_class where relname in ('ta', 'tb', 'v1', 'v2')"
        ),
        vec!["0"]
    );
}

/// A CREATE TEMP TABLE refused for want of TEMPORARY points at the table's
/// name, as PostgreSQL 18.6 does (position 19 in `create temp table t0 …`);
/// a temporary sequence's or view's refusal has no position there either.
#[test]
fn a_refused_temporary_table_points_at_its_name() {
    use crate::e2e_error_position_900::{field, query};
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create role r9r login",
        "revoke temporary on database spg from public",
        "set role r9r",
    ] {
        ok(&mut s, sql);
    }
    let err = |s: &mut std::net::TcpStream, sql: &str| {
        let msgs = query(s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        (field(&e.body, b'M'), field(&e.body, b'P'))
    };
    assert_eq!(
        err(&mut s, "create temp table t0 (a int)"),
        (
            Some("permission denied to create temporary tables in database \"spg\"".into()),
            Some("19".into())
        )
    );
    assert_eq!(err(&mut s, "create temp sequence s0").1, None);
}
