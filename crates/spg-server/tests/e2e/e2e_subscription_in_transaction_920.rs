//! 9.2.0 — CREATE / DROP SUBSCRIPTION inside a transaction block.
//!
//! A subscription lives in engine state that a transaction does not undo,
//! so `BEGIN; DROP SUBSCRIPTION s; ROLLBACK;` lost the subscription (and
//! replication stopped without a word), and `BEGIN; CREATE SUBSCRIPTION …;
//! ROLLBACK;` kept the new one. PostgreSQL 18.6 runs both and rolls them
//! back; SPG refuses both with 25001, as it already did ALTER SUBSCRIPTION,
//! so the count after ROLLBACK is PostgreSQL's either way. Covered: an
//! explicit block, one Query message holding the whole block, the implicit
//! block of a multi-statement Query, the extended protocol, and a DO block.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query, read_until_ready, refused, send_msg};
use crate::e2e_table_locks_920::{ok, unique_dir};
use std::net::TcpStream;
use std::time::Duration;

const CONN: &str = "connection 'host=127.0.0.1 port=1 dbname=nosuch' publication p1";

fn count(s: &mut TcpStream) -> Vec<String> {
    ok(s, "select count(*) from pg_subscription")
}

fn refused_25001(s: &mut TcpStream, sql: &str, msg: &str) {
    let (c, m, _) = refused(s, sql);
    assert_eq!((c.as_str(), m.as_str()), ("25001", msg), "{sql}");
}

/// Parse / Bind / Execute / Sync of one unnamed statement; the error's
/// SQLSTATE and message.
fn extended_refused(s: &mut TcpStream, sql: &str) -> (String, String) {
    let mut p = vec![0u8];
    p.extend_from_slice(sql.as_bytes());
    p.extend_from_slice(&[0, 0, 0]);
    send_msg(s, b'P', &p);
    send_msg(s, b'B', &[0, 0, 0, 0, 0, 0, 0]);
    send_msg(s, b'E', &[0, 0, 0, 0, 0]);
    send_msg(s, b'S', &[]);
    let msgs = read_until_ready(s);
    let e = msgs
        .iter()
        .find(|m| m.ty == b'E')
        .unwrap_or_else(|| panic!("{sql}: answered instead of refusing"));
    (
        field(&e.body, b'C').unwrap_or_default(),
        field(&e.body, b'M').unwrap_or_default(),
    )
}

#[test]
fn create_and_drop_subscription_are_refused_in_a_transaction_block() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    ok(
        &mut s,
        &format!("create subscription s {CONN} with (connect = false)"),
    );
    ok(&mut s, "alter subscription s set (slot_name = none)");
    let before = count(&mut s);
    assert_eq!(before, vec!["1"]);
    let drop_msg = "DROP SUBSCRIPTION cannot run inside a transaction block";
    let create_msg = "CREATE SUBSCRIPTION cannot run inside a transaction block";
    let create = format!("create subscription t {CONN} with (connect = false)");

    // an explicit block, one statement per message
    ok(&mut s, "begin");
    refused_25001(&mut s, "drop subscription s", drop_msg);
    ok(&mut s, "rollback");
    assert_eq!(count(&mut s), before, "after BEGIN; DROP; ROLLBACK");
    ok(&mut s, "begin");
    refused_25001(&mut s, &create, create_msg);
    ok(&mut s, "rollback");
    assert_eq!(count(&mut s), before, "after BEGIN; CREATE; ROLLBACK");

    // the whole block in one Query message
    refused_25001(&mut s, "begin; drop subscription s; rollback;", drop_msg);
    ok(&mut s, "rollback");
    assert_eq!(count(&mut s), before, "one-message BEGIN; DROP; ROLLBACK");
    refused_25001(&mut s, &format!("begin; {create}; rollback;"), create_msg);
    ok(&mut s, "rollback");
    assert_eq!(count(&mut s), before, "one-message BEGIN; CREATE; ROLLBACK");

    // the implicit block of a multi-statement Query, which PostgreSQL rolls
    // back when a later statement fails
    refused_25001(&mut s, &format!("{create}; select 1/0"), create_msg);
    assert_eq!(count(&mut s), before, "implicit block CREATE");
    refused_25001(&mut s, "drop subscription s; select 1", drop_msg);
    assert_eq!(count(&mut s), before, "implicit block DROP");

    // the extended protocol inside an explicit block
    ok(&mut s, "begin");
    let (c, m) = extended_refused(&mut s, "drop subscription s");
    assert_eq!((c.as_str(), m.as_str()), ("25001", drop_msg));
    ok(&mut s, "rollback");
    ok(&mut s, "begin");
    let (c, m) = extended_refused(&mut s, &create);
    assert_eq!((c.as_str(), m.as_str()), ("25001", create_msg));
    ok(&mut s, "rollback");
    assert_eq!(count(&mut s), before, "extended protocol");

    // a DO block
    refused_25001(
        &mut s,
        "do $$ begin execute 'drop subscription s'; end $$",
        "DROP SUBSCRIPTION cannot be executed from a function",
    );
    assert_eq!(count(&mut s), before, "DO block");

    // what is not a change still answers as PostgreSQL does in a block
    ok(&mut s, "begin");
    let msgs = query(&mut s, "drop subscription if exists nosuch");
    assert!(
        msgs.iter().all(|m| m.ty != b'E'),
        "IF EXISTS of a missing one"
    );
    let (c, _, _) = refused(&mut s, "drop subscription nosuch");
    assert_eq!(c, "42704");
    ok(&mut s, "rollback");

    // outside a block both still run
    ok(&mut s, &create);
    assert_eq!(count(&mut s), vec!["2"]);
    ok(&mut s, "alter subscription t set (slot_name = none)");
    ok(&mut s, "drop subscription t");
    ok(&mut s, "drop subscription s");
    assert_eq!(count(&mut s), vec!["0"]);
}
