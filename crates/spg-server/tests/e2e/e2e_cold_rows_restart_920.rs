//! 9.2.0 — a server that starts over a database with rows in the cold tier
//! reads and writes them on both wires, and has what it wrote after it was
//! killed and after a CHECKPOINT. A table loaded from a snapshot said it had
//! no such rows. The answers are PostgreSQL 18.6's and MySQL 9.7's.

use std::net::TcpStream;
use std::path::{Path, PathBuf};

use spg_engine::Engine;

use crate::common;
use crate::e2e_compaction_files_920::{lay_out, scratch};
use crate::e2e_copy_from_wire_round250::{exec, first_cell, pg_connect};
use crate::e2e_copy_query_to_stdout_round94::copy_out;
use crate::e2e_mysqlwire_query::{auth_open_mode, err_of, exec_ok, query_rows};

/// `p` with rows 1 to 10, the first eight cold, and `c` referencing 1, 2
/// and 9 of them, its first two rows cold.
fn database(label: &str) -> PathBuf {
    let mut engine = Engine::new();
    for sql in [
        "CREATE TABLE p (id int PRIMARY KEY, code int, note text)",
        "INSERT INTO p SELECT i, i % 3, 'n' || i FROM generate_series(1, 10) i",
        "CREATE TABLE c (id int PRIMARY KEY, pid int REFERENCES p (id))",
        "INSERT INTO c VALUES (1, 1), (2, 2), (3, 9)",
    ] {
        engine.execute(sql).unwrap();
    }
    let mut segments = Vec::new();
    for (table, rows) in [("p", 4), ("p", 4), ("c", 2)] {
        let index = format!("{table}_pkey");
        let report = engine.freeze_oldest_to_cold(table, &index, rows).unwrap();
        segments.push(report.segment_bytes);
    }
    let dir = scratch(label);
    lay_out(&dir, &engine.snapshot(), segments);
    dir
}

/// Runs `work` on a server over `dir`'s database, with a connection of each
/// protocol, then kills it.
fn on_server(dir: &Path, work: impl FnOnce(&mut TcpStream, &mut TcpStream)) {
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .env(
            "SPG_WAL",
            dir.join("wal.log").to_string_lossy().into_owned(),
        )
        .env("SPG_FREEZER_DISABLE", "1")
        .with_pgwire()
        .with_mysqlwire()
        .spawn();
    let _guard = common::ChildGuard(child);
    let mut pg = pg_connect(addrs.pgwire.as_deref().unwrap());
    let mut my = auth_open_mode(addrs.mysqlwire.as_deref().unwrap());
    work(&mut pg, &mut my);
}

/// The rows of `p`, as each protocol reads them.
fn assert_rows(pg: &mut TcpStream, my: &mut TcpStream, want: &str) {
    let listed = "SELECT string_agg(concat_ws(':', id, code, note), ' ' ORDER BY id) FROM p";
    assert_eq!(first_cell(pg, listed), want);
    let rows = query_rows(my, "select id, code, note from p order by id");
    let shown = |r: &Vec<Option<String>>| r.iter().flatten().cloned().collect::<Vec<_>>().join(":");
    assert_eq!(rows.iter().map(shown).collect::<Vec<_>>().join(" "), want);
    let count = want.split(' ').count().to_string();
    assert_eq!(first_cell(pg, "SELECT count(*) FROM p"), count);
    assert_eq!(scalar(my, "select count(*) from p"), count);
}

fn scalar(my: &mut TcpStream, sql: &str) -> String {
    query_rows(my, sql)[0][0].clone().unwrap()
}

/// `want` after the server was killed, and again after a CHECKPOINT.
fn assert_kept(dir: &Path, want: &str) {
    on_server(dir, |pg, my| {
        assert_rows(pg, my, want);
        assert_eq!(exec(pg, "CHECKPOINT"), None);
    });
    on_server(dir, |pg, my| assert_rows(pg, my, want));
}

const LOADED: &str = "1:1:n1 2:2:n2 3:0:n3 4:1:n4 5:2:n5 6:0:n6 7:1:n7 8:2:n8 9:0:n9 10:1:n10";

#[test]
fn both_wires_read_the_cold_rows_of_a_loaded_database() {
    on_server(&database("reads"), |pg, my| {
        assert_rows(pg, my, LOADED);
        for (sql, want) in [
            ("SELECT note FROM p WHERE id = 1", "n1"),
            ("SELECT id FROM p WHERE note = 'n4'", "4"),
            ("SELECT count(*) FROM p WHERE code = 1", "4"),
            ("SELECT sum(id) FROM p", "55"),
            ("SELECT count(*) FROM p JOIN c ON c.pid = p.id", "3"),
            ("SELECT id FROM p ORDER BY note LIMIT 1", "1"),
        ] {
            assert_eq!(first_cell(pg, sql), want, "{sql}");
            assert_eq!(scalar(my, sql), want, "{sql}");
        }
        let copied = copy_out(pg, "COPY public.p (id, code, note) TO STDOUT");
        let mut lines: Vec<&str> = copied.lines().collect();
        lines.sort_by_key(|l| l.split('\t').next().unwrap().parse::<i32>().unwrap());
        assert_eq!(lines.join(" ").replace('\t', ":"), LOADED);
    });
}

#[test]
fn postgresql_writes_reach_the_cold_rows_of_a_loaded_database() {
    let dir = database("pgwrites");
    let want = "1:1:one 2:2:two 5:2:two 6:0:six 7:1:n7 8:2:two 9:0:n9 10:1:n10";
    on_server(&dir, |pg, my| {
        let taken = exec(pg, "INSERT INTO p VALUES (1, 1, 'again')").unwrap();
        assert_eq!(taken.0, "23505", "{}", taken.1);
        for sql in [
            "UPDATE p SET note = 'one' WHERE id = 1",
            "UPDATE p SET note = 'two' WHERE code = 2",
            "DELETE FROM p WHERE id = 3",
            "DELETE FROM p WHERE note = 'n4'",
            "INSERT INTO p VALUES (6, 6, 'six') ON CONFLICT (id) DO UPDATE SET note = excluded.note",
        ] {
            assert_eq!(exec(pg, sql), None, "{sql}");
        }
        let held = exec(pg, "DELETE FROM p WHERE id = 2").unwrap();
        assert_eq!(held.0, "23503", "{}", held.1);
        assert_eq!(exec(pg, "INSERT INTO c VALUES (4, 7)"), None);
        assert_rows(pg, my, want);
    });
    assert_kept(&dir, want);
}

#[test]
fn mysql_writes_reach_the_cold_rows_of_a_loaded_database() {
    let dir = database("mywrites");
    let want = "1:1:one 2:2:two 5:2:two 6:6:six 7:1:seven 8:2:two 9:0:n9 10:1:n10";
    on_server(&dir, |pg, my| {
        let taken = err_of(my, "insert into p values (1, 1, 'again')");
        assert_eq!(taken.0, 1062, "{}", taken.2);
        for sql in [
            "update p set note = 'one' where id = 1",
            "update p set note = 'two' where code = 2",
            "delete from p where id = 3",
            "delete from p where note = 'n4'",
            "replace into p values (6, 6, 'six')",
            "insert into p values (7, 7, 'x') on duplicate key update note = 'seven'",
            "insert ignore into p values (8, 8, 'x')",
        ] {
            exec_ok(my, sql);
        }
        let held = err_of(my, "delete from p where id = 2");
        assert_eq!(held.0, 1451, "{}", held.2);
        assert_rows(pg, my, want);
    });
    assert_kept(&dir, want);
}

#[test]
fn a_truncated_table_has_no_cold_rows_left() {
    let dir = database("truncate");
    on_server(&dir, |pg, my| {
        assert_eq!(exec(pg, "TRUNCATE c"), None);
        assert_eq!(first_cell(pg, "SELECT count(*) FROM c"), "0");
        exec_ok(my, "delete from p where id = 1");
    });
    for _ in 0..2 {
        on_server(&dir, |pg, _| {
            assert_eq!(first_cell(pg, "SELECT count(*) FROM c"), "0");
            assert_eq!(first_cell(pg, "SELECT count(*) FROM p"), "9");
            assert_eq!(exec(pg, "CHECKPOINT"), None);
        });
    }
}

/// Another session's commit in between does not bring back the cold row a
/// transaction updated, deleted or rolled back to.
#[test]
fn a_transaction_keeps_its_cold_row_writes_across_another_commit() {
    let dir = database("between");
    let want = "1:1:one 2:2:n2 4:1:n4 5:2:n5 6:0:six 7:1:n7 8:2:n8 9:0:n9 10:1:n10 \
                11:0:new 12:0:new 13:0:new 14:0:new";
    let upsert = "INSERT INTO p VALUES (6, 6, 'x') ON CONFLICT (id) DO UPDATE SET note = 'six'";
    on_server(&dir, |pg, my| {
        for (n, (writes, id, left)) in [
            (&["UPDATE p SET note = 'one' WHERE id = 1"][..], 1, "one"),
            (&["DELETE FROM p WHERE note = 'n3'"], 3, "-"),
            (&[upsert], 6, "six"),
            (
                &["SAVEPOINT s", "DELETE FROM p WHERE id = 7", "ROLLBACK TO s"],
                7,
                "n7",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            for sql in [&["BEGIN"][..], writes].concat() {
                assert_eq!(exec(pg, sql), None, "{sql}");
            }
            exec_ok(my, &format!("insert into p values ({}, 0, 'new')", n + 11));
            let read = format!("SELECT coalesce(max(note), '-') FROM p WHERE id = {id}");
            assert_eq!(first_cell(pg, &read), left, "{writes:?}");
            assert_eq!(exec(pg, "COMMIT"), None, "{writes:?}");
            assert_eq!(first_cell(pg, &read), left, "{writes:?}");
        }
        assert_rows(pg, my, want);
    });
    assert_kept(&dir, want);
}

/// CHECK TABLE of a connection outside a transaction, which runs next to
/// other connections' statements, finds the frozen rows a lost segment held.
#[test]
fn mysql_check_reports_cold_rows_no_segment_gives_back() {
    let verdicts = |my: &mut TcpStream| -> Vec<String> {
        (query_rows(my, "check table p, c").iter())
            .map(|r| r.iter().flatten().cloned().collect::<Vec<_>>().join("|"))
            .collect()
    };
    on_server(&database("check"), |_, my| {
        assert_eq!(
            verdicts(my),
            ["spg.p|check|status|OK", "spg.c|check|status|OK"]
        );
    });
    let mut engine = Engine::new();
    engine
        .execute("CREATE TABLE p (id int PRIMARY KEY)")
        .unwrap();
    engine
        .execute("CREATE TABLE c (id int PRIMARY KEY)")
        .unwrap();
    engine
        .execute("INSERT INTO p VALUES (1), (2), (3)")
        .unwrap();
    engine.freeze_oldest_to_cold("p", "p_pkey", 2).unwrap();
    let dir = scratch("checkbad");
    lay_out(&dir, &engine.snapshot(), Vec::new());
    on_server(&dir, |_, my| {
        assert_eq!(
            verdicts(my),
            [
                "spg.p|check|Error|2 frozen rows cannot be read",
                "spg.p|check|error|Corrupt",
                "spg.c|check|status|OK",
            ]
        );
    });
}
