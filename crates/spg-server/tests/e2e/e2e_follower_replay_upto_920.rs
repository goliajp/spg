//! `SPG_REPLAY_UPTO` holds records of the log back for one start. A follower
//! asks its primary for what is behind its log's end, so what it held back
//! never came, and a checkpoint made that permanent.

use std::collections::BTreeMap;
use std::path::Path;

use crate::common::{ChildGuard, wal_log_bytes};
use crate::e2e_drop_column_920::one;
use crate::e2e_follower_position_920::{Primary, copied, exit_code, server, stop};
use crate::e2e_follower_refused_record_920::Heard;
use crate::e2e_table_locks_920::{connect, unique_dir};

const UPTO: &str = "SPG_REPLAY_UPTO";
const NK: &str = "SELECT string_agg(id::text, ',' ORDER BY id) FROM nk";

/// Every file of the directory but the server's error output.
fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.file_type().unwrap().is_file() && entry.file_name() != "said")
        .map(|entry| {
            let name = entry.file_name().into_string().unwrap();
            (name, std::fs::read(entry.path()).unwrap())
        })
        .collect()
}

/// The rows of `nk` a start without a primary shows.
fn alone_shows(dir: &Path, env: &[(&str, &str)]) -> String {
    let (child, addrs) = server(dir, env).spawn();
    let _child = ChildGuard(child);
    one(&mut connect(addrs.pgwire.as_ref().unwrap()), NK)
}

/// Killed with its log at `row 1, row 2, row 3`, and where row 2 ends in it.
fn killed_with_three_rows(p: &mut Primary) -> (std::path::PathBuf, usize) {
    let mut f = p.follower(&unique_dir(), &[]);
    copied(&mut f);
    p.run("INSERT INTO nk VALUES (2)");
    p.followed_by(&mut f, "row 2");
    let row_2 = wal_log_bytes(&f.dir.join("d.wal")).len();
    p.run("INSERT INTO nk VALUES (3)");
    p.followed_by(&mut f, "row 3");
    (stop(f), row_2)
}

#[test]
fn a_follower_does_not_start_in_front_of_its_logs_end() {
    let mut p = Primary::new();
    let (dir, row_2) = killed_with_three_rows(&mut p);
    let wal = dir.join("d.wal");
    let end = wal_log_bytes(&wal).len();
    let before = files(&dir);
    for upto in [0, row_2, end - 1] {
        let mut f = Heard::start(&dir, &p.repl, &[(UPTO, &upto.to_string())]);
        assert_eq!(exit_code(&mut f.child), Some(1), "{upto}: {}", f.read());
        let want = format!(
            "spg-server: fatal: SPG_REPLAY_UPTO={upto} is in front of the end of {} ({end}) and \
             SPG_FOLLOW_OF is set: a follower's position is its log's end. Start without one of \
             the two. No file was changed.\n",
            wal.display()
        );
        assert!(f.read().ends_with(&want), "{upto}: {}", f.read());
        assert!(files(&dir) == before, "{upto}: a file was changed");
    }
    let mut f = p.follower(&dir, &[]);
    p.followed_by(&mut f, "started without the variable");
}

/// A killed follower's log runs on in zeros behind its last record: where the
/// records end holds nothing back, and neither does an offset in the zeros.
#[test]
fn a_follower_starts_with_replay_up_to_its_logs_end_or_behind_it() {
    let mut p = Primary::new();
    let (mut dir, _) = killed_with_three_rows(&mut p);
    for behind in [0, 1] {
        let wal = dir.join("d.wal");
        let upto = wal_log_bytes(&wal).len() + behind;
        let len = std::fs::metadata(&wal).unwrap().len();
        assert!(len > upto as u64, "no zeros behind {upto}");
        let mut f = Heard::start(&dir, &p.repl, &[(UPTO, &upto.to_string())]).follower(&dir);
        p.followed_by(&mut f, &format!("{behind} behind the end"));
        dir = stop(f);
    }
}

#[test]
fn a_start_without_a_primary_still_holds_records_back() {
    let mut p = Primary::new();
    let (dir, row_2) = killed_with_three_rows(&mut p);
    assert_eq!(alone_shows(&dir, &[(UPTO, &row_2.to_string())]), "1,2");
    assert_eq!(alone_shows(&dir, &[]), "1,2,3");
}
