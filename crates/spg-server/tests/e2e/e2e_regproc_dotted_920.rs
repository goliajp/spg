//! 9.2.0 — a three-part name read as a regproc: PostgreSQL 18.6 refuses it
//! as a cross-database reference (0A000), with the caret under the literal
//! of a cast and none for `to_regproc`'s argument.

use crate::common;
use crate::e2e_error_position_900::{at, open, refused};

#[test]
fn a_three_part_regproc_is_a_cross_database_reference() {
    let dir = common::tmp_base().join(format!("spg-e2e-regproc3-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    let sql = "SELECT 'a.b.c'::regproc";
    let (code, msg, pos) = refused(&mut s, sql);
    assert_eq!(code, "0A000", "{msg}");
    assert_eq!(msg, "cross-database references are not implemented: a.b.c");
    assert_eq!(pos.as_deref(), Some(at(sql, "'a.b.c'").as_str()));
    let (code, _, pos) = refused(&mut s, "SELECT to_regproc('a.b.c')");
    assert_eq!((code.as_str(), pos), ("0A000", None));
}
