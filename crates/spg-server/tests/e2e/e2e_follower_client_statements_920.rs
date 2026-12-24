//! A follower's log holds its primary's records alone: what a client may
//! run there is answered and not logged.

use std::net::TcpStream;
use std::path::Path;

use crate::common::wal_log_bytes;
use crate::e2e_follower_position_920::{HOLD_AT, Primary, copied, held, hold_file, noise, stop};
use crate::e2e_table_locks_920::{connect, q, unique_dir};

/// Statements a read-only session runs that wrote records of their own.
const LOGGED: [(&str, &str); 8] = [
    ("SET work_mem = '8MB'", ""),
    ("SHOW work_mem", "8MB"),
    ("RESET work_mem", ""),
    ("SELECT set_config('work_mem', '9MB', false)", "9MB"),
    ("PREPARE one AS SELECT 1", ""),
    ("EXECUTE one", "1"),
    ("DEALLOCATE one", ""),
    ("REINDEX TABLE pk", ""),
];

fn answered(s: &mut TcpStream) {
    for (sql, want) in LOGGED {
        assert_eq!(q(s, sql).map(|r| r.concat()), Ok(want.into()), "{sql}");
    }
    q(s, "BEGIN ISOLATION LEVEL REPEATABLE READ").unwrap();
    assert_eq!(q(s, "SELECT count(*) > 0 FROM pk"), Ok(vec!["t".into()]));
    q(s, "COMMIT").unwrap();
}

fn files(dir: &Path) -> (Vec<u8>, Vec<u8>) {
    (
        wal_log_bytes(&dir.join("d.wal")),
        std::fs::read(dir.join("d.wal.follow_base")).unwrap(),
    )
}

#[test]
fn a_followers_client_writes_nothing_to_its_log() {
    let mut p = Primary::new();
    let mut f = p.follower(&unique_dir(), &[]);
    copied(&mut f);
    p.followed_by(&mut f, "live");
    let before = files(&f.dir);
    let mut client = connect(&f.pg);
    answered(&mut client);
    drop(client);
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(before == files(&f.dir), "the log or its pair changed");
    let mut f = p.follower(&stop(f), &[]);
    p.followed_by(&mut f, "after a restart");
}

/// Between two frames of one transaction of the primary.
#[test]
fn a_client_between_two_frames_of_a_transaction_does_not_end_it() {
    let mut p = Primary::new();
    let dir = unique_dir();
    let hold = hold_file(&dir);
    let at = format!("frame:3:{}", hold.display());
    let mut f = p.follower(&dir, &[(HOLD_AT, at.as_str())]);
    copied(&mut f);
    p.run("BEGIN");
    p.run("INSERT INTO nk VALUES (2)");
    p.run("CREATE TABLE big (a int, s text)");
    p.run(&format!("INSERT INTO big VALUES (1, '{}')", noise(12000)));
    p.run("UPDATE uk SET n = n + 1");
    p.run("COMMIT");
    let go_on = held(&hold);
    let mut client = connect(&f.pg);
    answered(&mut client);
    drop(client);
    go_on();
    p.followed_by(&mut f, "live");
    let mut f = p.follower(&stop(f), &[]);
    p.followed_by(&mut f, "after a restart");
    let big = "SELECT md5(string_agg(s, '')) FROM big";
    assert_eq!(q(&mut f.s, big), q(&mut p.s, big));
}
