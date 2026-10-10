//! 9.2.0 — `ALTER TRIGGER … RENAME TO` and `ALTER RULE … RENAME TO`, and
//! the refusals around them.
//!
//! Both renames were syntax errors; `ALTER FUNCTION IF EXISTS` named a
//! function `if`; moving a table onto a name its new schema holds was
//! refused in an internal wording; and a duplicate `CREATE TRIGGER` used
//! SPG's own sentence. Expected values are PostgreSQL 18.6's.

use crate::common;
use crate::e2e_error_position_900::{open, refused, run};
use crate::e2e_table_locks_920::{msg, ok};
use crate::e2e_utility_wire_shape_v7411::{parse_describe_execute, server, simple};

#[test]
fn triggers_and_rules_are_renamed() {
    let dir = common::tmp_base().join(format!("spg-e2e-dep-renames-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "CREATE TABLE t89 (a int, b int)",
        "CREATE TABLE u89 (a int)",
        "CREATE FUNCTION tf89() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN RETURN NEW; END$$",
        "CREATE TRIGGER tr89 BEFORE INSERT ON t89 FOR EACH ROW EXECUTE FUNCTION tf89()",
        "CREATE TRIGGER tr89c BEFORE INSERT ON t89 FOR EACH ROW EXECUTE FUNCTION tf89()",
        "CREATE TRIGGER tr89 BEFORE INSERT ON u89 FOR EACH ROW EXECUTE FUNCTION tf89()",
        "CREATE RULE r89 AS ON UPDATE TO t89 DO INSTEAD NOTHING",
        "CREATE RULE r89c AS ON DELETE TO t89 DO INSTEAD NOTHING",
        "CREATE ROLE plain89",
        "CREATE SCHEMA s89",
        "CREATE TABLE s89.t89 (x int)",
    ] {
        run(&mut s, sql);
    }
    let refusals = [
        (
            "ALTER TRIGGER tr89 ON t89 RENAME TO tr89c",
            "42710",
            "trigger \"tr89c\" for relation \"t89\" already exists",
        ),
        (
            "ALTER TRIGGER nosuch ON t89 RENAME TO x",
            "42704",
            "trigger \"nosuch\" for table \"t89\" does not exist",
        ),
        (
            "ALTER TRIGGER tr89 ON nosucht RENAME TO x",
            "42P01",
            "relation \"nosucht\" does not exist",
        ),
        (
            "ALTER RULE r89 ON t89 RENAME TO r89c",
            "42710",
            "rule \"r89c\" for relation \"t89\" already exists",
        ),
        (
            "ALTER RULE nosuch ON t89 RENAME TO x",
            "42704",
            "rule \"nosuch\" for relation \"t89\" does not exist",
        ),
        (
            "CREATE TRIGGER tr89 BEFORE INSERT ON t89 FOR EACH ROW EXECUTE FUNCTION tf89()",
            "42710",
            "trigger \"tr89\" for relation \"t89\" already exists",
        ),
        (
            "ALTER FUNCTION IF EXISTS nosuchf() OWNER TO CURRENT_USER",
            "42601",
            "syntax error at or near \"EXISTS\"",
        ),
        (
            "ALTER TABLE s89.t89 SET SCHEMA public",
            "42P07",
            "relation \"t89\" already exists in schema \"public\"",
        ),
    ];
    for (sql, code, msg) in refusals {
        let (got_code, got_msg, _) = refused(&mut s, sql);
        assert_eq!((got_code.as_str(), got_msg.as_str()), (code, msg), "{sql}");
    }
    run(&mut s, "ALTER TRIGGER tr89 ON t89 RENAME TO tr89b");
    run(&mut s, "ALTER RULE r89 ON t89 RENAME TO r89b");
    // a written schema reaches the same table
    run(&mut s, "ALTER TRIGGER tr89b ON public.t89 RENAME TO tr89d");
    run(&mut s, "ALTER RULE r89b ON public.t89 RENAME TO r89d");
    assert_eq!(
        ok(
            &mut s,
            "SELECT string_agg(c.relname || '.' || t.tgname, ',' ORDER BY c.relname, t.tgname) \
             FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid"
        ),
        ["t89.tr89c,t89.tr89d,u89.tr89"]
    );
    assert_eq!(
        ok(
            &mut s,
            "SELECT string_agg(rulename, ',' ORDER BY rulename) FROM pg_rules \
             WHERE tablename = 't89'"
        ),
        ["r89c,r89d"]
    );
    // the renamed rule still rewrites: the UPDATE does nothing
    run(&mut s, "INSERT INTO t89 VALUES (1, 2)");
    run(&mut s, "UPDATE t89 SET a = 9");
    assert_eq!(ok(&mut s, "SELECT a FROM t89"), ["1"]);
    run(&mut s, "SET ROLE plain89");
    for sql in [
        "ALTER TRIGGER tr89d ON t89 RENAME TO z",
        "ALTER RULE r89d ON t89 RENAME TO z",
    ] {
        let (got_code, got_msg, _) = refused(&mut s, sql);
        assert_eq!(
            (got_code.as_str(), got_msg.as_str()),
            ("42501", "must be owner of table t89"),
            "{sql}"
        );
    }
}

/// `LOCK` read `LOCK`; the renames carry their own tags.
#[test]
fn lock_and_dependent_renames_carry_pgs_tags() {
    let (raw, mut s) = server();
    let _guard = common::ChildGuard(raw);
    for sql in [
        "CREATE TABLE ut3 (a INT)",
        "CREATE FUNCTION ut3f() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN RETURN NEW; END$$",
        "CREATE TRIGGER ut3t BEFORE INSERT ON ut3 FOR EACH ROW EXECUTE FUNCTION ut3f()",
        "CREATE RULE ut3r AS ON UPDATE TO ut3 DO INSTEAD NOTHING",
        "BEGIN",
    ] {
        simple(&mut s, sql);
    }
    for (sql, want) in [
        ("LOCK TABLE ut3", "LOCK TABLE"),
        ("LOCK ut3 IN SHARE MODE", "LOCK TABLE"),
        ("COMMIT", "COMMIT"),
        ("ALTER TRIGGER ut3t ON ut3 RENAME TO ut3t2", "ALTER TRIGGER"),
        ("ALTER RULE ut3r ON ut3 RENAME TO ut3r2", "ALTER RULE"),
    ] {
        let run = parse_describe_execute(&mut s, sql);
        assert!(run.error.is_none(), "{sql}: {:?}", run.error);
        assert_eq!(&run.tag, want, "{sql}");
    }
}

/// The simple protocol's tag for `sql`.
fn simple_tag(s: &mut std::net::TcpStream, sql: &str) -> String {
    use std::io::Write;
    let mut body = sql.as_bytes().to_vec();
    body.push(0);
    let mut m = vec![b'Q'];
    m.extend_from_slice(&u32::try_from(body.len() + 4).unwrap().to_be_bytes());
    m.extend_from_slice(&body);
    s.write_all(&m).unwrap();
    let mut tag = String::new();
    loop {
        match msg(s) {
            (b'C', b) => tag = String::from_utf8_lossy(&b[..b.len() - 1]).into_owned(),
            (b'Z', _) => return tag,
            _ => {}
        }
    }
}

/// Both protocols tag LOCK as PostgreSQL does, and a rename holds the table
/// in ACCESS EXCLUSIVE mode until its transaction ends.
#[test]
fn lock_tag_and_rename_lock_mode() {
    let dir = common::tmp_base().join(format!("spg-e2e-dep-locks-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let addr = addrs.pgwire.as_ref().unwrap();
    let mut a = open(addr);
    run(&mut a, "CREATE TABLE lk89 (x int)");
    run(
        &mut a,
        "CREATE RULE rl AS ON UPDATE TO lk89 DO INSTEAD NOTHING",
    );
    run(&mut a, "BEGIN");
    assert_eq!(simple_tag(&mut a, "LOCK lk89"), "LOCK TABLE");
    run(&mut a, "COMMIT");
    run(&mut a, "BEGIN");
    run(&mut a, "ALTER RULE rl ON lk89 RENAME TO rl2");
    let mut b = open(addr);
    run(&mut b, "BEGIN");
    let (code, msg_text, _) = refused(&mut b, "LOCK TABLE lk89 IN ACCESS SHARE MODE NOWAIT");
    assert_eq!(
        (code.as_str(), msg_text.as_str()),
        ("55P03", "could not obtain lock on relation \"lk89\"")
    );
    run(&mut b, "ROLLBACK");
    run(&mut a, "COMMIT");
}
