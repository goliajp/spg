//! 9.2.0 — the keys 9.1.0 found, or did not find, among rows of the cold
//! tier, from its log.
//!
//! Each directory of `xtests/upgrade-fixtures/cold-keys-910` is what
//! spg-embedded 9.1.0 left with its process still running, `rows` as it logs
//! by default and `statements` with `SPG_WAL_ROW_REDO=0`. A freeze moved the
//! oldest rows of a table to the cold tier and a checkpoint followed, then:
//!
//! ```text
//!   two:   ev (kind int, v text), index ev_kind (kind), rows (5,x) frozen,
//!          then (5,y), (6,z) and a second freeze of one row
//!          UPDATE ev SET v = 'w' WHERE kind = 5
//!   dup:   ev, (5,x), (6,y), one frozen
//!          INSERT INTO ev VALUES (5,'x')
//!   dup2:  ev, (5,x), (6,y), (7,z), two frozen
//!          INSERT INTO ev VALUES (5,'x')
//!          UPDATE ev SET v = 'w' WHERE kind = 5
//!          DELETE FROM ev WHERE kind = 6
//!          BEGIN; UPDATE ev SET v = 'q' WHERE kind = 5; COMMIT
//!   arbiter…: t (id int PRIMARY KEY, a text), unique index t_lower
//!          (lower(a)), (1,x), (2,y), (3,z), the first frozen
//!          UPDATE t SET a = 'zz' WHERE id = 3     (not in arbiter-cold)
//!          ANALYZE t                              (arbiter-analyzed only)
//!          INSERT INTO t VALUES (4,'X') ON CONFLICT (lower(a)) DO NOTHING
//!          (arbiter-up: DO UPDATE SET a = 'q')
//!   oc-uuid: u (id uuid PRIMARY KEY, seq int, v int), index u_seq (seq),
//!          ('…1',5,0) frozen through u_seq
//!          INSERT INTO u VALUES ('…1',7,1) ON CONFLICT (id) DO UPDATE SET v = 9
//!   oc-composite: m (a int, b int, seq int, v int, PRIMARY KEY (a, b)),
//!          index m_seq (seq), (1,1,5,0) frozen through m_seq
//!          INSERT INTO m VALUES (1,1,7,1) ON CONFLICT (a, b) DO UPDATE SET v = 9
//!   oc-other-key: t (id int PRIMARY KEY, a text UNIQUE), (1,'x') frozen
//!          INSERT INTO t VALUES (1,'y') ON CONFLICT (a) DO UPDATE SET a = 'q'
//! ```
//!
//! `arbiter-killed` is `arbiter-cold` with the process ended and the database
//! opened before the INSERT.
//!
//! The rows below are what 9.1.0 read before its process ended. It updated
//! one of the two cold rows of `two` and lost the other, and it found the
//! cold `x` only for an ON CONFLICT whose index it could not descend: after
//! an ANALYZE had counted the cold rows, or, in `arbiter-cold`, after the
//! freeze had left its expression index incomplete. The log of
//! `arbiter-cold` holds the same records as that of `arbiter-killed`, where
//! 9.1.0 inserted `(4,X)`, so the replay inserts it in both, losing no row
//! 9.1.0 committed.

use spg_embedded::Database;
use spg_storage::Value;
use std::path::Path;

use super::replay_older_cold_writes_920::copy_tree;

fn replay(case: &str, table: &str, want: &str) {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/cold-keys-910")
        .join(case);
    let dir = tempfile::tempdir().unwrap();
    copy_tree(&fixture, dir.path());
    let path = dir.path().join("d.spgdb");
    let rows = format!("SELECT string_agg(t::text, ' ' ORDER BY t::text) FROM {table} t");
    {
        let mut db = Database::open_path(&path).unwrap();
        assert_eq!(
            db.query(&rows).unwrap(),
            [vec![Value::text(want)]],
            "{case}"
        );
        db.checkpoint().unwrap();
    }
    let mut db = Database::open_path(&path).unwrap();
    assert_eq!(
        db.query(&rows).unwrap(),
        [vec![Value::text(want)]],
        "{case} again"
    );
}

#[test]
fn replay_910_cold_key_writes_preserves_committed_results() {
    for (case, want) in [
        ("statements/two", "(5,w) (6,z)"),
        ("rows/two", "(5,w) (6,z)"),
        ("rows/dup", "(5,x) (5,x) (6,y)"),
        ("rows/dup2", "(5,q) (5,q) (7,z)"),
    ] {
        replay(case, "ev", want);
    }
}

#[test]
fn replay_910_on_conflict_finds_the_cold_rows_910_found() {
    for (case, want) in [
        ("statements/arbiter", "(1,x) (2,y) (3,zz) (4,X)"),
        ("statements/arbiter-up", "(1,x) (2,y) (3,zz) (4,X)"),
        ("statements/arbiter-cold", "(1,x) (2,y) (3,z) (4,X)"),
        ("statements/arbiter-killed", "(1,x) (2,y) (3,z) (4,X)"),
        ("statements/arbiter-analyzed", "(1,x) (2,y) (3,zz)"),
    ] {
        replay(case, "t", want);
    }
}

/// `t (id int PRIMARY KEY, v text)` with rows 1 to 4, the first two frozen,
/// a checkpoint, then `INSERT INTO arch SELECT * FROM t`: in `live` at once,
/// in `live-twice` after a second checkpoint, in `closed` after the database
/// was closed and opened, in `killed` after its process ended and it was
/// opened. 9.1.0 read the cold rows only before it was opened again, and
/// archived 4, 4, 2 and 2 rows. The logs cannot tell these apart: `killed`
/// holds the same records as `live`, `closed` the same as `live-twice`, the
/// checkpoint of a close being the same record as any other. The replay reads
/// the cold rows in all four, losing none 9.1.0 committed.
#[test]
fn replay_910_insert_select_reads_the_cold_rows() {
    for case in ["live", "live-twice", "closed", "killed"] {
        let case = format!("statements/{case}");
        replay(&case, "arch", "(1,a) (2,b) (3,c) (4,d)");
    }
}

/// 9.1.0 made no cold row hot for ON CONFLICT: the arbiter missed the cold
/// row and the INSERT added a second row with its key.
#[test]
fn replay_910_on_conflict_leaves_the_cold_rows_cold() {
    let uuid = "00000000-0000-0000-0000-000000000001";
    replay(
        "statements/oc-uuid",
        "u",
        &format!("({uuid},5,0) ({uuid},7,1)"),
    );
    replay("statements/oc-composite", "m", "(1,1,5,0) (1,1,7,1)");
    replay("statements/oc-other-key", "t", "(1,x) (1,y)");
}
