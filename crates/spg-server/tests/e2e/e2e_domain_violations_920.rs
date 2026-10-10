//! 9.2.0 — what a domain's constraint says when a value breaks it.
//!
//! `CREATE DOMAIN d … CONSTRAINT d_ok CHECK (…)` dropped the name, so the
//! refusal and `pg_constraint` said `d_check`; the refusal carried the
//! table instead of the domain's schema and name; and a NULL into a NOT
//! NULL domain was 42883. Expected values are PostgreSQL 18.6's.

use crate::common;
use crate::e2e_error_position_900::{field, open, query, run};
use crate::e2e_table_locks_920::ok;

#[test]
fn a_domain_refusal_names_the_domain_and_its_constraint() {
    let dir = common::tmp_base().join(format!("spg-e2e-domain-viol-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "CREATE DOMAIN pos AS int CHECK (VALUE > 0)",
        "CREATE DOMAIN nn AS int NOT NULL",
        "CREATE SCHEMA ds",
        "CREATE DOMAIN ds.pos2 AS int CONSTRAINT pos2_ok CHECK (VALUE > 0)",
        "CREATE TABLE dt (a pos)",
        "CREATE DOMAIN d1 AS int CONSTRAINT a CHECK (VALUE > 0) CHECK (VALUE < 10) \
         CONSTRAINT b CHECK (VALUE <> 5) CHECK (VALUE <> 7)",
    ] {
        run(&mut s, sql);
    }
    // (sql, code, message, schema, datatype, constraint)
    for (sql, code, msg, schema, ty, con) in [
        (
            "SELECT (-1)::pos",
            "23514",
            "value for domain pos violates check constraint \"pos_check\"",
            "public",
            "pos",
            Some("pos_check"),
        ),
        (
            "SELECT NULL::nn",
            "23502",
            "domain nn does not allow null values",
            "public",
            "nn",
            None,
        ),
        (
            "SELECT (-1)::ds.pos2",
            "23514",
            "value for domain ds.pos2 violates check constraint \"pos2_ok\"",
            "ds",
            "pos2",
            Some("pos2_ok"),
        ),
        (
            "INSERT INTO dt VALUES (-5)",
            "23514",
            "value for domain pos violates check constraint \"pos_check\"",
            "public",
            "pos",
            Some("pos_check"),
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs
            .iter()
            .find(|m| m.ty == b'E')
            .unwrap_or_else(|| panic!("{sql}"));
        let got = |c: u8| field(&e.body, c);
        assert_eq!(
            (
                got(b'C'),
                got(b'M'),
                got(b's'),
                got(b'd'),
                got(b'n'),
                got(b't')
            ),
            (
                Some(code.into()),
                Some(msg.into()),
                Some(schema.into()),
                Some(ty.into()),
                con.map(String::from),
                None
            ),
            "{sql}"
        );
    }
    assert_eq!(
        ok(
            &mut s,
            "SELECT string_agg(conname, ',' ORDER BY conname) FROM pg_constraint \
             WHERE contypid = 'd1'::regtype"
        ),
        ["a,b,d1_check,d1_check1"]
    );
}
