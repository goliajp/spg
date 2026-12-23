//! A bound write that calls the function `position` is logged with the name
//! in quotes, since `position(` bare is SQL's own `POSITION(s IN t)`, and
//! the log reads back after a crash in either dialect.

use std::path::Path;

use crate::common::{ChildGuard, ServerAddrs, ServerBuilder};
use crate::e2e_drop_column_920::one;
use crate::e2e_mysqlwire_hex_truth_920::all_bytes;
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, exec_ok};
use crate::e2e_mysqlwire_stmt::{
    build_execute_text, read_packet, read_prepare_ok, send_prepare, write_packet,
};
use crate::e2e_pg_extended::{
    read_until_ready, send_bind_text, send_execute, send_parse, send_sync,
};
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

fn start(dir: &Path) -> (ChildGuard, ServerAddrs) {
    let (raw, addrs) = ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .with_mysqlwire()
        .spawn();
    (ChildGuard(raw), addrs)
}

#[test]
fn a_bound_call_of_the_function_position_is_logged_quoted() {
    let dir = unique_dir();
    let (guard, addrs) = start(&dir);
    let mut pg = connect(addrs.pgwire.as_ref().unwrap());
    // a write that also draws a sequence is logged as its statement
    ok(&mut pg, "CREATE TABLE t (who text, n int, id serial)");
    send_parse(
        &mut pg,
        "",
        "INSERT INTO t (who, n) VALUES ('pg', \"position\"($1, $2))",
    );
    send_bind_text(&mut pg, "", "", &["hello", "ll"]);
    send_execute(&mut pg, "");
    send_sync(&mut pg);
    assert!(read_until_ready(&mut pg).iter().all(|m| m.ty != b'E'));
    let logs = |call: &str| {
        let log = all_bytes(&dir);
        log.windows(call.len()).any(|w| w == call.as_bytes())
    };
    assert!(logs("\"position\"('hello', 'll')"));

    let mut my = auth_open_mode_with_db(addrs.mysqlwire.as_ref().unwrap(), "app");
    exec_ok(&mut my, "SET sql_mode = ''");
    send_prepare(
        &mut my,
        "INSERT INTO t (who, n) VALUES ('my', `position`(?, 'll'))",
    );
    let (id, _, _) = read_prepare_ok(&mut my);
    write_packet(&mut my, 0, &build_execute_text(id, "hello"));
    let (_, done) = read_packet(&mut my);
    assert_eq!(done[0], 0, "{}", String::from_utf8_lossy(&done));
    // `"position"` is a string to this session, which reads its log
    assert!(logs("`position`('hello', 'll')"));

    drop((pg, my, guard));
    let (_guard, addrs) = start(&dir);
    let mut pg = connect(addrs.pgwire.as_ref().unwrap());
    let read = "SELECT string_agg(who || n, ',' ORDER BY who) FROM t";
    assert_eq!(one(&mut pg, read), "my3,pg3");
}
