//! 9.2.0 — `sql_select_limit`, as MySQL 9.7.4 answers it. Connector/J sends
//! `SET sql_select_limit = n` for `setMaxRows(n)` and `= DEFAULT` after it;
//! SPG refused the name, so the DEFAULT failed every such connection. The
//! limit cuts a top-level SELECT without a LIMIT of its own (a UNION as a
//! whole), never a subquery, a derived table or `INSERT … SELECT`; an
//! explicit LIMIT wins. A SET's value may name a variable (`= @@autocommit`),
//! which SPG refused with 1231.

use std::net::TcpStream;

use crate::e2e_mysqlwire_query::{
    auth_open_mode_with_db, err_of, exec_ok, query_rows, query_scalar, spawn,
};

const UNLIMITED: &str = "18446744073709551615";

fn col(rows: Vec<Vec<Option<String>>>) -> Vec<String> {
    rows.into_iter()
        .map(|r| r[0].clone().unwrap_or_default())
        .collect()
}

#[test]
fn sql_select_limit_cuts_a_top_level_select() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "ssl");
    exec_ok(&mut s, "create table t (a int)");
    exec_ok(&mut s, "insert into t values (1),(2),(3),(4),(5)");
    assert_eq!(query_scalar(&mut s, "select @@sql_select_limit"), UNLIMITED);
    assert_eq!(
        query_scalar(&mut s, "select @@global.sql_select_limit"),
        UNLIMITED
    );
    exec_ok(&mut s, "set @@session.sql_select_limit = default");
    assert_eq!(query_scalar(&mut s, "select @@sql_select_limit"), UNLIMITED);
    exec_ok(&mut s, "set sql_select_limit = 2");
    assert_eq!(query_scalar(&mut s, "select @@sql_select_limit"), "2");
    let shown = query_rows(&mut s, "show variables like 'sql_select_limit'");
    assert_eq!(shown[0][1].as_deref(), Some("2"));
    assert_eq!(
        col(query_rows(&mut s, "select a from t order by a")),
        ["1", "2"]
    );
    let cut = |s: &mut TcpStream, sql: &str| col(query_rows(s, sql)).len();
    assert_eq!(cut(&mut s, "select a from t order by a limit 4"), 4);
    assert_eq!(cut(&mut s, "(select a from t order by a limit 4)"), 4);
    let groups = "(select a from t limit 3) union all (select a from t limit 3)";
    assert_eq!(cut(&mut s, groups), 2);
    assert_eq!(cut(&mut s, "select * from (select a from t limit 4) d"), 2);
    assert_eq!(cut(&mut s, "select a from t union all select a from t"), 2);
    assert_eq!(
        cut(&mut s, "select a from t where a in (select a from t)"),
        2
    );
    let count = |s: &mut TcpStream, sql: &str| col(query_rows(s, sql))[0].clone();
    assert_eq!(
        count(&mut s, "select count(*) from (select a from t) d"),
        "5"
    );
    exec_ok(&mut s, "create table t2 (a int)");
    exec_ok(&mut s, "insert into t2 select a from t");
    assert_eq!(count(&mut s, "select count(*) from t2"), "5");
    exec_ok(&mut s, "set session sql_select_limit = 0");
    assert_eq!(cut(&mut s, "select a from t"), 0);
    exec_ok(&mut s, "set sql_select_limit = default");
    assert_eq!(cut(&mut s, "select a from t"), 5);
    // Connector/J's pair, in the multi-assignment form too
    exec_ok(&mut s, "set sql_select_limit = 3, autocommit = 1");
    assert_eq!(cut(&mut s, "select a from t"), 3);
    exec_ok(&mut s, "set @x = 1, sql_select_limit = 4");
    assert_eq!(cut(&mut s, "select a from t"), 4);
    exec_ok(&mut s, "set sql_select_limit = default");
    assert_eq!(cut(&mut s, "select a from t"), 5);
}

#[test]
fn sql_select_limit_takes_an_integer_only() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "ssl");
    for v in ["'3'", "on", "1.5", "1e1", "null", "18446744073709551616"] {
        let (errno, state, msg) = err_of(&mut s, &format!("set sql_select_limit = {v}"));
        assert_eq!(
            (errno, state.as_str(), msg.as_str()),
            (
                1232,
                "42000",
                "Incorrect argument type to variable 'sql_select_limit'"
            ),
            "{v}"
        );
    }
    exec_ok(&mut s, "set sql_select_limit = -5");
    let w = query_rows(&mut s, "show warnings");
    assert_eq!(w[0][1].as_deref(), Some("1292"));
    assert_eq!(
        w[0][2].as_deref(),
        Some("Truncated incorrect sql_select_limit value: '-5'")
    );
    // the limit is 0 now, and it cuts the read of itself too, as on MySQL
    assert_eq!(
        query_rows(&mut s, "select @@sql_select_limit"),
        Vec::<Vec<Option<String>>>::new()
    );
    let shown = query_rows(&mut s, "show variables like 'sql_select_limit'");
    assert_eq!(shown[0][1].as_deref(), Some("0"));
    exec_ok(&mut s, "set sql_select_limit = 18446744073709551615");
    assert_eq!(query_scalar(&mut s, "select @@sql_select_limit"), UNLIMITED);
    exec_ok(&mut s, "set @n = 2");
    exec_ok(&mut s, "set sql_select_limit = @n");
    assert_eq!(query_scalar(&mut s, "select @@sql_select_limit"), "2");
    exec_ok(&mut s, "set @s = '4'");
    assert_eq!(err_of(&mut s, "set sql_select_limit = @s").0, 1232);
}

#[test]
fn a_set_value_may_name_a_variable() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "ssl");
    exec_ok(&mut s, "set global autocommit = @@global.autocommit");
    exec_ok(&mut s, "set autocommit = @@autocommit");
    assert_eq!(query_scalar(&mut s, "select @@autocommit"), "1");
    exec_ok(&mut s, "set @ac = 0");
    exec_ok(&mut s, "set autocommit = @ac");
    assert_eq!(query_scalar(&mut s, "select @@autocommit"), "0");
    exec_ok(&mut s, "set autocommit = 1");
    exec_ok(&mut s, "set @ac = 'abc'");
    let (errno, _, msg) = err_of(&mut s, "set autocommit = @ac");
    assert_eq!(
        (errno, msg.as_str()),
        (
            1231,
            "Variable 'autocommit' can't be set to the value of 'abc'"
        )
    );
    let (errno, _, msg) = err_of(&mut s, "set foreign_key_checks = @never_set");
    assert_eq!(
        (errno, msg.as_str()),
        (
            1231,
            "Variable 'foreign_key_checks' can't be set to the value of 'NULL'"
        )
    );
    exec_ok(
        &mut s,
        "set @fk = @@foreign_key_checks, foreign_key_checks = 0",
    );
    assert_eq!(query_scalar(&mut s, "select @@foreign_key_checks"), "0");
    exec_ok(&mut s, "set foreign_key_checks = @fk");
    assert_eq!(query_scalar(&mut s, "select @@foreign_key_checks"), "1");
    exec_ok(&mut s, "set @sm = @@sql_mode");
    exec_ok(&mut s, "set sql_mode = ''");
    exec_ok(&mut s, "set sql_mode = @sm");
    assert_eq!(query_scalar(&mut s, "select @@sql_mode = @sm"), "1");
}

/// MySQL 9.7.4: every right-hand side of a SET reads the state from before
/// it, and a SET is all or nothing, user variables included.
#[test]
fn a_set_reads_the_state_before_it_and_is_all_or_nothing() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "ssl");
    exec_ok(&mut s, "set @x = 1");
    exec_ok(&mut s, "set @x = 5, sql_select_limit = @x");
    let read = |s: &mut TcpStream, sql: &str| -> Vec<String> {
        let rows = query_rows(s, sql);
        rows[0]
            .iter()
            .map(|c| c.clone().unwrap_or_default())
            .collect()
    };
    assert_eq!(read(&mut s, "select @@sql_select_limit, @x"), ["1", "5"]);
    exec_ok(&mut s, "set sql_select_limit = default");
    exec_ok(&mut s, "set @r = 100");
    exec_ok(&mut s, "set @r = 1, @s = @r + 1");
    assert_eq!(read(&mut s, "select @r, @s"), ["1", "101"]);
    exec_ok(&mut s, "set @a = 0");
    let checks = query_scalar(&mut s, "select @@unique_checks");
    for sql in [
        "set @a = 9, sql_select_limit = 3, lock_timeout = 'abc'",
        "set @a = 9, unique_checks = 0, sql_select_limit = 3, lock_timeout = 'abc'",
        "set @a = 9, sql_select_limit = 3, autocommit = 'x'",
        "set @a = 9, sql_select_limit = 3, sql_select_limit = 'x'",
    ] {
        err_of(&mut s, sql);
        assert_eq!(
            read(&mut s, "select @a, @@sql_select_limit, @@unique_checks"),
            ["0", UNLIMITED, checks.as_str()],
            "{sql}"
        );
    }
}

/// The limit is the client's: the rows `UPDATE pg_settings` reads to know
/// which settings to change are the engine's own SELECT, and a cut one
/// changed only the first setting.
#[test]
fn a_select_the_engine_runs_for_itself_is_not_cut() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "ssl");
    exec_ok(&mut s, "set sql_select_limit = 1");
    exec_ok(
        &mut s,
        "update pg_settings set setting = '7s' where name in ('lock_timeout', 'statement_timeout')",
    );
    exec_ok(&mut s, "set sql_select_limit = default");
    let rows = query_rows(
        &mut s,
        "select current_setting('lock_timeout'), current_setting('statement_timeout')",
    );
    assert_eq!(rows, [[Some("7s".to_string()), Some("7s".to_string())]]);
}

/// Rows a server-side prepared SELECT with one INT parameter returns.
fn prepared_rows(s: &mut TcpStream, sql: &str, value: i32) -> usize {
    use crate::e2e_mysql_bound_limit_920::{read_packet, write_packet};
    let mut p = vec![0x16];
    p.extend_from_slice(sql.as_bytes());
    write_packet(s, 0, &p);
    let ok = read_packet(s);
    assert_eq!(ok[0], 0x00, "{sql}: {}", String::from_utf8_lossy(&ok));
    let id = u32::from_le_bytes(ok[1..5].try_into().unwrap());
    let ncols = u16::from_le_bytes(ok[5..7].try_into().unwrap());
    let nparams = u16::from_le_bytes(ok[7..9].try_into().unwrap());
    assert_eq!(nparams, 1, "{sql}");
    for n in [nparams, ncols] {
        for _ in 0..=n {
            read_packet(s); // the definitions and their EOF
        }
    }
    let mut e = vec![0x17];
    e.extend_from_slice(&id.to_le_bytes());
    e.push(0);
    e.extend_from_slice(&1u32.to_le_bytes());
    e.extend_from_slice(&[0, 1, 0x03, 0]);
    e.extend_from_slice(&value.to_le_bytes());
    write_packet(s, 0, &e);
    let first = read_packet(s);
    assert_ne!(first[0], 0xff, "{sql}: {}", String::from_utf8_lossy(&first));
    for _ in 0..=first[0] {
        read_packet(s); // column definitions and their EOF
    }
    let mut rows = 0;
    loop {
        let row = read_packet(s);
        if row[0] == 0xfe && row.len() < 9 {
            return rows;
        }
        rows += 1;
    }
}

/// Measured on MySQL 9.7.4: the limit cuts a prepared SELECT run with a
/// parameter, and `TABLE t`.
#[test]
fn the_limit_cuts_a_prepared_select_and_table() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "ssl");
    exec_ok(&mut s, "create table t (a int)");
    exec_ok(&mut s, "insert into t values (1),(2),(3),(4),(5)");
    exec_ok(&mut s, "set sql_select_limit = 2");
    assert_eq!(prepared_rows(&mut s, "select a from t where a > ?", 0), 2);
    let own = "select a from t where a > ? limit 4";
    assert_eq!(prepared_rows(&mut s, own, 0), 4);
    assert_eq!(col(query_rows(&mut s, "table t")).len(), 2);
}
