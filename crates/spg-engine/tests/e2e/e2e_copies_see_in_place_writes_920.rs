//! 9.2.0 — two engine handles, one block on a copy of the database and one
//! that writes the committed tables in place.
//!
//! The engine without a server around it: A's block makes a table, so it goes
//! on in a copy, and inserts into `t`; B's block, on a handle and a thread of
//! its own, deletes or updates another row of `t`. Whichever commits first,
//! both changes are there afterwards. The rows are PostgreSQL 18.6's.

use std::sync::Barrier;

use crate::e2e_engine_handles_920::{cells, root, write};
use spg_engine::{Engine, TxId};

#[derive(Clone, Copy, Debug, PartialEq)]
enum First {
    A,
    B,
    /// Both COMMITs set off at once.
    Neither,
}

/// A transaction block on a handle of its own, and what went wrong in it.
struct Block {
    e: Engine,
    session: u32,
    tx: TxId,
    refused: Vec<String>,
}

impl Block {
    fn begin(mut e: Engine, session: u32, begin: &str) -> Self {
        let tx = e.alloc_tx_id();
        let refused = Vec::new();
        let mut block = Self {
            e,
            session,
            tx,
            refused,
        };
        block.run(begin);
        // in place, as the server runs a block
        block.e.begin_row_redo(tx);
        block
    }

    fn run(&mut self, sql: &str) {
        self.e.set_current_session(self.session);
        if let Err(why) = self.e.enter_write().execute_in(sql, self.tx) {
            self.refused.push(format!("{sql}: {why:?}"));
        }
    }
}

/// The rows of `t` after both blocks, or what was refused.
fn played(key: &str, change: &str, first: First) -> String {
    let mut r = root();
    let (mut c, a, b) = (r.connect(), r.connect(), r.connect());
    write(&mut c, &format!("CREATE TABLE t (i int{key}, j int)"));
    write(&mut c, "INSERT INTO t VALUES (1, 1), (2, 2), (3, 3)");
    let gate = Barrier::new(2);
    let refused = std::thread::scope(|s| {
        let a = s.spawn(|| {
            let mut a = Block::begin(a, 1, "BEGIN ISOLATION LEVEL REPEATABLE READ");
            a.run("CREATE TABLE z (i int)");
            a.run("INSERT INTO t VALUES (4, 4)");
            gate.wait(); // B's turn
            gate.wait(); // B has written
            if first == First::B {
                gate.wait();
            }
            a.run("COMMIT");
            if first == First::A {
                gate.wait();
            }
            a.refused
        });
        let b = s.spawn(|| {
            gate.wait();
            let mut b = Block::begin(b, 2, "BEGIN");
            b.run(change);
            gate.wait();
            if first == First::A {
                gate.wait();
            }
            b.run("COMMIT");
            if first == First::B {
                gate.wait();
            }
            b.refused
        });
        [a.join().unwrap(), b.join().unwrap()].concat()
    });
    if !refused.is_empty() {
        return refused.join("; ");
    }
    cells(&mut c, "SELECT i, j FROM t ORDER BY i, j")
}

#[test]
fn a_copy_keeps_what_another_handle_wrote_in_place() {
    let mut told = Vec::new();
    for key in ["", " PRIMARY KEY"] {
        for (change, want) in [
            ("DELETE FROM t WHERE i = 1", "2:2,3:3,4:4"),
            ("UPDATE t SET j = 10 WHERE i = 1", "1:10,2:2,3:3,4:4"),
        ] {
            for first in [First::A, First::B, First::Neither] {
                let rounds = if first == First::Neither { 20 } else { 1 };
                let wrong = (0..rounds)
                    .map(|_| played(key, change, first))
                    .find(|got| got != want);
                if let Some(got) = wrong {
                    told.push(format!(
                        "t (i{key}), {change}, first to commit {first:?}: {got}, PostgreSQL {want}"
                    ));
                }
            }
        }
    }
    assert!(told.is_empty(), "{}", told.join("\n"));
}
