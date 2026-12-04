//! 9.2.0 — an `oid[]` column holding a value checkpoints. Its value is
//! kept as a bigint array, the column type alone names it `oid[]`, and the
//! checkpoint's encoder, which writes every value by its column's type,
//! had no arm for that pair: every CHECKPOINT panicked and dropped the
//! session, and the released build's whole server exited. The other array
//! types whose element is an object identifier are written, checkpointed
//! and read back across a kill the same way.

use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

/// (table, column type, literal, `a|pg_typeof(a)` as PostgreSQL 18 answers)
const CASES: &[(&str, &str, &str, &str)] = &[
    ("to1", "oid[]", "'{1,2}'", "{1,2}|oid[]"),
    (
        "trc",
        "regclass[]",
        "'{pg_class,pg_type}'",
        "{pg_class,pg_type}|regclass[]",
    ),
    (
        "trt",
        "regtype[]",
        "'{int4,text}'",
        "{integer,text}|regtype[]",
    ),
    (
        "trp",
        "regproc[]",
        "'{now,version}'",
        "{now,version}|regproc[]",
    ),
    (
        "trpd",
        "regprocedure[]",
        r#"'{"now()","abs(integer)"}'"#,
        "{now(),abs(integer)}|regprocedure[]",
    ),
    ("tro", "regoper[]", r#"'{"||/"}'"#, "{||/}|regoper[]"),
    (
        "trop",
        "regoperator[]",
        r#"'{"+(integer,integer)"}'"#,
        r#"{"+(integer,integer)"}|regoperator[]"#,
    ),
    (
        "trn",
        "regnamespace[]",
        "'{pg_catalog,public}'",
        "{pg_catalog,public}|regnamespace[]",
    ),
    (
        "trcf",
        "regconfig[]",
        "'{english,simple}'",
        "{english,simple}|regconfig[]",
    ),
    (
        "trd",
        "regdictionary[]",
        "'{simple}'",
        "{simple}|regdictionary[]",
    ),
    ("tx", "xid[]", "'{1,2}'", "{1,2}|xid[]"),
    ("trr", "regrole[]", "'{oa_role}'", "{oa_role}|regrole[]"),
    (
        "trco",
        "regcollation[]",
        r#"'{"\"C\"","\"POSIX\""}'"#,
        r#"{"\"C\"","\"POSIX\""}|regcollation[]"#,
    ),
    ("tc", "cid[]", "'{1,2}'", "{1,2}|cid[]"),
    (
        "tt",
        "tid[]",
        r#"'{"(0,1)","(2,3)"}'"#,
        r#"{"(0,1)","(2,3)"}|tid[]"#,
    ),
    ("tiv", "int2vector", "'1 2'", "1 2|int2vector"),
    ("tov", "oidvector", "'1 2'", "1 2|oidvector"),
];

fn read(s: &mut std::net::TcpStream, table: &str) -> String {
    one(
        s,
        &format!("SELECT a::text || '|' || pg_typeof(a)::text FROM {table}"),
    )
}

#[test]
fn each_object_identifier_array_checkpoints_after_a_write() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    ok(&mut s, "CREATE ROLE oa_role");
    for (table, ty, lit, want) in CASES {
        ok(&mut s, &format!("CREATE TABLE {table} (a {ty})"));
        ok(&mut s, &format!("INSERT INTO {table} VALUES ({lit})"));
        ok(&mut s, "CHECKPOINT");
        assert_eq!(read(&mut s, table), *want, "{ty}");
    }
    let mut child = across_restarts(&dir, child, |s| {
        for (table, ty, _, want) in CASES {
            assert_eq!(read(s, table), *want, "{ty}");
        }
    });
    let _ = child.kill();
    let _ = child.wait();
}

/// Every way a value reaches an `oid[]` column: a literal, an ARRAY of
/// integers, a cast int[] or bigint[], an INSERT ... SELECT from an int[]
/// column and an UPDATE. Read live, after a kill that replays them, and
/// after a checkpoint and a kill.
#[test]
fn oid_array_rows_from_every_source_replay_and_checkpoint() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE to2 (a oid[])",
        "INSERT INTO to2 VALUES ('{1,2}')",
        "INSERT INTO to2 VALUES (ARRAY[3,4])",
        "INSERT INTO to2 VALUES (ARRAY[5,6]::int[])",
        "INSERT INTO to2 VALUES (ARRAY[7,8]::bigint[])",
        "CREATE TABLE ti (a int[])",
        "INSERT INTO ti VALUES ('{9,10}')",
        "INSERT INTO to2 SELECT a FROM ti",
        "UPDATE to2 SET a = ARRAY[11,12]::int[] WHERE a = '{3,4}'",
    ] {
        ok(&mut s, sql);
    }
    let rows =
        "SELECT string_agg(a::text || '|' || pg_typeof(a)::text, ',' ORDER BY a[1]) FROM to2";
    let want = "{1,2}|oid[],{5,6}|oid[],{7,8}|oid[],{9,10}|oid[],{11,12}|oid[]";
    assert_eq!(one(&mut s, rows), want);
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(one(s, rows), want);
    });
    let _ = child.kill();
    let _ = child.wait();
}
