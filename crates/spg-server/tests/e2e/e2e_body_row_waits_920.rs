//! 9.2.0 — a statement that runs others (a DO block, a function, a trigger,
//! a rule, a WITH query) and waits for a row keeps every row it writes.
//!
//! `DO $$ BEGIN UPDATE t … WHERE id = 1; UPDATE t … WHERE id = 250; END $$`
//! waits when another transaction holds row 250, and starts over once that
//! one ends. The rows the second UPDATE had matched were then applied to
//! the first one too, which wrote nothing: PostgreSQL 18.6 ends `1|1
//! 250|11`, SPG ended `1|0 250|11`, and `1|1 250|11` after a restart. With
//! rows 250 and 251 held by two transactions the UPDATE of 251 matched
//! nothing, did not wait and was lost for good.
//!
//! Each case runs on tables of its own: `$` in its statements is the case's
//! number. The holders' transactions commit in turn, each once the
//! statement is seen waiting for it. What the tables hold is read on the
//! server, on a follower, and after a kill and a start; every expected
//! value is PostgreSQL 18.6's for the same interleaving.

use std::net::TcpStream;
use std::time::Duration;

use crate::common;
use crate::e2e_pg_extended::{send_bind_text, send_execute, send_msg, send_parse};
use crate::e2e_table_locks_920::{connect, ok, q, read_reply, spawn, unique_dir};

#[derive(Default)]
pub(crate) struct Case {
    pub(crate) setup: &'static [&'static str],
    /// what the session that waits has run before
    pub(crate) session: &'static [&'static str],
    /// what each other session has written and not committed
    pub(crate) holds: &'static [&'static str],
    pub(crate) stmt: &'static str,
    pub(crate) in_block: bool,
    /// a VACUUM of the case's table runs before each holder commits
    pub(crate) vacuum: bool,
    pub(crate) extended: bool,
    pub(crate) look: &'static str,
    pub(crate) want: &'static [&'static str],
}

pub(crate) const H250: &str = "UPDATE t$ SET b = b + 10 WHERE id = 250";
pub(crate) const H251: &str = "UPDATE t$ SET b = b + 10 WHERE id = 251";
pub(crate) const LOOK: &str = "SELECT id, b FROM t$ ORDER BY id";

fn own(n: usize, sql: &str) -> String {
    // a dollar sign that is not a quote's; `%1` is a parameter
    sql.replace("$$", "\u{1}")
        .replace('$', &n.to_string())
        .replace('\u{1}', "$$")
        .replace("%1", "$1")
}

fn pid(s: &mut TcpStream) -> String {
    ok(s, "SELECT pg_backend_pid()").remove(0)
}

fn extended(s: &mut TcpStream, sql: &str) -> Result<Vec<String>, String> {
    send_parse(s, "", sql);
    send_bind_text(s, "", "", &[]);
    send_execute(s, "");
    send_msg(s, b'S', &[]);
    read_reply(s).map_err(|(e, _)| e)
}

/// Run case `n` on the server at `addr`.
fn run(addr: &str, n: usize, case: &Case) {
    let mut s = connect(addr);
    for sql in [
        "CREATE TABLE t$ (id int PRIMARY KEY, b int)",
        "INSERT INTO t$ VALUES (1, 0), (250, 0), (251, 0)",
    ]
    .iter()
    .chain(case.setup)
    {
        ok(&mut s, &own(n, sql));
    }
    let mut holders = Vec::new();
    for sql in case.holds {
        let mut a = connect(addr);
        let a_pid = pid(&mut a);
        ok(&mut a, "BEGIN");
        ok(&mut a, &own(n, sql));
        holders.push((a, a_pid));
    }
    let mut b = connect(addr);
    let b_pid = pid(&mut b);
    // a statement that waits for good fails instead of hanging the test
    ok(&mut b, "SET statement_timeout = '60s'");
    for sql in case.session {
        ok(&mut b, &own(n, sql));
    }
    if case.in_block {
        ok(&mut b, "BEGIN");
    }
    let (stmt, ext, in_block) = (own(n, case.stmt), case.extended, case.in_block);
    let waiter = std::thread::spawn(move || {
        let r = if ext {
            extended(&mut b, &stmt)
        } else {
            q(&mut b, &stmt)
        };
        if in_block {
            ok(&mut b, "COMMIT");
        }
        r
    });
    for (mut a, a_pid) in holders {
        let behind = format!("SELECT {a_pid} = ANY (pg_blocking_pids({b_pid}))");
        // a wait for the stamp an ON CONFLICT or a WITH query met names no
        // blocker: then B not being done after this long is the witness
        common::wait_until(Duration::from_secs(5), || {
            waiter.is_finished() || q(&mut s, &behind).is_ok_and(|r| r == ["t"])
        });
        assert!(
            !waiter.is_finished(),
            "{}: finished beside a holder",
            case.stmt
        );
        if case.vacuum {
            ok(&mut s, &own(n, "VACUUM t$"));
        }
        ok(&mut a, "COMMIT");
    }
    let r = waiter.join().unwrap();
    assert!(r.is_ok(), "{}: {r:?}", case.stmt);
}

/// Run `cases` one after the other, and read what each left on the server.
pub(crate) fn live(cases: &[Case]) {
    let (child, addr) = spawn(&unique_dir());
    let _guard = common::ChildGuard(child);
    for (n, case) in cases.iter().enumerate() {
        run(&addr, n, case);
        let rows = ok(&mut connect(&addr), &own(n, case.look));
        assert_eq!(rows, case.want, "{}", case.stmt);
    }
}

/// [`live`], and what each left on a follower and after a kill and a start.
pub(crate) fn everywhere(cases: &[Case]) {
    let dir = unique_dir();
    let start = |name: &str, of: Option<&str>| {
        let mut b = common::ServerBuilder::new()
            .arg_path(&dir.join(format!("{name}.spgdb")))
            .arg("-")
            .arg_path(&dir.join(format!("{name}.wal")));
        b = match of {
            Some(primary) => b.env("SPG_FOLLOW_OF", primary),
            None => b.with_repl(),
        };
        let (child, addrs) = b.with_pgwire().spawn();
        (
            common::ChildGuard(child),
            addrs.pgwire.expect("pgwire"),
            addrs.repl,
        )
    };
    let look = |s: &mut TcpStream, place: &str| {
        for (n, case) in cases.iter().enumerate() {
            let rows = ok(s, &own(n, case.look));
            assert_eq!(rows, case.want, "{place}: {}", case.stmt);
        }
    };
    let (mut primary, addr, repl) = start("p", None);
    let (_follower, f_addr, _) = start("f", repl.as_deref());
    for (n, case) in cases.iter().enumerate() {
        run(&addr, n, case);
    }
    let mut s = connect(&addr);
    look(&mut s, "live");
    ok(&mut s, "CREATE TABLE caught_up (id int)");
    ok(&mut s, "INSERT INTO caught_up VALUES (1)");
    let mut f = connect(&f_addr);
    let there = common::wait_until(Duration::from_secs(60), || {
        q(&mut f, "SELECT id FROM caught_up").is_ok_and(|r| r == ["1"])
    });
    assert!(there, "the follower never caught up");
    look(&mut f, "follower");
    primary.0.kill().unwrap();
    primary.0.wait().unwrap();
    let (_again, addr, _) = start("p", None);
    look(&mut connect(&addr), "restarted");
}

const DO_1_250: &str = "DO $$ BEGIN UPDATE t$ SET b = b + 1 WHERE id = 1; \
                        UPDATE t$ SET b = b + 1 WHERE id = 250; END $$";
const ONE_WAIT: &[&str] = &["1|1", "250|11", "251|0"];

fn do_1_250() -> Case {
    Case {
        holds: &[H250],
        stmt: DO_1_250,
        look: LOOK,
        want: ONE_WAIT,
        ..Case::default()
    }
}

#[test]
fn a_body_that_waited_keeps_the_rows_it_wrote_before() {
    everywhere(&[
        do_1_250(),
        Case {
            in_block: true,
            ..do_1_250()
        },
        Case {
            extended: true,
            ..do_1_250()
        },
        Case {
            stmt: "DO $$ BEGIN DELETE FROM t$ WHERE id = 1; INSERT INTO t$ VALUES (1, 7); \
                   UPDATE t$ SET b = b + 1 WHERE id = 250; END $$",
            want: &["1|7", "250|11", "251|0"],
            ..do_1_250()
        },
        // the second run writes the rows of the first statements anew
        Case {
            stmt: "DO $$ BEGIN INSERT INTO t$ VALUES (5, 0); \
                   UPDATE t$ SET b = b + 1 WHERE id = 1; UPDATE t$ SET b = b + 1; END $$",
            want: &["1|2", "5|1", "250|11", "251|1"],
            ..do_1_250()
        },
        Case {
            stmt: "DO $$ BEGIN UPDATE t$ SET b = b + 1 WHERE id = 1; \
                   BEGIN UPDATE t$ SET b = b + 1; EXCEPTION WHEN others THEN NULL; END; END $$",
            want: &["1|2", "250|11", "251|1"],
            in_block: true,
            ..do_1_250()
        },
        // what the body committed by itself, and what an EXECUTE in it wrote
        Case {
            stmt: "DO $$ BEGIN UPDATE t$ SET b = b + 1 WHERE id = 1; COMMIT; \
                   UPDATE t$ SET b = b + 1; END $$",
            want: &["1|2", "250|11", "251|1"],
            ..do_1_250()
        },
        Case {
            setup: &[
                "CREATE PROCEDURE p$() LANGUAGE plpgsql AS $$ BEGIN INSERT INTO t$ VALUES (5, 0); \
                 COMMIT; DELETE FROM t$ WHERE id < 251; END $$",
            ],
            stmt: "CALL p$()",
            want: &["251|0"],
            ..do_1_250()
        },
        Case {
            session: &["PREPARE q$ AS UPDATE t$ SET b = b + 1 WHERE id = 251"],
            stmt: "DO $$ BEGIN UPDATE t$ SET b = b + 1 WHERE id = 1; EXECUTE 'EXECUTE q$'; \
                   UPDATE t$ SET b = b + 1; END $$",
            want: &["1|2", "250|11", "251|2"],
            ..do_1_250()
        },
        Case {
            session: &["PREPARE q$ AS SELECT 1"],
            stmt: "DO $$ BEGIN UPDATE t$ SET b = b + 1 WHERE id = 1; EXECUTE 'EXECUTE q$'; \
                   UPDATE t$ SET b = b + 1; END $$",
            want: &["1|2", "250|11", "251|1"],
            ..do_1_250()
        },
    ]);
}

#[test]
fn a_body_waits_for_each_row_another_transaction_holds() {
    let two = |stmt| Case {
        holds: &[H250, H251],
        stmt,
        look: LOOK,
        want: &["1|1", "250|11", "251|11"],
        ..Case::default()
    };
    everywhere(&[
        two("DO $$ BEGIN UPDATE t$ SET b = b + 1 WHERE id = 250; \
             UPDATE t$ SET b = b + 1 WHERE id = 251; UPDATE t$ SET b = b + 1 WHERE id = 1; END $$"),
        two(
            "DO $$ DECLARE r record; BEGIN FOR r IN SELECT id FROM t$ ORDER BY id LOOP \
             UPDATE t$ SET b = b + 1 WHERE id = r.id; END LOOP; END $$",
        ),
        // the holder's commit takes a row out of the loop's query
        Case {
            stmt: "DO $$ DECLARE r record; BEGIN FOR r IN SELECT id FROM t$ ORDER BY id LOOP \
             UPDATE t$ SET b = b + 1 WHERE id = r.id; END LOOP; END $$",
            holds: &["DELETE FROM t$ WHERE id = 1; UPDATE t$ SET b = b + 10 WHERE id = 250"],
            look: LOOK,
            want: &["250|11", "251|1"],
            ..Case::default()
        },
        two("DO $$ BEGIN UPDATE t$ SET b = b + 1 WHERE id = 1; \
             BEGIN UPDATE t$ SET b = b + 1 WHERE id = 250; EXCEPTION WHEN others THEN NULL; END; \
             UPDATE t$ SET b = b + 1 WHERE id = 251; END $$"),
        two("DO $$ BEGIN UPDATE t$ SET b = b + 1 WHERE id = 250; \
             INSERT INTO t$ VALUES (251, 5) ON CONFLICT (id) DO UPDATE SET b = t$.b + 1; \
             UPDATE t$ SET b = b + 1 WHERE id = 1; END $$"),
        two("DO $$ BEGIN UPDATE t$ SET b = b + 1 WHERE id = 250; \
             MERGE INTO t$ USING (SELECT 251 AS id) s ON t$.id = s.id \
             WHEN MATCHED THEN UPDATE SET b = t$.b + 1; \
             UPDATE t$ SET b = b + 1 WHERE id = 1; END $$"),
        two("DO $$ BEGIN UPDATE t$ SET b = b + 1 WHERE id = 250; \
             PERFORM a.id FROM t$ a JOIN t$ c ON c.id = 1 WHERE a.id = 251 FOR UPDATE OF a; \
             UPDATE t$ SET b = b + 1 WHERE id = 251; UPDATE t$ SET b = b + 1 WHERE id = 1; END $$"),
    ]);
}
