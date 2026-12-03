//! 9.2.0 — a MySQL INSERT prepared without a column list, run after the
//! table gained an invisible column: MySQL 9.7.4 counts the visible columns
//! when it runs, so the row goes in and the invisible column is NULL.

use crate::common;
use crate::e2e_mysql_bound_limit_920::{open, query, read_packet, write_packet};

#[test]
fn a_prepared_insert_counts_the_columns_visible_when_it_runs() {
    let dir = common::tmp_base().join(format!("spg-e2e-prepared-width-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_mysqlwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.mysqlwire.as_ref().unwrap());
    query(&mut s, "CREATE TABLE pv (a INT, b INT)");
    let mut p = vec![0x16];
    p.extend_from_slice(b"INSERT INTO pv VALUES (?, 2)");
    write_packet(&mut s, 0, &p);
    let ok = read_packet(&mut s);
    assert_eq!(ok[0], 0x00, "{}", String::from_utf8_lossy(&ok));
    let id = u32::from_le_bytes(ok[1..5].try_into().unwrap());
    read_packet(&mut s); // the parameter definition
    read_packet(&mut s); // its EOF
    query(&mut s, "ALTER TABLE pv ADD c INT INVISIBLE");
    let mut e = vec![0x17];
    e.extend_from_slice(&id.to_le_bytes());
    e.push(0);
    e.extend_from_slice(&1u32.to_le_bytes());
    e.extend_from_slice(&[0, 1, 0x03, 0]);
    e.extend_from_slice(&1i32.to_le_bytes());
    write_packet(&mut s, 0, &e);
    let done = read_packet(&mut s);
    assert_eq!(done[0], 0x00, "{}", String::from_utf8_lossy(&done));
    assert_eq!(query(&mut s, "SELECT a, b, c IS NULL FROM pv"), ["1|2|1"]);
}
