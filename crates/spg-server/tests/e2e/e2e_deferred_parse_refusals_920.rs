//! 9.2.0 — a utility statement's type checks are met at Execute over the
//! extended protocol, as PostgreSQL 18.6 meets them: Parse and Bind of
//! `CREATE TABLE x (a varchar(0))` succeed and Execute refuses it, where a
//! query's own checks still refuse it at Parse.

use crate::common;
use crate::e2e_error_position_900::{PgMessage, field, open, read_until_ready, run, send_msg};

/// Parse, Bind, Execute and Sync of `sql` with no parameters: the phase that
/// failed (`parse`, `bind`, `exec`) with the error's SQLSTATE and position.
pub(crate) fn extended(
    s: &mut std::net::TcpStream,
    sql: &str,
) -> (&'static str, String, Option<String>) {
    let mut parse = vec![0];
    parse.extend_from_slice(sql.as_bytes());
    parse.extend_from_slice(&[0, 0, 0]);
    send_msg(s, b'P', &parse);
    send_msg(s, b'B', &[0, 0, 0, 0, 0, 0, 0, 0]);
    send_msg(s, b'E', &[0, 0, 0, 0, 0]);
    send_msg(s, b'S', &[]);
    let msgs: Vec<PgMessage> = read_until_ready(s);
    let mut phase = "parse";
    for m in &msgs {
        match m.ty {
            b'1' => phase = "bind",
            b'2' => phase = "exec",
            b'E' => {
                return (
                    phase,
                    field(&m.body, b'C').unwrap_or_default(),
                    field(&m.body, b'P'),
                );
            }
            _ => {}
        }
    }
    panic!("{sql}: answered instead of refusing");
}

#[test]
fn a_utility_statement_is_type_checked_at_execute() {
    let dir = common::tmp_base().join(format!("spg-e2e-deferparse-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    run(&mut s, "CREATE TABLE t1 (id int)");
    for (sql, phase, code, pos) in [
        (
            "CREATE TABLE x1 (a varchar(0))",
            "exec",
            "22023",
            Some("20"),
        ),
        (
            "ALTER TABLE t1 ADD COLUMN z varchar(0)",
            "exec",
            "22023",
            Some("29"),
        ),
        ("CREATE SEQUENCE sq AS text", "exec", "22023", None),
        (
            "CREATE VIEW v0 AS SELECT 'a'::varchar(0) AS c",
            "exec",
            "22023",
            Some("31"),
        ),
        ("CREATE DOMAIN dd AS char(0)", "exec", "22023", Some("21")),
        ("SELECT 'a'::varchar(0)", "parse", "22023", Some("13")),
        (
            "CREATE TABLE x2 AS SELECT 'a'::varchar(0)",
            "parse",
            "22023",
            Some("32"),
        ),
    ] {
        let got = extended(&mut s, sql);
        assert_eq!(
            (got.0, got.1.as_str(), got.2.as_deref()),
            (phase, code, pos),
            "{sql}"
        );
    }
}
