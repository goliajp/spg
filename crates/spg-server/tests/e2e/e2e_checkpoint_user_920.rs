//! 9.2.0 — the manifest tells two snapshots of a database with users apart.
//!
//! Such a snapshot ends in its own CRC-32, and the CRC-32 of a file like
//! that is one constant. The manifest stored it, so a checkpoint's new
//! manifest also fitted the old snapshot: stopped between the two, the next
//! start skipped the whole WAL and every row since the last finished
//! checkpoint was gone.

use super::e2e_wal_sessions_920::{connect, crash, ids, ok, query, unique_dir};
use crate::common;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;

use spg_manifest::{CatalogManifest, SELF_CHECKED, manifest_path, snapshot_crc32};

const IDS: &str = "SELECT id FROM t ORDER BY id";

fn builder(dir: &Path) -> common::ServerBuilder {
    common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
}

/// A start of a database nobody has a login for.
fn plain_server(dir: &Path) -> (common::ChildGuard, String) {
    let (raw, addrs) = builder(dir).spawn();
    (common::ChildGuard(raw), addrs.pgwire.expect("pgwire"))
}

/// A start that lets the test's client, `bench`, in without its password.
fn trusting_server(dir: &Path, env: &[(&str, &str)]) -> (common::ChildGuard, String) {
    let hba = dir.join("hba.conf");
    if !hba.exists() {
        std::fs::write(&hba, "host all all 127.0.0.1/32 trust\n").unwrap();
    }
    let mut b = builder(dir).env("SPG_HBA_FILE", hba.to_str().unwrap());
    for (k, v) in env {
        b = b.env(*k, *v);
    }
    let (raw, addrs) = b.spawn();
    (common::ChildGuard(raw), addrs.pgwire.expect("pgwire"))
}

/// [`trusting_server`] with `bench` as the admin, made by the first such start.
fn user_server(dir: &Path, env: &[(&str, &str)]) -> (common::ChildGuard, String) {
    let mut all = vec![("POSTGRES_USER", "bench"), ("POSTGRES_PASSWORD", "pw")];
    all.extend_from_slice(env);
    trusting_server(dir, &all)
}

/// A client on a maintenance name, which leaves the home database unnamed.
fn maintenance(addr: &str) -> TcpStream {
    connect(addr, &[("database", "postgres")])
}

/// `CHECKPOINT` on a server started with the chaos exit.
fn checkpoint_exits(mut conn: TcpStream, mut guard: common::ChildGuard) {
    let mut q = b"CHECKPOINT\0".to_vec();
    let mut msg = vec![b'Q'];
    msg.extend_from_slice(&((q.len() + 4) as u32).to_be_bytes());
    msg.append(&mut q);
    conn.write_all(&msg).unwrap();
    let mut sink = [0u8; 256];
    while matches!(conn.read(&mut sink), Ok(n) if n > 0) {}
    let status = guard.0.wait().expect("the server exits");
    assert_eq!(status.code(), Some(86), "the chaos exit ran");
}

fn snapshot(dir: &Path) -> Vec<u8> {
    std::fs::read(dir.join("d.spgdb")).expect("snapshot")
}

pub(crate) fn manifest(dir: &Path) -> CatalogManifest {
    let bytes = std::fs::read(manifest_path(&dir.join("d.spgdb"))).expect("manifest");
    CatalogManifest::deserialize(&bytes).expect("manifest parses")
}

/// Without this a test could pass on a snapshot that never had the problem.
fn assert_user_on_disk(dir: &Path) {
    assert_eq!(
        spg_crypto::crc32::crc32(&snapshot(dir)),
        SELF_CHECKED,
        "the snapshot of a database with a user ends in its own CRC-32"
    );
}

#[test]
fn a_checkpoint_with_a_user_stopped_at_any_step_recovers_every_row_once() {
    for step in 1..=3 {
        let dir = unique_dir(&format!("user-ckpt-{step}"));
        let (guard, addr) = user_server(&dir, &[]);
        let mut a = connect(&addr, &[]);
        ok(&mut a, "CREATE TABLE t (id INT)");
        ok(&mut a, "INSERT INTO t VALUES (1)");
        ok(&mut a, "CHECKPOINT");
        crash(guard);
        assert_user_on_disk(&dir);

        let exit_after = step.to_string();
        let (guard, addr) = user_server(&dir, &[("SPG_CHAOS_CHECKPOINT_EXIT_AFTER", &exit_after)]);
        let mut a = connect(&addr, &[]);
        ok(&mut a, "INSERT INTO t VALUES (2), (3)");
        checkpoint_exits(a, guard);

        let (guard, addr) = user_server(&dir, &[]);
        let mut a = connect(&addr, &[]);
        assert_eq!(ids(&mut a, IDS), "1 2 3", "step {step}");
        // past every length the old file had
        for i in 4..=40 {
            ok(&mut a, &format!("INSERT INTO t VALUES ({i})"));
        }
        crash(guard);
        let (_guard, addr) = user_server(&dir, &[]);
        let mut a = connect(&addr, &[]);
        assert_eq!(ids(&mut a, "SELECT count(*) FROM t"), "40", "step {step}");
    }
}

#[test]
fn a_first_checkpoint_with_a_user_stopped_at_any_step_keeps_the_table() {
    for step in 1..=3 {
        let dir = unique_dir(&format!("user-first-ckpt-{step}"));
        let exit_after = step.to_string();
        let (guard, addr) = user_server(&dir, &[("SPG_CHAOS_CHECKPOINT_EXIT_AFTER", &exit_after)]);
        let mut a = connect(&addr, &[]);
        ok(&mut a, "CREATE TABLE t (id INT)");
        ok(&mut a, "INSERT INTO t VALUES (1), (2)");
        checkpoint_exits(a, guard);
        assert_user_on_disk(&dir);

        let (_guard, addr) = user_server(&dir, &[]);
        let mut a = connect(&addr, &[]);
        assert_eq!(ids(&mut a, IDS), "1 2", "step {step}");
    }
}

/// Make `path` refuse new files. False for root, who writes there anyway.
#[cfg(unix)]
fn unwritable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o555)).unwrap();
    let probe = path.join("probe");
    if std::fs::File::create(&probe).is_err() {
        return true;
    }
    std::fs::remove_file(&probe).unwrap();
    writable(path);
    let path = path.display();
    eprintln!("root: {path} stays writable, this part only checks the rows");
    false
}

#[cfg(unix)]
fn writable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[test]
fn a_checkpoint_whose_snapshot_cannot_be_written_loses_nothing() {
    let dir = unique_dir("user-ckpt-unwritable");
    let (guard, addr) = user_server(&dir, &[]);
    let mut a = connect(&addr, &[]);
    ok(&mut a, "CREATE TABLE t (id INT)");
    ok(&mut a, "INSERT INTO t VALUES (1)");
    ok(&mut a, "CHECKPOINT");
    ok(&mut a, "INSERT INTO t VALUES (2), (3)");
    let blocked = unwritable(&dir);
    let refused = query(&mut a, "CHECKPOINT");
    ok(&mut a, "INSERT INTO t VALUES (4)");
    crash(guard);
    writable(&dir);
    if blocked {
        let refused = refused.expect_err("the snapshot has nowhere to go");
        assert!(refused.contains("snapshot write failed"), "{refused}");
    }
    assert_user_on_disk(&dir);

    let (_guard, addr) = user_server(&dir, &[]);
    let mut a = connect(&addr, &[]);
    assert_eq!(ids(&mut a, IDS), "1 2 3 4");
}

/// Rows 1, 2, 3 in a log, and a start that saved the first admin's snapshot
/// over it. Returns the snapshot and the baseline of its manifest.
fn admin_over_a_log(dir: &Path) -> (Vec<u8>, u64) {
    let (guard, addr) = plain_server(dir);
    let mut a = maintenance(&addr);
    ok(&mut a, "CREATE TABLE t (id INT)");
    ok(&mut a, "INSERT INTO t VALUES (1), (2), (3)");
    crash(guard);
    let (guard, addr) = user_server(dir, &[]);
    assert_eq!(ids(&mut maintenance(&addr), IDS), "1 2 3");
    crash(guard);
    assert_user_on_disk(dir);
    let (saved, m) = (snapshot(dir), manifest(dir));
    assert!(m.wal_baseline_offset > 0, "the snapshot holds the log");
    assert_ne!(m.catalog_crc32, SELF_CHECKED, "it names this snapshot");
    assert_eq!(m.catalog_crc32, snapshot_crc32(&saved));
    (saved, m.wal_baseline_offset)
}

#[test]
fn a_manifest_in_the_older_form_is_read_as_before() {
    let dir = unique_dir("user-older-form");
    admin_over_a_log(&dir);
    let older = CatalogManifest {
        catalog_crc32: SELF_CHECKED,
        ..manifest(&dir)
    };
    std::fs::write(manifest_path(&dir.join("d.spgdb")), older.serialize()).unwrap();

    let (guard, addr) = user_server(&dir, &[]);
    ok(&mut maintenance(&addr), "INSERT INTO t VALUES (9)");
    crash(guard);
    let (_guard, addr) = user_server(&dir, &[]);
    assert_eq!(ids(&mut maintenance(&addr), IDS), "1 2 3 9");
}

/// Starts that cannot write one of the two files they save.
#[cfg(unix)]
#[test]
fn a_start_that_cannot_finish_saving_reads_as_before() {
    the_manifest_cannot_be_written();
    the_snapshot_cannot_be_written();
    a_user_made_by_sql_and_no_manifest();
    a_user_made_by_sql_no_snapshot_then_no_manifest();
    a_cut_start_after_a_rewritten_manifest();
}

#[cfg(unix)]
const NAMED: &[(&str, &str)] = &[("POSTGRES_DB", "app")];

#[cfg(unix)]
fn the_manifest_cannot_be_written() {
    let dir = unique_dir("save-no-manifest");
    let (saved, _) = admin_over_a_log(&dir);
    let before = manifest(&dir);
    let blocked = unwritable(&dir.join("d.spg"));
    let (guard, addr) = user_server(&dir, NAMED);
    assert_eq!(ids(&mut maintenance(&addr), IDS), "1 2 3");
    crash(guard);
    writable(&dir.join("d.spg"));
    if blocked {
        assert_eq!(snapshot(&dir), saved, "nothing was persisted");
        assert_eq!(manifest(&dir), before);
    }

    let (guard, addr) = user_server(&dir, NAMED);
    assert_eq!(ids(&mut maintenance(&addr), IDS), "1 2 3");
    crash(guard);
    let named = snapshot(&dir);
    assert_ne!(named, saved, "the name was there to be saved");
    assert_eq!(manifest(&dir).catalog_crc32, snapshot_crc32(&named));
    let (_guard, addr) = user_server(&dir, NAMED);
    assert_eq!(ids(&mut maintenance(&addr), IDS), "1 2 3");
}

#[cfg(unix)]
fn the_snapshot_cannot_be_written() {
    let dir = unique_dir("save-no-snapshot");
    let (saved, baseline) = admin_over_a_log(&dir);
    let blocked = unwritable(&dir);
    let (guard, addr) = user_server(&dir, NAMED);
    let mut a = maintenance(&addr);
    assert_eq!(ids(&mut a, IDS), "1 2 3");
    ok(&mut a, "INSERT INTO t VALUES (4)");
    crash(guard);
    writable(&dir);
    if blocked {
        let m = manifest(&dir);
        assert_eq!(m.catalog_crc32, SELF_CHECKED, "rewritten first");
        assert_eq!(m.wal_baseline_offset, baseline);
        assert_eq!(snapshot(&dir), saved);
    }
    let (_guard, addr) = user_server(&dir, NAMED);
    assert_eq!(ids(&mut maintenance(&addr), IDS), "1 2 3 4");
}

/// A snapshot without users beside the manifest of one with: the user came
/// by `CREATE USER` and the checkpoint after it stopped behind its manifest.
/// Returns the snapshot and the manifest.
#[cfg(unix)]
fn a_user_only_in_the_log(dir: &Path) -> (Vec<u8>, CatalogManifest) {
    let (guard, addr) = plain_server(dir);
    let mut a = maintenance(&addr);
    ok(&mut a, "CREATE TABLE t (id INT)");
    ok(&mut a, "INSERT INTO t VALUES (1)");
    ok(&mut a, "CHECKPOINT");
    ok(&mut a, "CREATE USER bench WITH PASSWORD 'pw' SUPERUSER");
    crash(guard);
    let (guard, addr) = trusting_server(dir, &[("SPG_CHAOS_CHECKPOINT_EXIT_AFTER", "1")]);
    let mut a = maintenance(&addr);
    ok(&mut a, "INSERT INTO t VALUES (2), (3)");
    checkpoint_exits(a, guard);
    let (bare, m) = (snapshot(dir), manifest(dir));
    assert_ne!(spg_crypto::crc32::crc32(&bare), SELF_CHECKED);
    assert!(m.wal_baseline_offset > 0);
    (bare, m)
}

#[cfg(unix)]
fn a_user_made_by_sql_and_no_manifest() {
    let dir = unique_dir("save-sql-user");
    a_user_only_in_the_log(&dir);
    unwritable(&dir.join("d.spg"));
    let (guard, addr) = trusting_server(&dir, NAMED);
    assert_eq!(ids(&mut maintenance(&addr), IDS), "1 2 3");
    crash(guard);
    writable(&dir.join("d.spg"));
    let (_guard, addr) = trusting_server(&dir, NAMED);
    assert_eq!(ids(&mut maintenance(&addr), IDS), "1 2 3");
}

/// The rewritten manifest beside the old snapshot, then beside the new one.
#[cfg(unix)]
fn a_user_made_by_sql_no_snapshot_then_no_manifest() {
    let dir = unique_dir("save-sql-user-twice");
    let (bare, m) = a_user_only_in_the_log(&dir);
    let older = CatalogManifest {
        catalog_crc32: SELF_CHECKED,
        ..m
    };
    let blocked = unwritable(&dir);
    let (guard, addr) = trusting_server(&dir, NAMED);
    assert_eq!(ids(&mut maintenance(&addr), IDS), "1 2 3");
    crash(guard);
    writable(&dir);
    if blocked {
        assert_eq!(snapshot(&dir), bare);
        assert_eq!(manifest(&dir), older);
    }

    let blocked = unwritable(&dir.join("d.spg"));
    let (guard, addr) = trusting_server(&dir, NAMED);
    assert_eq!(ids(&mut maintenance(&addr), IDS), "1 2 3");
    crash(guard);
    writable(&dir.join("d.spg"));
    if blocked {
        assert_user_on_disk(&dir);
        assert_eq!(manifest(&dir), older);
    }
    let (_guard, addr) = trusting_server(&dir, NAMED);
    assert_eq!(ids(&mut maintenance(&addr), IDS), "1 2 3");
}

/// The rewritten manifest beside the old snapshot, then starts that read
/// none of the log: the snapshot they save holds less than its baseline says.
#[cfg(unix)]
fn a_cut_start_after_a_rewritten_manifest() {
    let dir = unique_dir("save-cut-start");
    a_user_only_in_the_log(&dir);
    let older = CatalogManifest {
        catalog_crc32: SELF_CHECKED,
        ..manifest(&dir)
    };
    std::fs::write(manifest_path(&dir.join("d.spgdb")), older.serialize()).unwrap();

    let blocked = unwritable(&dir);
    let (guard, addr) = user_server(&dir, &[("SPG_REPLAY_UPTO", "0")]);
    assert_eq!(ids(&mut maintenance(&addr), IDS), "1");
    crash(guard);
    writable(&dir);
    if blocked {
        let m = manifest(&dir);
        assert_eq!(m.catalog_crc32, SELF_CHECKED);
        assert_eq!(m.wal_baseline_offset, 0, "the snapshot holds none of it");
    }
    unwritable(&dir.join("d.spg"));
    let (guard, addr) = user_server(&dir, &[("SPG_REPLAY_UPTO", "0")]);
    assert_eq!(ids(&mut maintenance(&addr), IDS), "1");
    crash(guard);
    writable(&dir.join("d.spg"));
    assert_user_on_disk(&dir);
    let (_guard, addr) = trusting_server(&dir, &[]);
    assert_eq!(ids(&mut maintenance(&addr), IDS), "1 2 3");
}
