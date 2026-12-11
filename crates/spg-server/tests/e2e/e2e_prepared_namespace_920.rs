//! A statement named with the protocol's Parse and one made by SQL `PREPARE`
//! share one namespace per session, as on PostgreSQL 18.6: `DEALLOCATE` and
//! `DISCARD ALL` drop a Parse-named statement, Close drops a SQL-prepared one, either
//! name refuses the other with 42P05, and `pg_prepared_statements` lists
//! both, `from_sql` telling them apart.

use std::net::TcpStream;

use crate::common;
use crate::e2e_pg_extended::{
    cells, local_spawn, open, read_until_ready, send_bind_text, send_execute, send_msg, send_parse,
    send_query, send_sync, unique_tmpdir,
};

/// The SQLSTATE of the first error, and every data row as text.
fn answer(s: &mut TcpStream) -> (Option<String>, Vec<Vec<String>>) {
    let mut code = None;
    let mut rows = Vec::new();
    for m in read_until_ready(s) {
        match m.ty {
            b'E' if code.is_none() => {
                let field = m.body.split(|&b| b == 0).find(|f| f.first() == Some(&b'C'));
                code = field.map(|f| String::from_utf8_lossy(&f[1..]).into_owned());
            }
            b'D' => rows.push(
                cells(&m.body)
                    .into_iter()
                    .map(|c| c.map_or_else(|| "NULL".into(), |c| String::from_utf8(c).unwrap()))
                    .collect(),
            ),
            _ => {}
        }
    }
    (code, rows)
}

fn query(s: &mut TcpStream, sql: &str) -> (Option<String>, Vec<Vec<String>>) {
    send_query(s, sql);
    answer(s)
}

fn parse(s: &mut TcpStream, name: &str, sql: &str) -> Option<String> {
    send_parse(s, name, sql);
    send_sync(s);
    answer(s).0
}

fn send_close_statement(s: &mut TcpStream, name: &str) {
    let mut body = vec![b'S'];
    body.extend_from_slice(name.as_bytes());
    body.push(0);
    send_msg(s, b'C', &body);
}

fn close_statement(s: &mut TcpStream, name: &str) -> Option<String> {
    send_close_statement(s, name);
    send_sync(s);
    answer(s).0
}

/// Bind and Execute statement `name` with no parameters.
fn run(s: &mut TcpStream, name: &str) -> (Option<String>, Vec<Vec<String>>) {
    send_bind_text(s, "", name, &[]);
    send_execute(s, "");
    send_sync(s);
    answer(s)
}

fn listed(s: &mut TcpStream) -> Vec<Vec<String>> {
    let sql = "SELECT name, from_sql FROM pg_prepared_statements ORDER BY name";
    let (code, rows) = query(s, sql);
    assert_eq!(code, None);
    rows
}

fn row(cells: &[&str]) -> Vec<String> {
    cells.iter().map(|c| (*c).to_string()).collect()
}

#[test]
fn deallocate_drops_a_parse_named_statement() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());

    assert_eq!(parse(&mut s, "m", "SELECT 1 AS a"), None);
    assert_eq!(listed(&mut s), vec![row(&["m", "f"])]);
    assert_eq!(query(&mut s, "DEALLOCATE m").0, None);
    assert_eq!(listed(&mut s), Vec::<Vec<String>>::new());
    // the connection forgot it too: Bind finds nothing
    assert_eq!(run(&mut s, "m").0.as_deref(), Some("26000"));

    // the name is free again, for Parse and for PREPARE
    assert_eq!(parse(&mut s, "m", "SELECT 2 AS a"), None);
    assert_eq!(query(&mut s, "DEALLOCATE PREPARE m").0, None);
    assert_eq!(query(&mut s, "PREPARE m AS SELECT 3").0, None);
    assert_eq!(query(&mut s, "EXECUTE m").1, vec![row(&["3"])]);
    assert_eq!(listed(&mut s), vec![row(&["m", "t"])]);

    assert_eq!(
        query(&mut s, "DEALLOCATE zz").0.as_deref(),
        Some("26000"),
        "a name nothing holds"
    );
}

#[test]
fn deallocate_all_drops_both_kinds() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());

    assert_eq!(parse(&mut s, "m", "SELECT 3 AS a"), None);
    assert_eq!(parse(&mut s, "n", "SELECT $1::int AS a"), None);
    assert_eq!(query(&mut s, "PREPARE s AS SELECT 4").0, None);
    // the unnamed statement is not listed
    assert_eq!(parse(&mut s, "", "SELECT 5"), None);
    assert_eq!(
        listed(&mut s),
        vec![row(&["m", "f"]), row(&["n", "f"]), row(&["s", "t"])]
    );
    assert_eq!(query(&mut s, "DEALLOCATE ALL").0, None);
    assert_eq!(listed(&mut s), Vec::<Vec<String>>::new());
    assert_eq!(parse(&mut s, "m", "SELECT 6 AS a"), None);
    assert_eq!(query(&mut s, "PREPARE n AS SELECT 7").0, None);
}

#[test]
fn either_kind_of_name_refuses_the_other() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());

    assert_eq!(parse(&mut s, "m", "SELECT 5 AS a"), None);
    assert_eq!(
        parse(&mut s, "m", "SELECT 6 AS a").as_deref(),
        Some("42P05")
    );
    let refused = query(&mut s, "PREPARE m AS SELECT 7").0;
    assert_eq!(refused.as_deref(), Some("42P05"));
    // the first statement stands
    send_bind_text(&mut s, "", "m", &[]);
    send_execute(&mut s, "");
    send_sync(&mut s);
    assert_eq!(answer(&mut s), (None, vec![row(&["5"])]));

    assert_eq!(query(&mut s, "PREPARE p AS SELECT 8").0, None);
    assert_eq!(
        parse(&mut s, "p", "SELECT 9 AS a").as_deref(),
        Some("42P05")
    );
    // Close drops a statement SQL prepared
    assert_eq!(close_statement(&mut s, "p"), None);
    assert_eq!(listed(&mut s), vec![row(&["m", "f"])]);
    assert_eq!(parse(&mut s, "p", "SELECT 10 AS a"), None);
    assert_eq!(close_statement(&mut s, "zz"), None, "Close of nothing");
}

#[test]
fn pg_prepared_statements_shows_a_parse_named_statement() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());

    assert_eq!(parse(&mut s, "p", "select $1::int + 1 as a "), None);
    let sql = "SELECT name, statement, from_sql, parameter_types, result_types, \
               prepare_time IS NOT NULL FROM pg_prepared_statements";
    assert_eq!(
        query(&mut s, sql),
        (
            None,
            vec![row(&[
                "p",
                "select $1::int + 1 as a ",
                "f",
                "{integer}",
                "{integer}",
                "t"
            ])]
        )
    );
}

#[test]
fn discard_all_drops_a_parse_named_statement() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());

    assert_eq!(parse(&mut s, "s1", "SELECT 1 AS a"), None);
    assert_eq!(query(&mut s, "PREPARE q AS SELECT 2").0, None);
    // DISCARD PLANS keeps both kinds
    assert_eq!(query(&mut s, "DISCARD PLANS").0, None);
    assert_eq!(listed(&mut s), vec![row(&["q", "t"]), row(&["s1", "f"])]);

    assert_eq!(query(&mut s, "DISCARD ALL").0, None);
    assert_eq!(listed(&mut s), Vec::<Vec<String>>::new());
    assert_eq!(run(&mut s, "s1").0.as_deref(), Some("26000"));
    assert_eq!(parse(&mut s, "s1", "SELECT 3 AS a"), None);
    assert_eq!(run(&mut s, "s1"), (None, vec![row(&["3"])]));
}

#[test]
fn close_frees_a_parse_named_name_within_one_pipeline() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());

    // a driver evicting and re-preparing a statement sends all three
    // before one Sync
    send_parse(&mut s, "m", "SELECT 1 AS a");
    send_close_statement(&mut s, "m");
    send_parse(&mut s, "m", "SELECT 2 AS a");
    send_sync(&mut s);
    assert_eq!(answer(&mut s), (None, Vec::new()));
    assert_eq!(listed(&mut s), vec![row(&["m", "f"])]);
    assert_eq!(run(&mut s, "m"), (None, vec![row(&["2"])]));
}

/// The CommandComplete tag of the first command the server answers.
fn tag_of(s: &mut TcpStream) -> String {
    let m = read_until_ready(s)
        .into_iter()
        .find(|m| m.ty == b'C')
        .expect("CommandComplete");
    String::from_utf8_lossy(m.body.strip_suffix(&[0]).unwrap_or(&m.body)).into_owned()
}

/// PG 18.6 tags the drop of every prepared statement `DEALLOCATE ALL` on
/// both protocols and a single drop `DEALLOCATE`; pgjdbc clears its cache of
/// server-prepared statements only on the former.
#[test]
fn deallocate_all_is_tagged_with_both_words() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());

    assert_eq!(parse(&mut s, "m", "SELECT 1"), None);
    send_query(&mut s, "DEALLOCATE m");
    assert_eq!(tag_of(&mut s), "DEALLOCATE");
    send_query(&mut s, "DEALLOCATE ALL");
    assert_eq!(tag_of(&mut s), "DEALLOCATE ALL");
    send_query(&mut s, "deallocate prepare all;");
    assert_eq!(tag_of(&mut s), "DEALLOCATE ALL");
    send_query(&mut s, "DEALLOCATE ALL -- reset");
    assert_eq!(tag_of(&mut s), "DEALLOCATE ALL");
    send_query(&mut s, "DEALLOCATE PREPARE ALL; -- reset");
    assert_eq!(tag_of(&mut s), "DEALLOCATE ALL");
    for sql in [
        "DEALLOCATE /* c */ ALL",
        "DEALLOCATE all/* c */",
        "DEALLOCATE ALL;-- reset",
    ] {
        send_query(&mut s, sql);
        assert_eq!(tag_of(&mut s), "DEALLOCATE ALL", "{sql}");
    }
    send_query(&mut s, "PREPARE \"all\" AS SELECT 1");
    assert_eq!(tag_of(&mut s), "PREPARE");
    send_query(&mut s, "DEALLOCATE \"all\"");
    assert_eq!(tag_of(&mut s), "DEALLOCATE");
    for name in ["allé", "all$1"] {
        send_query(&mut s, &format!("PREPARE {name} AS SELECT 1"));
        assert_eq!(tag_of(&mut s), "PREPARE");
        send_query(&mut s, &format!("DEALLOCATE {name}"));
        assert_eq!(tag_of(&mut s), "DEALLOCATE", "{name}");
    }
    send_parse(&mut s, "", "DEALLOCATE ALL");
    send_bind_text(&mut s, "", "", &[]);
    send_execute(&mut s, "");
    send_sync(&mut s);
    assert_eq!(tag_of(&mut s), "DEALLOCATE ALL");
}
