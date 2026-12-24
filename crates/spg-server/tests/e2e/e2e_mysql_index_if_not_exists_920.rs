//! `CREATE INDEX IF NOT EXISTS` over a name the table has in another case, on
//! the MySQL port: this release skips it. 9.1.0 built a second index there, so a log of it stops the start.
//!
//! `mysql-index-if-not-exists/910-wal` is what release 9.1.0
//! (`goliakk/spg:9.1.0`, run with `SPG_WAL_ROW_REDO=0`) left when killed after
//! these statements on its MySQL port:
//!
//! ```text
//!   CREATE TABLE t (id INT PRIMARY KEY, a INT, b INT)
//!   CREATE INDEX n ON t (a)
//!   CREATE INDEX IF NOT EXISTS `N` ON t (b)                               built
//! ```

use std::net::TcpStream;
use std::path::Path;

use crate::e2e_comments_920::copy_dir;
use crate::e2e_mysql_nonstrict_update_null_920::rows;
use crate::e2e_mysqlwire_query::{
    auth_open_mode, exec_ok, read_lenenc, read_packet, spawn, write_packet,
};
use crate::e2e_mysqlwire_stmt::{read_prepare_ok, send_prepare};
use crate::e2e_replay_older_public_view_writes_920::start_refuses;
use crate::e2e_table_locks_920::unique_dir;

/// The OK packet's warning count, or the errno of an ERR packet.
pub(crate) fn read_answer(s: &mut TcpStream) -> Result<u16, u16> {
    let (_, p) = read_packet(s);
    if p[0] == 0xff {
        return Err(u16::from_le_bytes([p[1], p[2]]));
    }
    assert_eq!(p[0], 0, "{}", String::from_utf8_lossy(&p));
    let (_, affected) = read_lenenc(&p, 1);
    let (_, id) = read_lenenc(&p, 1 + affected);
    let at = 1 + affected + id + 2;
    Ok(u16::from_le_bytes([p[at], p[at + 1]]))
}

/// `sql`, which has no parameter, by COM_STMT_PREPARE and COM_STMT_EXECUTE.
pub(crate) fn execute_prepared(s: &mut TcpStream, sql: &str) -> Result<u16, u16> {
    send_prepare(s, sql);
    let (id, ..) = read_prepare_ok(s);
    let mut p = vec![0x17];
    p.extend_from_slice(&id.to_le_bytes());
    p.extend_from_slice(&[0, 1, 0, 0, 0]);
    write_packet(s, 0, &p);
    read_answer(s)
}

#[test]
fn a_prepared_statement_is_skipped_too() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(
        &mut s,
        "CREATE TABLE t (id INT, a INT, b INT, KEY k (a), CONSTRAINT pk_t PRIMARY KEY (id))",
    );
    for (name, warned) in [("K", 1), ("n", 0)] {
        let sql = format!("CREATE INDEX IF NOT EXISTS `{name}` ON t (b)");
        assert_eq!(execute_prepared(&mut s, &sql), Ok(warned), "{name}");
        let notes = rows(&mut s, "SHOW WARNINGS");
        let note = ["Note|1061|Duplicate key name 'K'"];
        assert_eq!(notes, note[..usize::from(warned)], "{name}");
    }
    let keys: Vec<String> = (rows(&mut s, "SHOW INDEX FROM t").iter())
        .map(|r| r.split('|').nth(2).unwrap().to_string())
        .collect();
    assert_eq!(keys, ["PRIMARY", "k", "n"]);
}

#[test]
fn a_910_log_that_built_the_second_index_stops_the_start() {
    let dir = unique_dir();
    let fixture = "../../xtests/upgrade-fixtures/mysql-index-if-not-exists/910-wal";
    copy_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join(fixture), &dir);
    let stderr = start_refuses(&dir, "Duplicate key name 'N'");
    assert!(
        stderr.contains("WAL replay stopped at offset")
            && stderr.contains("CREATE INDEX IF NOT EXISTS `N` ON t (b)")
            && stderr.contains("before 9.2.0"),
        "{stderr}"
    );
}
