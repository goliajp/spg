//! 9.2.0 — CHECK, OPTIMIZE, REPAIR and CHECKSUM TABLE as MySQL 9.7.4
//! answers them: one result set for every name written, with the options
//! of each, for a view, a temporary table, a name that does not exist, a
//! table another account owns and one `LOCK TABLES` does not cover. All but
//! CHECKSUM commit the open transaction.

use std::net::TcpStream;

use crate::e2e_mysql_privacy_920::{login, set_up};
use crate::e2e_mysqlwire_column_meta_920::defs;
use crate::e2e_mysqlwire_query::{
    auth_open_mode, err_of, err_parts, exec_ok, query_rows, query_scalar, spawn,
};
use crate::e2e_mysqlwire_stmt::{read_packet, send_prepare};
use crate::e2e_table_locks_920::{ok, unique_dir};

const NO_REPAIR: &str = "note|The storage engine for the table doesn't support repair";
const RECREATED: &str = "note|Table does not support optimize, doing recreate + analyze instead";
const OK: &str = "status|OK";
const FAILED: &str = "status|Operation failed";

fn lines(s: &mut TcpStream, sql: &str) -> Vec<String> {
    let cell = |c: Option<String>| c.unwrap_or_else(|| "NULL".into());
    let row = |r: Vec<Option<String>>| r.into_iter().map(cell).collect::<Vec<_>>().join("|");
    query_rows(s, sql).into_iter().map(row).collect()
}

/// `sql` answers `rows`, each `table|type|text` with the verb of `sql`.
fn says(s: &mut TcpStream, sql: &str, rows: &[(&str, &str)]) {
    let verb = sql.split(' ').next().unwrap().to_lowercase();
    let want: Vec<_> = rows
        .iter()
        .map(|(t, rest)| format!("{t}|{verb}|{rest}"))
        .collect();
    assert_eq!(lines(s, sql), want, "{sql}");
}

fn refused(s: &mut TcpStream, sql: &str, errno: u16, text: &str) {
    let (code, _, message) = err_of(s, sql);
    assert_eq!((code, message.as_str()), (errno, text), "{sql}");
}

fn database() -> (crate::common::ChildGuard, TcpStream) {
    let (guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    for sql in [
        "CREATE DATABASE d",
        "USE d",
        "CREATE TABLE a (i INT)",
        "INSERT INTO a VALUES (1)",
        "CREATE TABLE b (i INT)",
        "CREATE VIEW v AS SELECT i FROM a",
        "CREATE TABLE gone (i INT)",
        "CREATE VIEW broken AS SELECT i FROM gone",
        "DROP TABLE gone",
        "CREATE TEMPORARY TABLE tmp (i INT)",
    ] {
        exec_ok(&mut s, sql);
    }
    (guard, s)
}

#[test]
fn each_statement_answers_for_every_name_it_lists() {
    let (_guard, mut s) = database();
    let missing = "Error|Table 'd.nosuch' doesn't exist";
    let unknown = "Error|Unknown database 'nodb'";
    let not_base = "Error|'d.v' is not BASE TABLE";
    let invalid = "Error|View 'd.broken' references invalid table(s) or column(s) or function(s) \
                   or definer/invoker of view lack rights to use them";
    for sql in [
        "CHECK TABLE a, nosuch, tmp, v",
        "CHECK TABLES a, d.nosuch, tmp, d.v QUICK FAST MEDIUM EXTENDED CHANGED FOR UPGRADE",
    ] {
        let rows = [
            ("d.a", OK),
            ("d.nosuch", missing),
            ("d.nosuch", FAILED),
            ("d.tmp", OK),
            ("d.v", OK),
        ];
        says(&mut s, sql, &rows);
    }
    let corrupt = "error|Corrupt";
    let rows = [
        ("d.broken", invalid),
        ("d.broken", corrupt),
        ("nodb.t", unknown),
        ("nodb.t", corrupt),
    ];
    says(&mut s, "CHECK TABLE broken, nodb.t", &rows);
    assert_eq!(lines(&mut s, "SHOW WARNINGS"), [""; 0]);
    for sql in [
        "REPAIR TABLE a, nosuch, tmp, v",
        "REPAIR LOCAL TABLES a, nosuch, tmp, v QUICK EXTENDED USE_FRM",
    ] {
        let rows = [
            ("d.a", NO_REPAIR),
            ("d.nosuch", missing),
            ("d.nosuch", FAILED),
            ("d.tmp", NO_REPAIR),
            ("d.v", not_base),
            ("d.v", FAILED),
        ];
        says(&mut s, sql, &rows);
    }
    for sql in [
        "OPTIMIZE TABLE a, nosuch, v",
        "OPTIMIZE NO_WRITE_TO_BINLOG TABLES a, nosuch, v",
    ] {
        let rows = [
            ("d.a", RECREATED),
            ("d.a", OK),
            ("d.nosuch", missing),
            ("d.nosuch", FAILED),
            ("d.v", not_base),
            ("d.v", FAILED),
        ];
        says(&mut s, sql, &rows);
    }
    assert_eq!(lines(&mut s, "SHOW WARNINGS"), [""; 0]);
}

#[test]
fn checksum_table_answers_null_and_an_error_condition_for_no_base_table() {
    let (_guard, mut s) = database();
    assert_eq!(
        lines(
            &mut s,
            "CHECKSUM TABLE a, b, nosuch, v, nodb.t, tmp EXTENDED"
        ),
        [
            "d.a|3459908756",
            "d.b|0",
            "d.nosuch|NULL",
            "d.v|NULL",
            "nodb.t|NULL",
            "d.tmp|0"
        ]
    );
    assert_eq!(
        lines(&mut s, "SHOW WARNINGS"),
        [
            "Error|1146|Table 'd.nosuch' doesn't exist",
            "Error|1347|'d.v' is not BASE TABLE",
            "Error|1049|Unknown database 'nodb'",
        ]
    );
    assert_eq!(lines(&mut s, "CHECKSUM TABLES a QUICK"), ["d.a|NULL"]);
    assert_eq!(lines(&mut s, "SHOW WARNINGS"), [""; 0]);
}

#[test]
fn the_answers_are_typed_as_mysql_types_them() {
    let (_guard, mut s) = database();
    for sql in ["CHECK TABLE a", "REPAIR TABLE a", "OPTIMIZE TABLE a"] {
        assert_eq!(
            defs(&mut s, sql),
            [
                ("Table".to_string(), 45, 512, 0xfd, 0, 31),
                ("Op".to_string(), 45, 40, 0xfd, 0, 31),
                ("Msg_type".to_string(), 45, 40, 0xfd, 0, 31),
                ("Msg_text".to_string(), 45, 1_572_864, 0xfa, 0, 31),
            ],
            "{sql}"
        );
    }
    assert_eq!(
        defs(&mut s, "CHECKSUM TABLE a"),
        [
            ("Table".to_string(), 45, 1536, 0xfd, 0, 31),
            ("Checksum".to_string(), 63, 22, 0x08, 0x80, 0),
        ]
    );
    // the prepared protocol has no CHECK TABLE; the others prepare
    send_prepare(&mut s, "CHECK TABLE a");
    let (errno, _, message) = err_parts(&read_packet(&mut s).1);
    let unsupported = "This command is not supported in the prepared statement protocol yet";
    assert_eq!((errno, message.as_str()), (1295, unsupported));
    for sql in [
        "REPAIR TABLE a",
        "OPTIMIZE TABLE a",
        "CHECKSUM TABLE a",
        "ANALYZE TABLE a",
    ] {
        send_prepare(&mut s, sql);
        let (_, reply) = read_packet(&mut s);
        // no columns and no parameters are announced
        assert_eq!((reply[0], &reply[5..9]), (0, &[0u8; 4][..]), "{sql}");
    }
}

#[test]
fn what_is_no_option_of_a_statement_is_a_syntax_error() {
    let (_guard, mut s) = database();
    for sql in [
        "CHECK LOCAL TABLE a",
        "CHECKSUM LOCAL TABLE a",
        "CHECKSUM TABLE a QUICK EXTENDED",
        "CHECK TABLE a USE_FRM",
        "CHECK TABLE a FOR",
        "REPAIR TABLE a FAST",
        "OPTIMIZE TABLE a QUICK",
        "REPAIR TABLE",
        "CHECK TABLE a,",
        "REPAIR a",
    ] {
        assert_eq!(err_of(&mut s, sql).0, 1064, "{sql}");
    }
}

#[test]
fn only_checksum_leaves_the_transaction_open() {
    let (_guard, mut s) = database();
    for (n, sql) in [
        "CHECK TABLE b",
        "REPAIR TABLE nosuch",
        "OPTIMIZE TABLE a",
        "ANALYZE TABLE nosuch",
    ]
    .into_iter()
    .enumerate()
    {
        exec_ok(&mut s, "START TRANSACTION");
        exec_ok(&mut s, "INSERT INTO b VALUES (7)");
        query_rows(&mut s, sql);
        exec_ok(&mut s, "ROLLBACK");
        assert_eq!(
            query_scalar(&mut s, "SELECT count(*) FROM b"),
            (n + 1).to_string(),
            "{sql}"
        );
    }
    exec_ok(&mut s, "START TRANSACTION");
    exec_ok(&mut s, "INSERT INTO a VALUES (2)");
    assert_eq!(lines(&mut s, "CHECKSUM TABLE a"), ["d.a|2865344526"]);
    // one table named twice is refused before anything is committed
    for sql in [
        "CHECK TABLE a, d.a",
        "OPTIMIZE TABLE a, b, a",
        "CHECKSUM TABLE a, a",
    ] {
        refused(&mut s, sql, 1066, "Not unique table/alias: 'a'");
    }
    exec_ok(&mut s, "ROLLBACK");
    assert_eq!(lines(&mut s, "CHECKSUM TABLE a"), ["d.a|3459908756"]);
}

#[test]
fn the_system_views_are_checked_and_not_maintained() {
    let (_guard, mut s) = database();
    says(
        &mut s,
        "CHECK TABLE information_schema.tables",
        &[("information_schema.TABLES", OK)],
    );
    let sql = "CHECKSUM TABLE information_schema.tables";
    assert_eq!(lines(&mut s, sql), ["information_schema.TABLES|NULL"]);
    for sql in [
        "CHECK TABLE information_schema.nosuch",
        "CHECKSUM TABLE information_schema.nosuch",
    ] {
        refused(
            &mut s,
            sql,
            1109,
            "Unknown table 'NOSUCH' in information_schema",
        );
    }
    for verb in ["ANALYZE", "OPTIMIZE", "REPAIR"] {
        let sql = format!("{verb} TABLE information_schema.tables");
        assert_eq!(err_of(&mut s, &sql).0, 1044, "{sql}");
    }
}

#[test]
fn a_table_lock_tables_does_not_cover_fails_in_its_row() {
    let (_guard, mut s) = database();
    exec_ok(&mut s, "LOCK TABLES a READ");
    let unlocked = "Error|Table 'b' was not locked with LOCK TABLES";
    let read_only = "Error|Table 'a' was locked with a READ lock and can't be updated";
    let rows = [
        ("d.a", OK),
        ("d.b", unlocked),
        ("d.b", FAILED),
        ("d.tmp", OK),
    ];
    says(&mut s, "CHECK TABLE a, b, tmp", &rows);
    assert_eq!(lines(&mut s, "SHOW WARNINGS"), [""; 0]);
    says(&mut s, "ANALYZE TABLE a, b, tmp", &rows);
    says(
        &mut s,
        "OPTIMIZE TABLE a",
        &[("d.a", read_only), ("d.a", FAILED)],
    );
    says(
        &mut s,
        "REPAIR TABLE a, tmp",
        &[("d.a", read_only), ("d.a", FAILED), ("d.tmp", NO_REPAIR)],
    );
    assert_eq!(
        lines(&mut s, "CHECKSUM TABLE a, b"),
        ["d.a|3459908756", "d.b|NULL"]
    );
    let warned = ["Error|1100|Table 'b' was not locked with LOCK TABLES"];
    assert_eq!(lines(&mut s, "SHOW WARNINGS"), warned);
    exec_ok(&mut s, "UNLOCK TABLES");
    says(&mut s, "REPAIR TABLE a", &[("d.a", NO_REPAIR)]);
}

#[test]
fn an_account_maintains_only_what_its_privileges_reach() {
    let (_guard, mut pg, addr) = set_up();
    for sql in [
        "CREATE TABLE guarded (i int)",
        "GRANT SELECT ON guarded TO a",
        "ALTER TABLE guarded ENABLE ROW LEVEL SECURITY",
        "CREATE TABLE shut (i int)",
        "GRANT SELECT ON shut TO a",
    ] {
        ok(&mut pg, sql);
    }
    let mut su = login(&addr, "su");
    for sql in [
        "CREATE DATABASE d",
        "USE d",
        "CREATE TABLE both (i INT, j INT)",
        "CREATE TABLE ins (i INT)",
        "CREATE TABLE sel (i INT, j INT)",
        "CREATE TABLE none (i INT)",
        "GRANT SELECT, INSERT ON both TO a",
        "GRANT INSERT ON ins TO a",
        "GRANT SELECT (j) ON sel TO a",
    ] {
        exec_ok(&mut su, sql);
    }
    let mut a = login(&addr, "a");
    // its policies hide every row from the account
    let (errno, _, message) = err_of(&mut a, "CHECKSUM TABLE guarded");
    assert_eq!(errno, 1142, "{message}");
    // nor does it read past a schema it may not use, as SELECT does not
    ok(&mut pg, "REVOKE USAGE ON SCHEMA public FROM PUBLIC");
    for sql in ["SELECT i FROM shut", "CHECKSUM TABLE shut"] {
        let (_, _, message) = err_of(&mut a, sql);
        assert_eq!(message, "permission denied for schema public", "{sql}");
    }
    ok(&mut pg, "GRANT USAGE ON SCHEMA public TO PUBLIC");
    exec_ok(&mut a, "USE d");
    // any privilege lets an account CHECK a table, a column's SELECT its CHECKSUM
    says(
        &mut a,
        "CHECK TABLE both, ins, sel",
        &[("d.both", OK), ("d.ins", OK), ("d.sel", OK)],
    );
    assert_eq!(
        lines(&mut a, "CHECKSUM TABLE both, sel"),
        ["d.both|0", "d.sel|0"]
    );
    says(&mut a, "REPAIR TABLE both", &[("d.both", NO_REPAIR)]);
    for (sql, privileges, table) in [
        ("CHECK TABLE both, none", "SELECT", "none"),
        ("CHECK TABLE nosuch", "SELECT", "nosuch"),
        ("CHECKSUM TABLE ins", "SELECT", "ins"),
        ("CHECKSUM TABLE nosuch", "SELECT", "nosuch"),
        ("REPAIR TABLE ins", "SELECT", "ins"),
        ("OPTIMIZE TABLE sel", "INSERT", "sel"),
        ("ANALYZE TABLE none", "SELECT, INSERT", "none"),
        ("OPTIMIZE TABLE both, nosuch", "SELECT, INSERT", "nosuch"),
    ] {
        let (errno, _, message) = err_of(&mut a, sql);
        assert_eq!(errno, 1142, "{sql}");
        assert!(
            message.starts_with(&format!("{privileges} command denied to user 'a'@")),
            "{sql}: {message}"
        );
        assert!(
            message.ends_with(&format!(" for table '{table}'")),
            "{sql}: {message}"
        );
    }
}

/// MySQL asks for SELECT and INSERT of both, and does the work then. The
/// account holds no MAINTAIN, which a PostgreSQL session asks for.
#[test]
fn optimize_and_analyze_do_the_work_for_an_account_mysql_lets_through() {
    let (_guard, mut pg, addr) = set_up();
    let counts = "SELECT relname, vacuum_count, analyze_count, n_mod_since_analyze \
                  FROM pg_stat_user_tables ORDER BY 1";
    for sql in [
        "CREATE TABLE analyzed (i int)",
        "CREATE TABLE optimized (i int)",
        "INSERT INTO analyzed VALUES (1), (2), (3)",
        "INSERT INTO optimized VALUES (1), (2), (3)",
        "DELETE FROM optimized WHERE i > 1",
        "GRANT SELECT, INSERT ON analyzed, optimized TO a",
        "SET ROLE a",
        "ANALYZE analyzed",
        "VACUUM ANALYZE optimized",
        "RESET ROLE",
    ] {
        ok(&mut pg, sql);
    }
    assert_eq!(ok(&mut pg, counts), ["analyzed|0|0|3", "optimized|0|0|5"]);
    let mut a = login(&addr, "a");
    let rows = [("spg.optimized", RECREATED), ("spg.optimized", OK)];
    says(&mut a, "OPTIMIZE TABLE optimized", &rows);
    says(&mut a, "ANALYZE TABLE analyzed", &[("spg.analyzed", OK)]);
    assert_eq!(ok(&mut pg, counts), ["analyzed|0|1|0", "optimized|1|1|0"]);
}

#[test]
fn none_of_them_is_written_to_the_log() {
    let dir = unique_dir();
    let wal = dir.join("d.wal");
    let start = || {
        let (child, addrs) = crate::common::ServerBuilder::new()
            .arg_path(&dir.join("d.spgdb"))
            .arg("-")
            .arg_path(&wal)
            .with_mysqlwire()
            .spawn();
        (crate::common::ChildGuard(child), addrs.mysqlwire.unwrap())
    };
    let (guard, addr) = start();
    let mut s = auth_open_mode(&addr);
    for sql in [
        "CREATE TABLE a (i INT)",
        "INSERT INTO a VALUES (1), (2)",
        "CREATE VIEW v AS SELECT i FROM a",
    ] {
        exec_ok(&mut s, sql);
    }
    let logged = crate::common::wal_record_bytes(&wal);
    assert!(logged > 0);
    for sql in [
        "CHECK TABLE a, v, nosuch EXTENDED",
        "REPAIR TABLE a, v, nosuch",
        "OPTIMIZE TABLE a, v, nosuch",
        "ANALYZE TABLE a, v, nosuch",
        "CHECKSUM TABLE a, v, nosuch",
    ] {
        query_rows(&mut s, sql);
        assert_eq!(crate::common::wal_record_bytes(&wal), logged, "{sql}");
    }
    drop((guard, s));
    let (_guard, addr) = start();
    let mut s = auth_open_mode(&addr);
    assert_eq!(lines(&mut s, "CHECKSUM TABLE a"), ["spg.a|2865344526"]);
}

/// CHECK takes a reader's lock, so a transaction that keeps maintenance off
/// a table does not hold it back; ANALYZE waits for that transaction.
#[test]
fn check_waits_for_no_lock_a_reader_does_not() {
    let (_guard, mut pg, addr) = set_up();
    let mut s = login(&addr, "su");
    exec_ok(&mut s, "CREATE TABLE t (i INT)");
    for sql in ["BEGIN", "LOCK TABLE t IN SHARE UPDATE EXCLUSIVE MODE"] {
        ok(&mut pg, sql);
    }
    exec_ok(&mut s, "SET lock_wait_timeout = 1");
    says(&mut s, "CHECK TABLE t", &[("spg.t", OK)]);
    // in a transaction it commits first and runs alone, under the same lock
    exec_ok(&mut s, "SET autocommit = 0");
    says(&mut s, "CHECK TABLE t", &[("spg.t", OK)]);
    exec_ok(&mut s, "SET autocommit = 1");
    let (errno, _, message) = err_of(&mut s, "ANALYZE TABLE t");
    assert_eq!(errno, 1205, "{message}");
    ok(&mut pg, "ROLLBACK");
}
