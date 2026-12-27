//! 9.2.0 — a `BEGIN` in a block that `COMMIT AND CHAIN` or `ROLLBACK AND
//! CHAIN` opened.
//!
//! PostgreSQL warns (25001) and goes on in the same transaction. On the native
//! protocol the first BEGIN of such a block took away the copy of the database
//! that held what the block had done, and its COMMIT left every session
//! without a single table until the next start; a CHECKPOINT in between made
//! that last. So most scenes end with a CHECKPOINT, and are read again after
//! two forced stops. `u` is a table that no scene writes.
//!
//! The answers are those of PostgreSQL 18.6; those of the MySQL scene follow
//! MySQL's rule that BEGIN commits the open transaction. The `!` lines are what the log of
//! the native protocol still loses: it holds the second BEGIN, and recovery
//! and a follower take back what the block did before it.

use crate::e2e_copies_see_in_place_writes_920::play;

#[test]
fn a_begin_in_a_block_that_and_chain_opened() {
    play::all(include_str!("e2e_begin_after_chain_920/read_committed.txt"));
}

#[test]
fn a_begin_in_a_block_with_one_snapshot_that_and_chain_opened() {
    play::all(include_str!(
        "e2e_begin_after_chain_920/repeatable_read.txt"
    ));
}
