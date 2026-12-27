//! 9.2.0 — a block at work on a copy of the database, beside rows another
//! block writes in the committed tables.
//!
//! A block that makes a table, draws from a sequence or grants a right goes
//! on in a copy of the database; a block that only writes rows writes them in
//! the committed tables. When the first one commits, what the second one
//! deleted or updated has to stay deleted or updated, whichever commits
//! first, and it has to be in the log. Until then a READ COMMITTED block on a
//! copy sees what others committed.
//!
//! The scenes are in the files beside this one, their answers and rows those
//! of PostgreSQL 18.6. Each is played on servers of its own with no other
//! connection, because a reader beside the blocks changes what they see, in
//! the simple and the extended protocol; and the rows are read online, on a
//! follower and after each of two starts that follow a forced stop.
//! `other_causes.txt` holds the scenes that also differ for another reason:
//! a row lost by a block on an imported snapshot, a refusal of a SERIALIZABLE
//! COMMIT, a function's NULL, the wording of a 40001. `before_commit.txt`
//! holds those of a block that reads, or whose keys are checked against, what
//! another one wrote in place while it is still at work. In `undone_copy.txt`
//! and `undone_copy2.txt` some differ because a statement after a caught error
//! answers 25P02 in a transaction block, or because a GRANT in one does not
//! wait and loses rows others commit. What SPG says in them today is written
//! down beside PostgreSQL's answers, and a test is red as soon as it says
//! anything else.

pub(crate) mod play;
mod session;

use std::time::Duration;

use crate::common::{self, wait_until};
use crate::e2e_table_locks_920::unique_dir;
use session::Session;

#[test]
fn a_copy_commits_beside_a_delete_or_an_update() {
    play::all(include_str!(
        "e2e_copies_see_in_place_writes_920/blocks.txt"
    ));
}

#[test]
fn every_way_to_write_a_row_in_place() {
    play::all(include_str!(
        "e2e_copies_see_in_place_writes_920/b_statements.txt"
    ));
}

#[test]
fn every_way_to_write_a_row_in_place_continued() {
    play::all(include_str!(
        "e2e_copies_see_in_place_writes_920/b_statements2.txt"
    ));
}

#[test]
fn every_way_onto_a_copy() {
    play::all(include_str!(
        "e2e_copies_see_in_place_writes_920/a_statements.txt"
    ));
}

#[test]
fn a_copy_reads_and_writes_by_what_others_committed() {
    play::all(include_str!(
        "e2e_copies_see_in_place_writes_920/other_reads.txt"
    ));
}

#[test]
fn a_copy_reads_and_writes_by_what_others_committed_continued() {
    play::all(include_str!(
        "e2e_copies_see_in_place_writes_920/other_reads2.txt"
    ));
}

#[test]
fn partitions_and_waits_for_a_lock() {
    play::all(include_str!(
        "e2e_copies_see_in_place_writes_920/partitions.txt"
    ));
}

#[test]
fn a_copy_commits_after_a_statement_was_undone() {
    play::all(include_str!(
        "e2e_copies_see_in_place_writes_920/undone.txt"
    ));
}

#[test]
fn a_copy_commits_after_something_on_it_was_undone() {
    play::all(include_str!(
        "e2e_copies_see_in_place_writes_920/undone_copy.txt"
    ));
}

#[test]
fn a_copy_commits_after_something_on_it_was_undone_continued() {
    play::all(include_str!(
        "e2e_copies_see_in_place_writes_920/undone_copy2.txt"
    ));
}

#[test]
fn scenes_that_differ_for_another_reason_too() {
    play::all(include_str!(
        "e2e_copies_see_in_place_writes_920/other_causes.txt"
    ));
}

#[test]
fn a_copy_at_work_beside_rows_written_in_place() {
    play::all(include_str!(
        "e2e_copies_see_in_place_writes_920/before_commit.txt"
    ));
}

/// A MySQL session's COMMIT installs its copy whole. What others made,
/// dropped, said or granted meanwhile is not a table's rows.
#[test]
fn what_others_made_beside_a_mysql_block_stays() {
    play::all(include_str!(
        "e2e_copies_see_in_place_writes_920/registries.txt"
    ));
}

/// A block that wrote rows in place goes on in a copy: what others committed
/// before that is no change of its own, and a row they changed is still
/// refused to a block with one snapshot.
#[test]
fn a_block_goes_on_in_a_copy_after_it_wrote_in_place() {
    play::all(include_str!("e2e_copies_see_in_place_writes_920/moved.txt"));
}

/// Such a block's COMMIT checks its keys against the tables it has not written
/// as they are then, also when nothing but a DELETE of another block changed
/// them after it went on in a copy.
#[test]
fn keys_are_checked_by_what_others_commit_after_the_move() {
    play::all(include_str!("e2e_copies_see_in_place_writes_920/keys.txt"));
}

/// A statement of the block wrote and a later one failed: COMMIT answers
/// ROLLBACK, and what was written is nowhere, after a restart either.
#[test]
fn a_block_that_failed_leaves_nothing() {
    play::all(include_str!(
        "e2e_copies_see_in_place_writes_920/failed.txt"
    ));
}

/// What a block did in part is undone by EXCEPTION, by a savepoint, or because
/// its DO waited and ran again; the block then writes a table that another
/// block's committed rows are in.
#[test]
fn a_block_undoes_a_part_and_keeps_what_others_committed() {
    play::all(include_str!(
        "e2e_copies_see_in_place_writes_920/undone_in_part.txt"
    ));
}

/// Run a statement that PostgreSQL answers with `want`.
fn run(s: &mut Session, sql: &str, want: &str) {
    assert_eq!(s.ask(sql, false).as_deref(), Some(want), "{sql}");
}

/// The rows a subscription applies take the part of A: they arrive and are
/// committed while B's DELETE is open. PostgreSQL ends with the same rows when
/// a session inserts the row there instead.
#[test]
fn rows_of_a_subscription_arrive_beside_an_open_delete() {
    common::cleanup::end_servers_if_broken_off();
    let dir = unique_dir();
    let (publisher, p_addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("p.db"))
        .arg("-")
        .arg_path(&dir.join("p.wal"))
        .with_repl()
        .with_logical_wal()
        .with_pgwire()
        .spawn();
    let publisher = common::ChildGuard(publisher);
    let (subscriber, s_addrs) = play::serve(&dir, "s", None);
    let mut p = Session::postgres(p_addrs.pgwire.as_deref().unwrap());
    let mut b = Session::postgres(s_addrs.pgwire.as_deref().unwrap());
    let table = "CREATE TABLE t (i int PRIMARY KEY, j int)";
    for s in [&mut p, &mut b] {
        run(s, table, "CREATE TABLE");
        run(
            s,
            "INSERT INTO t VALUES (1, 1), (2, 2), (3, 3)",
            "INSERT 0 3",
        );
    }
    run(
        &mut p,
        "CREATE PUBLICATION pb FOR TABLE t",
        "CREATE PUBLICATION",
    );
    let (host, port) = p_addrs.repl.as_deref().unwrap().split_once(':').unwrap();
    let subscribe = format!(
        "CREATE SUBSCRIPTION sb CONNECTION 'host={host} port={port}' \
         PUBLICATION pb WITH (copy_data = false)"
    );
    run(&mut b, &subscribe, "CREATE SUBSCRIPTION");
    // the stream is up once a row of the publisher has come through
    run(&mut p, "INSERT INTO t VALUES (5, 5)", "INSERT 0 1");
    let all = "SELECT i, j FROM t ORDER BY i, j";
    let arrived = |b: &mut Session, row: &str| {
        wait_until(Duration::from_secs(15), || b.rows(all).contains(row))
    };
    assert!(arrived(&mut b, "(5,5)"), "the subscription does not stream");
    run(&mut b, "BEGIN", "BEGIN");
    run(&mut b, "DELETE FROM t WHERE i = 1", "DELETE 1");
    run(&mut p, "INSERT INTO t VALUES (4, 4)", "INSERT 0 1");
    assert!(arrived(&mut b, "(4,4)"), "the row did not arrive");
    run(&mut b, "COMMIT", "COMMIT");
    let reads = [(all, "(2,2) (3,3) (4,4) (5,5)")];
    let mut told = play::read("online", &s_addrs, &reads);
    drop(publisher);
    told.extend(play::after_stops(&dir, "s", subscriber, &reads));
    assert!(told.is_empty(), "{}", told.join("\n"));
}
