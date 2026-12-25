//! A statement that answers rows and writes, sent with bind parameters, is
//! logged with their values: SPG logged a SELECT with its `$1`, so what it
//! wrote was gone after a crash, and with it the rest of its transaction.
//! The rows expected are PostgreSQL 18.6's.

use std::net::TcpStream;

use crate::common::{connect_to, wal_record_bytes};
use crate::e2e_pg_extended::{
    PgMessage, cells, read_until_ready, send_bind_text, send_execute, send_msg, send_parse,
    send_query, send_sync,
};
use crate::e2e_table_locks_920::unique_dir;
use crate::e2e_wal_quarantine_visible_920::{start_logged, startup_line};

/// The rows of `msgs`, or the error they carry.
fn answer(msgs: &[PgMessage]) -> Result<Vec<String>, String> {
    if let Some(e) = msgs.iter().find(|m| m.ty == b'E') {
        let field = |k: u8| {
            (e.body.split(|b| *b == 0))
                .find(|f| f.first() == Some(&k))
                .map(|f| String::from_utf8_lossy(&f[1..]).into_owned())
                .unwrap_or_default()
        };
        return Err(format!("{} {}", field(b'C'), field(b'M')));
    }
    Ok((msgs.iter().filter(|m| m.ty == b'D'))
        .map(|m| {
            (cells(&m.body).into_iter())
                .map(|c| c.map_or("NULL".into(), |c| String::from_utf8(c).unwrap()))
                .collect::<Vec<_>>()
                .join("|")
        })
        .collect())
}

pub(crate) fn try_simple(s: &mut TcpStream, sql: &str) -> Result<Vec<String>, String> {
    send_query(s, sql);
    answer(&read_until_ready(s))
}

pub(crate) fn simple(s: &mut TcpStream, sql: &str) -> Vec<String> {
    try_simple(s, sql).unwrap_or_else(|e| panic!("{sql}: {e}"))
}

pub(crate) fn try_bound(
    s: &mut TcpStream,
    sql: &str,
    params: &[&str],
) -> Result<Vec<String>, String> {
    send_parse(s, "", sql);
    send_bind_text(s, "", "", params);
    send_execute(s, "");
    send_sync(s);
    answer(&read_until_ready(s))
}

pub(crate) fn open_as(addr: &str, user: &str) -> TcpStream {
    use std::io::Write;
    let mut s = connect_to(addr);
    (s.set_read_timeout(Some(std::time::Duration::from_secs(60)))).unwrap();
    let mut body = 196_608u32.to_be_bytes().to_vec();
    body.extend_from_slice(format!("user\0{user}\0\0").as_bytes());
    s.write_all(&(body.len() as u32 + 4).to_be_bytes()).unwrap();
    s.write_all(&body).unwrap();
    let ready = read_until_ready(&mut s);
    assert!(ready.iter().all(|m| m.ty != b'E'), "{user} is let in");
    s
}

/// What a case needs, `#` its number.
pub(crate) const SETUP: &[&str] = &[
    "CREATE TABLE t# (id int, v int)",
    "INSERT INTO t# VALUES (1, 10), (2, 20)",
    "CREATE TABLE k# (a int)",
    "CREATE SEQUENCE s#",
    "CREATE FUNCTION f#(x int) RETURNS int LANGUAGE sql AS \
     $$ INSERT INTO k# VALUES (x) RETURNING a $$",
    "CREATE FUNCTION p#(x int) RETURNS int LANGUAGE plpgsql AS \
     $$ BEGIN UPDATE t# SET v = v + x; RETURN x; END $$",
];

/// All a case can have written.
pub(crate) const STATE: &str = "SELECT (SELECT string_agg(id || ':' || v, ' ' ORDER BY id) FROM t#), \
     (SELECT string_agg(a::text, ' ' ORDER BY a) FROM k#), last_value, is_called FROM s#";

struct Case {
    sql: &'static str,
    params: &'static [&'static str],
    rows: &'static [&'static str],
    state: &'static str,
}

const fn case(
    sql: &'static str,
    params: &'static [&'static str],
    rows: &'static [&'static str],
    state: &'static str,
) -> Case {
    Case {
        sql,
        params,
        rows,
        state,
    }
}

const BOUND: &[Case] = &[
    case(
        "WITH w AS (UPDATE t# SET v = v + $1::int RETURNING v) SELECT v FROM w ORDER BY v",
        &["1"],
        &["11", "21"],
        "1:11 2:21|NULL|1|f",
    ),
    case(
        "WITH w AS (UPDATE t# SET v = v + $1::int RETURNING v) SELECT 1",
        &["1"],
        &["1"],
        "1:11 2:21|NULL|1|f",
    ),
    case(
        "WITH w AS (DELETE FROM t# WHERE id >= $1::int RETURNING id) SELECT id FROM w",
        &["2"],
        &["2"],
        "1:10|NULL|1|f",
    ),
    case(
        "WITH w AS (MERGE INTO t# USING (VALUES (1), (3)) AS n(id) ON t#.id = n.id \
         WHEN MATCHED THEN UPDATE SET v = t#.v + $1::int \
         WHEN NOT MATCHED THEN INSERT VALUES (n.id, $1::int) \
         RETURNING t#.v) SELECT v FROM w ORDER BY v",
        &["5"],
        &["5", "15"],
        "1:15 2:20 3:5|NULL|1|f",
    ),
    case(
        "WITH w AS (INSERT INTO t# VALUES (3, $1::int) RETURNING v) SELECT v FROM w",
        &["30"],
        &["30"],
        "1:10 2:20 3:30|NULL|1|f",
    ),
    case(
        "SELECT nextval($1::regclass)",
        &["s#"],
        &["1"],
        "1:10 2:20|NULL|1|t",
    ),
    case(
        "SELECT setval($1::regclass, $2::int)",
        &["s#", "50"],
        &["50"],
        "1:10 2:20|NULL|50|t",
    ),
    case("SELECT f#($1::int)", &["7"], &["7"], "1:10 2:20|7|1|f"),
    case(
        "SELECT * FROM f#($1::int)",
        &["8"],
        &["8"],
        "1:10 2:20|8|1|f",
    ),
    case("VALUES (f#($1::int))", &["9"], &["9"], "1:10 2:20|9|1|f"),
    case(
        "SELECT v FROM t# WHERE f#($1::int) > 0 AND id = 1",
        &["6"],
        &["10"],
        "1:10 2:20|6|1|f",
    ),
    case("SELECT p#($1::int)", &["2"], &["2"], "1:12 2:22|NULL|1|f"),
    // a read that names a call the log keeps, in a string
    case(
        "SELECT v, 'nextval(' FROM t# WHERE id = $1::int",
        &["1"],
        &["10|nextval("],
        "1:10 2:20|NULL|1|f",
    ),
];

const PLAIN: &[Case] = &[
    case(
        "WITH w AS (UPDATE t# SET v = v + 1 RETURNING v) SELECT v FROM w ORDER BY v",
        &[],
        &["11", "21"],
        "1:11 2:21|NULL|1|f",
    ),
    case(
        "WITH w AS (DELETE FROM t# WHERE id >= 2) SELECT 1",
        &[],
        &["1"],
        "1:10|NULL|1|f",
    ),
    case(
        "WITH w AS (INSERT INTO t# VALUES (3, 30) RETURNING v) SELECT v FROM w",
        &[],
        &["30"],
        "1:10 2:20 3:30|NULL|1|f",
    ),
    case("SELECT f#(13)", &[], &["13"], "1:10 2:20|13|1|f"),
    case("SELECT * FROM f#(14)", &[], &["14"], "1:10 2:20|14|1|f"),
    case("SELECT p#(2)", &[], &["2"], "1:12 2:22|NULL|1|f"),
    // the first row went out before the call was reached
    case(
        "SELECT id FROM t# WHERE id = 1 UNION ALL SELECT f#(15)",
        &[],
        &["1", "15"],
        "1:10 2:20|15|1|f",
    ),
];

/// Each case outside a block and in one beside an unrelated INSERT, then a
/// crash: what it answered and wrote, and that the start read every record.
fn each_survives_a_crash(cases: &[Case]) {
    let dir = unique_dir();
    let (guard, pg, _) = start_logged(&dir, &dir.join("start-1.log"), &[]);
    let mut s = open_as(&pg, "bench");
    simple(&mut s, "CREATE TABLE beside (n int)");
    let mut wrong = Vec::new();
    let mut want = Vec::new();
    for (i, c) in cases.iter().enumerate() {
        for block in [false, true] {
            let n = (2 * i + usize::from(block)).to_string();
            for q in SETUP {
                simple(&mut s, &q.replace('#', &n));
            }
            let sql = c.sql.replace('#', &n);
            let params: Vec<String> = c.params.iter().map(|p| p.replace('#', &n)).collect();
            let params: Vec<&str> = params.iter().map(String::as_str).collect();
            if block {
                simple(&mut s, "BEGIN");
                simple(&mut s, &format!("INSERT INTO beside VALUES ({n})"));
            }
            let got = try_bound(&mut s, &sql, &params);
            if block {
                simple(&mut s, "COMMIT");
            }
            let rows: Vec<String> = c.rows.iter().map(ToString::to_string).collect();
            if got != Ok(rows) {
                wrong.push(format!("{sql} block={block} answered {got:?}"));
            }
            want.push((STATE.replace('#', &n), c.state, sql, block, n));
        }
    }
    let mut check = |s: &mut TcpStream, when: &str| {
        for (state, want, sql, block, n) in &want {
            let got = simple(s, state);
            if got != [*want] {
                wrong.push(format!(
                    "{when}: {sql} block={block} left {got:?}, not {want}"
                ));
            }
            let beside = simple(s, &format!("SELECT count(*) FROM beside WHERE n = {n}"));
            if *block && beside != ["1"] {
                wrong.push(format!("{when}: {sql} took the INSERT beside it along"));
            }
        }
    };
    check(&mut s, "live");
    drop(s);
    drop(guard);
    let log = dir.join("start-2.log");
    let (_guard, pg, _) = start_logged(&dir, &log, &[]);
    let mut s = open_as(&pg, "bench");
    check(&mut s, "after a crash");
    let line = startup_line(&log);
    if !line.contains("quarantined 0 ") {
        wrong.push(line);
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_bound_select_that_writes_is_there_after_a_crash() {
    each_survives_a_crash(BOUND);
}

/// Without parameters such a statement took the road of a read, which
/// refused it.
#[test]
fn a_prepared_select_that_writes_runs_and_is_there_after_a_crash() {
    each_survives_a_crash(PLAIN);
}

/// A prepared `SELECT … FOR UPDATE` without parameters took the road of a
/// read too, which asks for no lock.
#[test]
fn a_prepared_select_for_update_finds_a_locked_row() {
    let dir = unique_dir();
    let (_guard, pg, _) = start_logged(&dir, &dir.join("start-1.log"), &[]);
    let (mut a, mut b) = (open_as(&pg, "bench"), open_as(&pg, "bench"));
    simple(&mut a, "CREATE TABLE t (id int, v int)");
    simple(&mut a, "INSERT INTO t VALUES (1, 10)");
    simple(&mut a, "BEGIN");
    simple(&mut a, "SELECT v FROM t WHERE id = 1 FOR UPDATE");
    let sql = "SELECT v FROM t WHERE id = 1 FOR UPDATE NOWAIT";
    let refused = "55P03 could not obtain lock on row in relation \"t\"";
    assert_eq!(try_bound(&mut b, sql, &[]), Err(refused.to_string()));
    simple(&mut a, "COMMIT");
    assert_eq!(try_bound(&mut b, sql, &[]), Ok(vec!["10".to_string()]));
}

/// A read logs nothing, with parameters or without, in a block or not.
#[test]
fn a_bound_read_writes_no_record() {
    let dir = unique_dir();
    let (_guard, pg, _) = start_logged(&dir, &dir.join("start-1.log"), &[]);
    let mut s = open_as(&pg, "bench");
    for q in SETUP {
        simple(&mut s, &q.replace('#', ""));
    }
    simple(
        &mut s,
        "CREATE FUNCTION twice(x int) RETURNS int LANGUAGE sql AS 'SELECT x * 2'",
    );
    simple(&mut s, "SET synchronous_commit = on");
    let bytes = || wal_record_bytes(&dir.join("d.wal"));
    let before = bytes();
    for (sql, params, want) in [
        ("SELECT v FROM t WHERE id = $1::int", &["1"][..], "10"),
        ("SELECT v FROM t WHERE id = 1", &[], "10"),
        (
            "WITH w AS (SELECT v + $1::int AS v FROM t WHERE id = 1) SELECT v FROM w",
            &["1"],
            "11",
        ),
        (
            "WITH w AS (SELECT v FROM t WHERE id = 1) SELECT v FROM w",
            &[],
            "10",
        ),
        ("SELECT twice($1::int)", &["4"], "8"),
        ("SELECT twice(5)", &[], "10"),
        ("VALUES ($1::int)", &["4"], "4"),
    ] {
        for block in [false, true] {
            if block {
                simple(&mut s, "BEGIN");
            }
            let got = try_bound(&mut s, sql, params);
            if block {
                simple(&mut s, "COMMIT");
            }
            assert_eq!(got, Ok(vec![want.to_string()]), "{sql}");
            assert_eq!(bytes(), before, "{sql} block={block} was logged");
        }
    }
    try_bound(&mut s, "SELECT f($1::int)", &["1"]).unwrap();
    assert!(bytes() > before, "the log's length shows a write");
}

/// An account of the `readonly` tier writes through no protocol: the
/// extended one took a SELECT for a read whatever it did.
#[test]
fn a_readonly_account_writes_nothing_through_a_prepared_select() {
    let dir = unique_dir();
    let hba = dir.join("hba.conf");
    std::fs::write(&hba, "host all all 127.0.0.1/32 trust\n").unwrap();
    let env = [
        ("SPG_HBA_FILE", hba.to_str().unwrap()),
        ("SPG_ADMIN_USER", "bench"),
    ];
    let (_guard, pg, _) = start_logged(&dir, &dir.join("start-1.log"), &env);
    let mut admin = open_as(&pg, "bench");
    for q in SETUP {
        simple(&mut admin, &q.replace('#', ""));
    }
    for q in [
        "CREATE FUNCTION twice(x int) RETURNS int LANGUAGE sql AS 'SELECT x * 2'",
        "CREATE USER 'reader' WITH PASSWORD 'pw' ROLE 'readonly'",
        "GRANT UPDATE ON t TO reader",
        "GRANT INSERT ON k TO reader",
        "GRANT USAGE, UPDATE ON SEQUENCE s TO reader",
    ] {
        simple(&mut admin, q);
    }
    let state = STATE.replace('#', "");
    let before = simple(&mut admin, &state);
    let mut s = open_as(&pg, "reader");
    let mut wrong = Vec::new();
    for (sql, plain, param) in [
        (
            "WITH w AS (UPDATE t SET v = v + ?::int RETURNING v) SELECT v FROM w",
            "1",
            "1",
        ),
        ("SELECT nextval(?::regclass)", "'s'", "s"),
        ("SELECT nextval (?::regclass)", "'s'", "s"),
        ("SELECT setval(?::regclass, 50)", "'s'", "s"),
        ("SELECT f(?::int)", "3", "3"),
        ("SELECT * FROM f(?::int)", "3", "3"),
        ("SELECT p(?::int)", "3", "3"),
        ("SELECT lo_create(?::oid)", "4343", "4343"),
        ("SELECT v FROM t WHERE id = ?::int FOR UPDATE", "1", "1"),
    ] {
        let answers = [
            try_bound(&mut s, &sql.replace('?', "$1"), &[param]),
            try_bound(&mut s, &sql.replace('?', plain), &[]),
            try_simple(&mut s, &sql.replace('?', plain)),
        ];
        for a in answers {
            if a.is_ok() {
                wrong.push(format!("{sql} answered {a:?}"));
            }
        }
        let now = simple(&mut admin, &state);
        if now != before {
            wrong.push(format!("{sql} left {now:?}"));
        }
        let made = "SELECT count(*) FROM pg_largeobject_metadata";
        if simple(&mut admin, made) != ["0"] {
            wrong.push(format!("{sql} made a large object"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    // and still reads
    for (sql, params, want) in [
        ("SELECT v FROM t WHERE id = $1::int", &["1"][..], "10"),
        (
            "WITH w AS (SELECT v + $1::int AS v FROM t WHERE id = 1) SELECT v FROM w",
            &["1"],
            "11",
        ),
        ("SELECT twice($1::int)", &["4"], "8"),
        ("SELECT twice(4)", &[], "8"),
        ("SELECT twice(v) FROM t WHERE id = 1", &[], "20"),
    ] {
        assert_eq!(
            try_bound(&mut s, sql, params),
            Ok(vec![want.to_string()]),
            "{sql}"
        );
    }
    // a row limit answers in parts, as for any account
    send_parse(
        &mut s,
        "",
        "SELECT twice(id) FROM t WHERE id >= $1::int ORDER BY id",
    );
    send_bind_text(&mut s, "", "", &["1"]);
    for _ in 0..2 {
        send_msg(&mut s, b'E', b"\0\0\0\0\x01");
    }
    send_sync(&mut s);
    assert_eq!(
        answer(&read_until_ready(&mut s)),
        Ok(vec!["2".into(), "4".into()])
    );
}
