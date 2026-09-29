//! 9.2.0 — where the caret goes for something that does not exist.
//!
//! PostgreSQL 18.6 points at a name a query refers to, at a type, and at
//! a schema something is being created in, and at nothing when a utility
//! statement names what it acts on. SPG pointed at every relation it
//! could find in the text, at no type, no schema, and nothing inside
//! `COPY (…)`.

use crate::common;
use crate::e2e_error_position_900::{at, open, refused, run};

#[test]
fn the_caret_goes_where_postgresql_draws_it() {
    let dir = common::tmp_base().join(format!("spg-e2e-missing-pos-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    run(&mut s, "CREATE TABLE t0 (a int)");
    for (sql, needle) in [
        ("SELECT * FROM nosuch", "nosuch"),
        ("SELECT nextval('nosuch')", "'nosuch'"),
        ("SELECT 'nosuch'::regclass", "'nosuch'"),
        ("CREATE VIEW v AS SELECT * FROM nosuch", "nosuch"),
        ("COPY (SELECT * FROM nosuch) TO STDOUT", "nosuch"),
        ("CREATE TABLE nosch.t (a int)", "nosch"),
        ("CREATE TABLE t (a notype)", "notype"),
        ("CREATE DOMAIN d AS notype", "notype"),
        ("ALTER TABLE t0 ADD COLUMN b notype", "notype"),
        (
            "CREATE FUNCTION f(notype) RETURNS int LANGUAGE sql AS 'SELECT 1'",
            "notype",
        ),
    ] {
        let (_, msg, pos) = refused(&mut s, sql);
        assert_eq!(pos, Some(at(sql, needle)), "{sql}: {msg}");
    }
    for (sql, expected) in [
        ("TRUNCATE nosuch", r#"relation "nosuch" does not exist"#),
        ("VACUUM nosuch", r#"relation "nosuch" does not exist"#),
        (
            "CREATE INDEX i ON nosuch (a)",
            r#"relation "nosuch" does not exist"#,
        ),
        (
            "COMMENT ON TABLE nosuch IS 'x'",
            r#"relation "nosuch" does not exist"#,
        ),
        (
            "ALTER TABLE nosuch ADD COLUMN a int",
            r#"relation "nosuch" does not exist"#,
        ),
        (
            "ALTER SEQUENCE noseq RESTART",
            r#"relation "noseq" does not exist"#,
        ),
        (
            "GRANT SELECT ON nosch.t0 TO PUBLIC",
            r#"schema "nosch" does not exist"#,
        ),
        ("DROP TYPE notype", r#"type "notype" does not exist"#),
        (
            "ALTER TYPE notype RENAME TO x",
            r#"type "notype" does not exist"#,
        ),
    ] {
        let (_, msg, pos) = refused(&mut s, sql);
        assert_eq!((msg.as_str(), pos), (expected, None), "{sql}");
    }
}
