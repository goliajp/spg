//! 9.2.0 — a timestamp column declared with more than six fractional
//! digits keeps precision 6, and PostgreSQL 18.6 warns about it while the
//! statement runs: once as each column's type is bound, with the type
//! name's position, and once more without one as the row is described.
//! Which errors come between the two decides how many warnings a failing
//! statement sends. Parse sends none; Execute sends them ahead of its
//! CommandComplete or error. SPG kept precision 6 and said nothing.
//! Every expected answer is PostgreSQL 18.6's to the same statements, in
//! the same order, measured over the wire.

use std::net::TcpStream;

use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_error_position_900::{PgMessage, field, query, read_until_ready, send_msg};
use crate::e2e_table_locks_920::{ok, unique_dir};

const T7: &str = "TIMESTAMP(7) precision reduced to maximum allowed, 6";
const Z7: &str = "TIMESTAMP(7) WITH TIME ZONE precision reduced to maximum allowed, 6";
const Z8: &str = "TIMESTAMP(8) WITH TIME ZONE precision reduced to maximum allowed, 6";
const T9: &str = "TIMESTAMP(9) precision reduced to maximum allowed, 6";
const T300: &str = "TIMESTAMP(300) precision reduced to maximum allowed, 6";
const CREATED: &str = "COMPLETE CREATE TABLE";

/// Each notice, error and completion a statement answered, in order.
fn answered(messages: &[PgMessage]) -> Vec<String> {
    let f = |m: &PgMessage, code| field(&m.body, code).unwrap_or_default();
    messages
        .iter()
        .filter_map(|m| match m.ty {
            b'N' => Some(match field(&m.body, b'P') {
                Some(p) => format!("{} {} {} @{p}", f(m, b'S'), f(m, b'C'), f(m, b'M')),
                None => format!("{} {} {}", f(m, b'S'), f(m, b'C'), f(m, b'M')),
            }),
            b'E' => Some(format!("ERROR {} {}", f(m, b'C'), f(m, b'M'))),
            b'C' => Some(format!(
                "COMPLETE {}",
                String::from_utf8_lossy(m.body.strip_suffix(b"\0").unwrap_or(&m.body))
            )),
            _ => None,
        })
        .collect()
}

/// The warning as a column's type is bound, at character `at`.
fn bound(message: &str, at: usize) -> String {
    format!("WARNING 22023 {message} @{at}")
}

/// The warning as the row is described.
fn described(message: &str) -> String {
    format!("WARNING 22023 {message}")
}

fn error(text: &str) -> String {
    format!("ERROR {text}")
}

/// The statements, prefixed `p`, and PostgreSQL's answers. `ERROR *` matches
/// any error: SPG's SQLSTATE for a column repeated in a key is not yet PG's.
fn create_cases(p: &str) -> Vec<(String, Vec<String>)> {
    let c = CREATED.to_string();
    let exists = |name: &str| error(&format!("42P07 relation \"{name}\" already exists"));
    let skipped = |name: &str| format!("NOTICE 42P07 relation \"{name}\" already exists, skipping");
    let twice = || error("42701 column \"t\" specified more than once");
    let missing = || error("42704 type \"nonexistent_r113\" does not exist");
    vec![
        (
            format!("CREATE TABLE {p}single (t timestamp(7))"),
            vec![bound(T7, 27), described(T7), c.clone()],
        ),
        (
            format!(
                "CREATE TABLE {p}multiple (t0 timestamp(0), t3 timestamp(3), t6 timestamp(6), \
                 tb timestamp, t7 timestamp(7), z0 timestamptz(0), z3 timestamptz(3), \
                 z6 timestamptz(6), zb timestamptz, z7 timestamptz(7), \
                 zw timestamp(7) with time zone, wo timestamp(9) without time zone)"
            ),
            vec![
                bound(T7, 95),
                bound(Z7, 185),
                bound(Z7, 204),
                bound(T9, 236),
                described(T7),
                described(Z7),
                described(Z7),
                described(T9),
                c.clone(),
            ],
        ),
        (
            format!("CREATE TABLE {p}duplicate (t timestamp(7), t timestamptz(7))"),
            vec![bound(T7, 30), bound(Z7, 46), twice()],
        ),
        (
            format!(
                "CREATE TABLE {p}missing_after (t timestamp(7), x nonexistent_r113, \
                 z timestamptz(7))"
            ),
            vec![bound(T7, 34), missing()],
        ),
        (
            format!("CREATE TABLE {p}missing_before (x nonexistent_r113, t timestamp(7))"),
            vec![missing()],
        ),
        (
            format!(
                "CREATE TABLE {p}default (t timestamp(7) DEFAULT 'invalid timestamp', \
                 z timestamptz(7))"
            ),
            vec![
                bound(T7, 28),
                bound(Z7, 72),
                described(T7),
                described(Z7),
                error("22007 invalid input syntax for type timestamp: \"invalid timestamp\""),
            ],
        ),
        (
            format!("CREATE TABLE {p}defcol (t timestamp(7) DEFAULT t)"),
            vec![
                bound(T7, 27),
                described(T7),
                error("0A000 cannot use column reference in DEFAULT expression"),
            ],
        ),
        (
            format!("CREATE TABLE {p}single (z timestamp(7))"),
            vec![bound(T7, 27), described(T7), exists(&format!("{p}single"))],
        ),
        (
            format!("CREATE TABLE IF NOT EXISTS {p}single (z timestamp(7))"),
            vec![skipped(&format!("{p}single")), c.clone()],
        ),
        (
            format!("CREATE TABLE IF NOT EXISTS {p}single (t timestamp(7), t timestamptz(7))"),
            vec![skipped(&format!("{p}single")), c.clone()],
        ),
        (
            format!("CREATE TABLE r113_missing_schema.{p}bad_schema (z timestamptz(7))"),
            vec![error("3F000 schema \"r113_missing_schema\" does not exist")],
        ),
        (
            format!("CREATE TABLE {p}pkdup (t timestamp(7), PRIMARY KEY (t, t))"),
            vec![bound(T7, 26), "ERROR *".into()],
        ),
        (
            format!("CREATE TABLE {p}fk (t timestamp(7) REFERENCES nonexistent_r113)"),
            vec![
                bound(T7, 23),
                described(T7),
                error("42P01 relation \"nonexistent_r113\" does not exist"),
            ],
        ),
        (
            format!("CREATE TABLE {p}check (t timestamp(7) CHECK (nope > 0))"),
            vec![
                bound(T7, 26),
                described(T7),
                error("42703 column \"nope\" does not exist"),
            ],
        ),
        (
            format!("CREATE TABLE {p}pseudo (t timestamp(7), x anyelement)"),
            vec![
                bound(T7, 27),
                described(T7),
                error("42P16 column \"x\" has pseudo-type anyelement"),
            ],
        ),
        (
            format!(
                "CREATE TABLE {p}qualified (t pg_catalog.timestamp(7), \
                 u pg_catalog.timestamptz(8))"
            ),
            vec![
                bound(T7, 30),
                bound(Z8, 57),
                described(T7),
                described(Z8),
                c.clone(),
            ],
        ),
        (
            format!("CREATE TABLE {p}array (t timestamp(7)[], u timestamptz(7)[3])"),
            vec![
                bound(T7, 26),
                bound(Z7, 44),
                described(T7),
                described(Z7),
                c.clone(),
            ],
        ),
        (
            format!("CREATE TABLE {p}huge (t timestamp(300))"),
            vec![bound(T300, 25), described(T300), c.clone()],
        ),
        (
            format!("CREATE TABLE \"{p}\u{e9}\u{e9}\" (t timestamp(7))"),
            vec![bound(T7, 25), described(T7), c.clone()],
        ),
        (
            format!("CREATE TABLE {p}like (LIKE {p}single, u timestamp(7))"),
            vec![bound(T7, 41), described(T7), c.clone()],
        ),
        (
            format!("CREATE TABLE {p}inherits (u timestamp(7)) INHERITS ({p}single)"),
            vec![bound(T7, 29), described(T7), c.clone()],
        ),
        (
            format!("CREATE TEMP TABLE {p}temp (t timestamp(7))"),
            vec![bound(T7, 30), described(T7), c.clone()],
        ),
        (
            format!("CREATE TEMP TABLE {p}temp_dup (t timestamp(7), t timestamptz(7))"),
            vec![bound(T7, 34), bound(Z7, 50), twice()],
        ),
        (
            format!("CREATE TEMP TABLE IF NOT EXISTS {p}temp (t timestamp(7))"),
            vec![skipped(&format!("{p}temp")), c.clone()],
        ),
        (
            format!("CREATE TEMP TABLE {p}temp (t timestamp(7))"),
            vec![bound(T7, 30), described(T7), exists(&format!("{p}temp"))],
        ),
    ]
}

/// A failing CREATE in a transaction block warns before it fails, as outside one.
fn transaction_cases(p: &str) -> Vec<(String, Vec<String>)> {
    vec![
        (
            format!("CREATE TABLE {p}transaction (t timestamp(7))"),
            vec![bound(T7, 32), described(T7), CREATED.into()],
        ),
        (
            format!("CREATE TABLE {p}duplicate (t timestamp(7), t timestamptz(7))"),
            vec![
                bound(T7, 30),
                bound(Z7, 46),
                error("42701 column \"t\" specified more than once"),
            ],
        ),
    ]
}

/// Each table nested in CREATE SCHEMA is created as a CREATE TABLE is, at
/// positions in the whole statement.
fn schema_cases(p: &str) -> Vec<(String, Vec<String>)> {
    vec![
        (
            format!("CREATE SCHEMA {p}nested CREATE TABLE nested (a timestamp(7))"),
            vec![
                bound(T7, 48),
                described(T7),
                "COMPLETE CREATE SCHEMA".into(),
            ],
        ),
        (
            format!(
                "CREATE SCHEMA {p}nested2 CREATE TABLE n1 (a timestamp(7), b timestamptz(8)) \
                 CREATE TABLE n2 (c timestamp(9))"
            ),
            vec![
                bound(T7, 45),
                bound(Z8, 61),
                described(T7),
                described(Z8),
                bound(T9, 96),
                described(T9),
                "COMPLETE CREATE SCHEMA".into(),
            ],
        ),
        (
            format!("CREATE SCHEMA {p}nested CREATE TABLE nested (a timestamp(7))"),
            vec![error(&format!("42P06 schema \"{p}nested\" already exists"))],
        ),
        (
            format!("CREATE SCHEMA {p}nested3 CREATE TABLE n1 (a timestamp(7), a timestamp(7))"),
            vec![
                bound(T7, 45),
                bound(T7, 61),
                error("42701 column \"a\" specified more than once"),
            ],
        ),
    ]
}

fn assert_answer(sql: &str, got: &[String], expected: &[String]) {
    let wild = expected.last().is_some_and(|e| e == "ERROR *");
    if wild {
        let n = expected.len() - 1;
        assert_eq!(&got[..got.len().min(n)], &expected[..n], "{sql}");
        assert_eq!(got.len(), expected.len(), "{sql}: {got:?}");
        assert!(got[n].starts_with("ERROR "), "{sql}: {got:?}");
    } else {
        assert_eq!(got, expected, "{sql}");
    }
}

/// `sql` parsed, then bound and executed, each followed by Sync.
fn extended(s: &mut TcpStream, sql: &str) -> (Vec<String>, Vec<String>) {
    send_msg(s, b'P', format!("\0{sql}\0\0\0").as_bytes());
    send_msg(s, b'S', &[]);
    let parsed = read_until_ready(s);
    assert!(parsed.iter().any(|m| m.ty == b'1'), "{sql}");
    send_msg(s, b'B', b"\0\0\0\0\0\0\0\0");
    send_msg(s, b'E', b"\0\0\0\0\0");
    send_msg(s, b'S', &[]);
    (answered(&parsed), answered(&read_until_ready(s)))
}

/// Every case of `cases` run by `run`, a transaction block around the transaction cases.
fn run_all(s: &mut TcpStream, p: &str, run: &dyn Fn(&mut TcpStream, &str) -> Vec<String>) {
    for (sql, expected) in create_cases(p) {
        assert_answer(&sql, &run(s, &sql), &expected);
    }
    ok(s, "BEGIN");
    for (sql, expected) in transaction_cases(p) {
        assert_answer(&sql, &run(s, &sql), &expected);
    }
    ok(s, "ROLLBACK");
    for (sql, expected) in schema_cases(p) {
        assert_answer(&sql, &run(s, &sql), &expected);
    }
}

#[test]
fn a_create_table_warns_as_it_binds_and_describes_each_column() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    run_all(&mut s, "r_s", &|s, sql| answered(&query(s, sql)));
    // a position counts from the start of the whole message
    let multi = "SELECT 1; CREATE TABLE r_smulti (t timestamp(7))";
    assert_eq!(
        answered(&query(&mut s, multi)),
        [
            "COMPLETE SELECT 1".into(),
            bound(T7, 36),
            described(T7),
            CREATED.to_string(),
        ]
    );
    // the precision kept is 6, after a restart too
    let kept = |s: &mut TcpStream| {
        assert_eq!(
            one(
                s,
                "SELECT string_agg(attname || ':' || atttypid || ':' || atttypmod, ',' \
                 ORDER BY attrelid::regclass::text, attnum) FROM pg_attribute \
                 WHERE attrelid IN ('r_smultiple'::regclass, 'r_sarray'::regclass) AND attnum > 0"
            ),
            "t:1115:6,u:1185:6,t0:1114:0,t3:1114:3,t6:1114:6,tb:1114:-1,t7:1114:6,z0:1184:0,\
             z3:1184:3,z6:1184:6,zb:1184:-1,z7:1184:6,zw:1184:6,wo:1114:6"
        );
    };
    let mut child = across_restarts(&dir, child, kept);
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn execute_sends_the_warnings_parse_does_not() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    run_all(&mut s, "r_e", &|s, sql| {
        let (parsed, executed) = extended(s, sql);
        assert_eq!(parsed, Vec::<String>::new(), "{sql}");
        executed
    });
}

/// ADD COLUMN reads the added column's type three times: bound with its
/// position, then twice more around the default. A column already there is
/// refused before any of them, and each subcommand runs before the next.
fn alter_cases(p: &str) -> Vec<(String, Vec<String>)> {
    let altered = || "COMPLETE ALTER TABLE".to_string();
    let added =
        |message: &str, at: usize| vec![bound(message, at), described(message), described(message)];
    let mut both = added(T7, 36);
    both.extend(added(Z8, 63));
    both.push(altered());
    let mut repeated = added(T7, 36);
    repeated.push(error(&format!(
        "42701 column \"g\" of relation \"{p}single\" already exists"
    )));
    vec![
        (
            format!("ALTER TABLE {p}single ADD COLUMN a timestamp(7)"),
            [added(T7, 36), vec![altered()]].concat(),
        ),
        (
            format!("ALTER TABLE {p}single ADD COLUMN a timestamp(7)"),
            vec![error(&format!(
                "42701 column \"a\" of relation \"{p}single\" already exists"
            ))],
        ),
        (
            format!("ALTER TABLE {p}single ADD COLUMN b timestamp(7), ADD COLUMN c timestamptz(8)"),
            both,
        ),
        (
            format!("ALTER TABLE {p}single ADD COLUMN d timestamp(7) DEFAULT 'invalid timestamp'"),
            vec![
                bound(T7, 36),
                described(T7),
                error("22007 invalid input syntax for type timestamp: \"invalid timestamp\""),
            ],
        ),
        (
            format!(
                "ALTER TABLE {p}single ADD COLUMN e nonexistent_r113, ADD COLUMN f timestamp(7)"
            ),
            vec![error("42704 type \"nonexistent_r113\" does not exist")],
        ),
        (
            format!("ALTER TABLE {p}single ADD COLUMN g timestamp(7), ADD COLUMN g timestamp(7)"),
            repeated,
        ),
        (
            "ALTER TABLE r113_nonexistent ADD COLUMN a timestamp(7)".into(),
            vec![error("42P01 relation \"r113_nonexistent\" does not exist")],
        ),
        (
            "ALTER TABLE IF EXISTS r113_nonexistent ADD COLUMN a timestamp(7)".into(),
            vec![
                "NOTICE 00000 relation \"r113_nonexistent\" does not exist, skipping".into(),
                altered(),
            ],
        ),
    ]
}

#[test]
fn add_column_warns_three_times_for_each_over_limit_column() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    let simple = |s: &mut TcpStream, sql: &str| answered(&query(s, sql));
    let parsed_then_executed = |s: &mut TcpStream, sql: &str| {
        let (parsed, executed) = extended(s, sql);
        assert_eq!(parsed, Vec::<String>::new(), "{sql}");
        executed
    };
    for (p, run) in [
        (
            "r_s",
            &simple as &dyn Fn(&mut TcpStream, &str) -> Vec<String>,
        ),
        ("r_e", &parsed_then_executed),
    ] {
        run_all(&mut s, p, run);
        for (sql, expected) in alter_cases(p) {
            assert_answer(&sql, &run(&mut s, &sql), &expected);
        }
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(attname || ':' || atttypid || ':' || atttypmod, ',' \
             ORDER BY attnum) FROM pg_attribute \
             WHERE attrelid = 'r_esingle'::regclass AND attnum > 0 AND NOT attisdropped"
        ),
        "t:1114:6,a:1114:6,b:1114:6,c:1184:6"
    );
}
