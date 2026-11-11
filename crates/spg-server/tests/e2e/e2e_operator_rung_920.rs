//! 9.2.0 — the bare operators bind as PostgreSQL 18.6 binds them. Its
//! comparison rung holds `< > = <= >= <>` alone; every other symbol operator,
//! prefix ones outside `-` and `+` included, sits on the generic-operator rung,
//! below `+` and `*`. SPG put `@@`, `&&`, `<<`, `~` and twenty more on the
//! comparison rung, the jsonb family on the multiplicative one, and bound
//! `~`, `@`, `!!` tighter than `+`, so `~ 1 + 1` answered -1 where PG answers
//! -3 and `'ab' ~ 'a' || 'b'` answered a boolean where PG answers text.

use std::net::TcpStream;

use crate::common;
use crate::e2e_error_position_900::{open, query, refused};

/// The first column of the first `DataRow`, as text.
fn value(s: &mut TcpStream, sql: &str) -> String {
    let msgs = query(s, sql);
    assert!(!msgs.iter().any(|m| m.ty == b'E'), "{sql}: refused");
    let d = msgs.iter().find(|m| m.ty == b'D').expect("a DataRow");
    let len = i32::from_be_bytes([d.body[2], d.body[3], d.body[4], d.body[5]]) as usize;
    String::from_utf8_lossy(&d.body[6..6 + len]).into_owned()
}

#[test]
fn a_bare_operator_binds_as_postgresql_binds_it() {
    let dir = common::tmp_base().join(format!("spg-e2e-op-rung-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    for (sql, want) in [
        // the symbol family that lowers onto calls
        ("SELECT 'ab' ~ 'a' || 'b'", "trueb"),
        ("SELECT 'ab' ~~ 'a%' || 'b'", "trueb"),
        ("SELECT 'ab' ^@ 'a' || 'b'", "trueb"),
        ("SELECT int4range(1,3) -|- int4range(3,5) || 'x'", "truex"),
        // the comparison-rung tokens that are not comparisons
        ("SELECT int4range(1,5) && int4range(2,3) || 'x'", "truex"),
        ("SELECT 'a b'::tsvector @@ 'a'::tsquery || 'x'", "truex"),
        (
            "SELECT '1.2.3.4'::inet << '1.2.0.0/16'::inet || 'x'",
            "truex",
        ),
        ("SELECT 'b' ~<~ 'c' || 'x'", "truex"),
        ("SELECT int4range(1,3) &< int4range(3,5) || 'x'", "truex"),
        ("SELECT 1 << 1 | 2", "2"),
        // the jsonb family
        ("SELECT '[1,2,3]'::jsonb -> 1 + 1", "3"),
        ("SELECT '[1,2,3]'::jsonb ->> 1 + 1", "3"),
        ("SELECT '{\"a\":1}'::jsonb ?| array['a'] || 'x'", "truex"),
        // prefix operators
        ("SELECT ~ 1 + 1", "-3"),
        ("SELECT ~ 5 * 2", "-11"),
        ("SELECT @ -3 + 1", "2"),
        ("SELECT !! 'a'::tsquery && 'b'::tsquery", "!'a' & 'b'"),
    ] {
        assert_eq!(value(&mut s, sql), want, "{sql}");
    }
    // `?|` takes a text[], so only the left side shows its rung: `+` binds
    // first and is the operator found missing
    let (code, msg, _) = refused(&mut s, "SELECT 1 + '{\"a\":1}'::jsonb ?| array['a']");
    assert_eq!(
        (code.as_str(), msg.as_str()),
        ("42883", "operator does not exist: integer + jsonb")
    );
}
