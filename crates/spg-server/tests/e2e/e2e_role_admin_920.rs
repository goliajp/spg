//! 9.2.0 — CREATEROLE and the ADMIN option administer roles, and a
//! membership keeps who granted it and its ADMIN, INHERIT and SET options.
//!
//! No role but a superuser could create, alter, rename, drop or grant a
//! role, whatever it had been given; `WITH ADMIN OPTION`, `INHERIT FALSE`
//! and `GRANTED BY` were read and dropped, every membership inherited and
//! showed the bootstrap superuser as its grantor, and the command tag was
//! `GRANT` where PostgreSQL says `GRANT ROLE`. Expected values are
//! PostgreSQL 18.6's for the same statements.

use crate::e2e_drop_column_920::{across_restarts, err, one, reconnect, start};
use crate::e2e_table_locks_920::{err_detail, ok, q, unique_dir};

const ROWS: &str = "SELECT r.rolname, m.rolname, g.rolname, admin_option, inherit_option, \
     set_option FROM pg_auth_members a JOIN pg_roles r ON r.oid = a.roleid \
     JOIN pg_roles m ON m.oid = a.member JOIN pg_roles g ON g.oid = a.grantor \
     WHERE r.rolname NOT LIKE 'pg\\_%' ORDER BY 1, 2, 3";

fn refused(s: &mut std::net::TcpStream, sql: &str, what: &str, detail: &str) {
    let (e, d) = err_detail(s, sql);
    assert_eq!(
        (e.as_str(), d.as_str()),
        (
            format!("42501 permission denied to {what}").as_str(),
            detail
        ),
        "{sql}"
    );
}

#[test]
fn a_createrole_role_administers_the_roles_it_made() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let boot = one(&mut s, "SELECT rolname FROM pg_roles WHERE oid = 10");
    for sql in [
        "CREATE ROLE s1 SUPERUSER",
        "CREATE ROLE plain",
        "CREATE ROLE cr CREATEROLE",
        "CREATE ROLE other",
        "SET ROLE plain",
    ] {
        ok(&mut s, sql);
    }
    refused(
        &mut s,
        "CREATE ROLE x",
        "create role",
        "Only roles with the CREATEROLE attribute may create roles.",
    );
    for sql in ["SET ROLE cr", "CREATE ROLE kid"] {
        ok(&mut s, sql);
    }
    for (sql, a) in [
        ("CREATE ROLE sk SUPERUSER", "SUPERUSER"),
        ("CREATE ROLE dk CREATEDB", "CREATEDB"),
        ("CREATE ROLE rk REPLICATION", "REPLICATION"),
        ("CREATE ROLE bk BYPASSRLS", "BYPASSRLS"),
    ] {
        let d =
            format!("Only roles with the {a} attribute may create roles with the {a} attribute.");
        refused(&mut s, sql, "create role", &d);
    }
    for sql in [
        "CREATE ROLE lk LOGIN CONNECTION LIMIT 2",
        "ALTER ROLE kid LOGIN",
        "ALTER ROLE kid CREATEROLE",
        "ALTER ROLE kid RENAME TO kid2",
        "ALTER ROLE kid2 RENAME TO kid",
        "ALTER ROLE kid PASSWORD NULL",
        "ALTER ROLE kid SET work_mem = '1MB'",
        "GRANT kid TO other",
        "GRANT kid TO other WITH ADMIN OPTION",
    ] {
        ok(&mut s, sql);
    }
    refused(
        &mut s,
        "ALTER ROLE s1 LOGIN",
        "alter role",
        "Only roles with the SUPERUSER attribute may alter roles with the SUPERUSER attribute.",
    );
    // ADMIN on kid, without its privileges
    assert_eq!(
        one(
            &mut s,
            "SELECT pg_has_role('cr','kid','USAGE WITH ADMIN OPTION'), \
             pg_has_role('cr','kid','USAGE'), pg_has_role('cr','kid','MEMBER WITH ADMIN OPTION')"
        ),
        "t|f|t"
    );
    refused(
        &mut s,
        "ALTER ROLE kid CREATEDB",
        "alter role",
        "Only roles with the CREATEDB attribute may change the CREATEDB attribute.",
    );
    let admin = |verb: &str, r: &str| {
        format!(
            "Only roles with the CREATEROLE attribute and the ADMIN option on role \"{r}\" may {verb} this role."
        )
    };
    refused(
        &mut s,
        "ALTER ROLE other LOGIN",
        "alter role",
        &admin("alter", "other"),
    );
    refused(
        &mut s,
        "ALTER ROLE cr NOCREATEROLE",
        "alter role",
        &admin("alter", "cr"),
    );
    refused(
        &mut s,
        "ALTER ROLE other RENAME TO o2",
        "rename role",
        &admin("rename", "other"),
    );
    refused(
        &mut s,
        "GRANT other TO kid",
        "grant role \"other\"",
        "Only roles with the ADMIN option on role \"other\" may grant this role.",
    );
    let want = [
        format!("kid|cr|{boot}|t|f|f"),
        "kid|other|cr|t|t|t".into(),
        format!("lk|cr|{boot}|t|f|f"),
    ];
    let child = across_restarts(&dir, child, |s| assert_eq!(ok(s, ROWS), want));
    let mut s = reconnect(&dir);
    ok(&mut s, "SET ROLE cr");
    ok(&mut s, "REVOKE kid FROM other");
    refused(
        &mut s,
        "DROP ROLE other",
        "drop role",
        &admin("drop", "other"),
    );
    for sql in ["DROP ROLE kid", "DROP ROLE lk", "RESET ROLE"] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(
            &mut s,
            "SELECT rolname FROM pg_roles WHERE rolname IN ('kid', 'lk', 'other', 'cr') ORDER BY 1"
        ),
        ["cr", "other"]
    );
    let mut child = child;
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_membership_keeps_its_grantor_and_options() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let boot = one(&mut s, "SELECT rolname FROM pg_roles WHERE oid = 10");
    for sql in [
        "CREATE ROLE g",
        "CREATE ROLE adm",
        "CREATE ROLE m1",
        "CREATE ROLE m2",
        "CREATE ROLE ni NOINHERIT",
        "CREATE TABLE gt (a int)",
        "GRANT SELECT ON gt TO g",
        "GRANT g TO adm WITH ADMIN OPTION",
        "SET ROLE adm",
        "GRANT g TO m1",
        "GRANT g TO m1",
        "GRANT g TO m2 WITH INHERIT FALSE",
        "RESET ROLE",
        "GRANT g TO ni",
        "GRANT g TO m1",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(&mut s, ROWS),
        [
            format!("g|adm|{boot}|t|t|t"),
            "g|m1|adm|f|t|t".into(),
            format!("g|m1|{boot}|f|t|t"),
            "g|m2|adm|f|f|t".into(),
            format!("g|ni|{boot}|f|f|t"),
        ]
    );
    // INHERIT is the row's: m2's and ni's rows do not carry g's privileges
    for (role, want) in [
        ("m2", Err("42501 permission denied for table gt")),
        ("ni", Err("42501 permission denied for table gt")),
        ("m1", Ok("0")),
    ] {
        ok(&mut s, &format!("SET ROLE {role}"));
        let got = q(&mut s, "SELECT count(*) FROM gt").map(|r| r.join(""));
        assert_eq!(got.as_deref().map_err(String::as_str), want, "{role}");
        ok(&mut s, "RESET ROLE");
    }
    // and a row keeps it when the member's attribute changes afterwards
    ok(&mut s, "ALTER ROLE m1 NOINHERIT");
    ok(&mut s, "SET ROLE m1");
    assert_eq!(one(&mut s, "SELECT count(*) FROM gt"), "0");
    ok(&mut s, "RESET ROLE");
    ok(&mut s, "GRANT g TO m2 WITH SET FALSE");
    assert_eq!(
        one(
            &mut s,
            "SELECT pg_has_role('m2','g','USAGE'), pg_has_role('m2','g','MEMBER'), \
             pg_has_role('m2','g','SET'), pg_has_role('adm','g','USAGE WITH ADMIN OPTION')"
        ),
        "t|t|t|t"
    );
    assert_eq!(
        err(&mut s, "REVOKE ADMIN OPTION FOR g FROM adm"),
        "2BP01 dependent privileges exist"
    );
    ok(&mut s, "REVOKE ADMIN OPTION FOR g FROM adm CASCADE");
    assert_eq!(
        ok(&mut s, ROWS),
        [
            format!("g|adm|{boot}|f|t|t"),
            format!("g|m1|{boot}|f|t|t"),
            format!("g|m2|{boot}|f|t|f"),
            format!("g|ni|{boot}|f|f|t"),
        ]
    );
    ok(&mut s, "REVOKE g FROM m2");
    // a second time only warns
    ok(&mut s, "REVOKE g FROM m2");
    refused(
        &mut s,
        "GRANT g TO m2 GRANTED BY adm",
        "grant privileges as role \"adm\"",
        "The grantor must have the ADMIN option on role \"g\".",
    );
    for (sql, e) in [
        (
            "GRANT m1 TO g",
            "0LP01 role \"m1\" is a member of role \"g\"",
        ),
        ("GRANT g TO g", "0LP01 role \"g\" is a member of role \"g\""),
    ] {
        assert_eq!(err(&mut s, sql), e, "{sql}");
    }
    ok(&mut s, "REVOKE INHERIT OPTION FOR g FROM m1");
    ok(&mut s, "REVOKE SET OPTION FOR g FROM m1");
    assert_eq!(
        one(
            &mut s,
            "SELECT pg_has_role('m1','g','SET'), pg_has_role('m1','g','MEMBER'), pg_has_role('m1','g','USAGE')"
        ),
        "f|t|f"
    );
    // a role that granted a membership is not dropped while it stands
    for sql in [
        "CREATE ROLE m3",
        "GRANT g TO adm WITH ADMIN OPTION",
        "SET ROLE adm",
        "GRANT g TO m3",
        "RESET ROLE",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        err_detail(&mut s, "DROP ROLE adm"),
        (
            "2BP01 role \"adm\" cannot be dropped because some objects depend on it".into(),
            "privileges for membership of role m3 in role g".into()
        )
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A statement's command tag and the NOTICE / WARNING lines it raised.
fn said(s: &mut std::net::TcpStream, sql: &str) -> (String, Vec<String>) {
    use crate::e2e_error_position_900::{field, query};
    let msgs = query(s, sql);
    let tag = msgs.iter().find(|m| m.ty == b'C').map_or_else(
        || panic!("{sql}: no CommandComplete"),
        |m| {
            String::from_utf8_lossy(&m.body)
                .trim_end_matches('\0')
                .to_string()
        },
    );
    let lines = msgs
        .iter()
        .filter(|m| m.ty == b'N')
        .map(|m| {
            format!(
                "{} {}",
                field(&m.body, b'V').unwrap_or_default(),
                field(&m.body, b'M').unwrap_or_default()
            )
        })
        .collect();
    (tag, lines)
}

#[test]
fn admin_reaches_through_membership_and_grants_say_so() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let boot = one(&mut s, "SELECT rolname FROM pg_roles WHERE oid = 10");
    for sql in [
        "CREATE ROLE g",
        "CREATE ROLE adm",
        "CREATE ROLE m4",
        "CREATE ROLE m5",
        "CREATE ROLE kid",
        "GRANT g TO adm WITH ADMIN OPTION",
        "GRANT kid TO adm WITH ADMIN OPTION",
        "GRANT adm TO m4",
    ] {
        ok(&mut s, sql);
    }
    // ADMIN without CREATEROLE grants, but neither alters nor drops
    ok(&mut s, "SET ROLE adm");
    refused(
        &mut s,
        "ALTER ROLE kid LOGIN",
        "alter role",
        "Only roles with the CREATEROLE attribute and the ADMIN option on role \"kid\" may alter this role.",
    );
    refused(
        &mut s,
        "DROP ROLE kid",
        "drop role",
        "Only roles with the CREATEROLE attribute and the ADMIN option on the target roles may drop roles.",
    );
    // through a membership that inherits, recorded under the role holding it
    ok(&mut s, "SET ROLE m4");
    assert_eq!(said(&mut s, "GRANT g TO m5"), ("GRANT ROLE".into(), vec![]));
    assert_eq!(
        said(&mut s, "GRANT g TO m5"),
        (
            "GRANT ROLE".into(),
            vec!["NOTICE role \"m5\" has already been granted membership in role \"g\" by role \"adm\"".into()]
        )
    );
    ok(&mut s, "RESET ROLE");
    assert_eq!(
        ok(
            &mut s,
            "SELECT m.rolname, gr.rolname FROM pg_auth_members a JOIN pg_roles m ON m.oid = a.member \
             JOIN pg_roles gr ON gr.oid = a.grantor WHERE a.roleid = 'g'::regrole ORDER BY 1"
        ),
        [format!("adm|{boot}"), "m5|adm".into()]
    );
    // and through one that does not, no one may stand as grantor
    ok(&mut s, "GRANT adm TO m5 WITH INHERIT FALSE");
    ok(&mut s, "SET ROLE m5");
    assert_eq!(err(&mut s, "GRANT g TO kid"), "XX000 no possible grantors");
    ok(&mut s, "RESET ROLE");
    assert_eq!(
        said(&mut s, "REVOKE g FROM m5 GRANTED BY adm"),
        ("REVOKE ROLE".into(), vec![])
    );
    assert_eq!(
        said(&mut s, "REVOKE g FROM m5"),
        (
            "REVOKE ROLE".into(),
            vec![format!(
                "WARNING role \"m5\" has not been granted membership in role \"g\" by role \"{boot}\""
            )]
        )
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

/// `SET ROLE` reaches only through rows with SET, judged for the login.
#[test]
fn set_role_follows_the_set_option() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE g",
        "CREATE ROLE k",
        "CREATE ROLE m1 LOGIN PASSWORD 'pw'",
        "GRANT g TO m1",
        "GRANT k TO m1",
        "REVOKE SET OPTION FOR g FROM m1",
    ] {
        ok(&mut s, sql);
    }
    let addr = std::fs::read_to_string(dir.join("addr")).unwrap();
    let mut m = crate::e2e_copy_from_file_wire_round251::scram_login(&addr, "m1", "pw");
    assert_eq!(
        err(&mut m, "SET ROLE g"),
        "42501 permission denied to set role \"g\""
    );
    ok(&mut m, "SET ROLE k");
    // a read-only transaction names the command as PostgreSQL does
    ok(&mut s, "BEGIN READ ONLY");
    assert_eq!(
        err(&mut s, "GRANT g TO k"),
        "25006 cannot execute GRANT ROLE in a read-only transaction"
    );
    ok(&mut s, "ROLLBACK");
    // a renamed or dropped role takes its rows along
    ok(&mut s, "ALTER ROLE k RENAME TO k2");
    let members = "SELECT r.rolname, m.rolname FROM pg_auth_members a \
                   JOIN pg_roles r ON r.oid = a.roleid JOIN pg_roles m ON m.oid = a.member \
                   WHERE r.rolname NOT LIKE 'pg\\_%' ORDER BY 1, 2";
    assert_eq!(ok(&mut s, members), ["g|m1", "k2|m1"]);
    ok(&mut s, "DROP ROLE k2");
    assert_eq!(ok(&mut s, members), ["g|m1"]);
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A transaction's membership rows meet the ones committed beside it.
#[test]
fn a_transactions_grants_merge_with_committed_ones() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE g",
        "CREATE ROLE m1",
        "CREATE ROLE m2",
        "BEGIN",
        "GRANT g TO m1",
    ] {
        ok(&mut s, sql);
    }
    let mut other = reconnect(&dir);
    ok(&mut other, "GRANT g TO m2 WITH ADMIN OPTION");
    ok(&mut s, "COMMIT");
    let members = "SELECT m.rolname, admin_option FROM pg_auth_members a \
                   JOIN pg_roles m ON m.oid = a.member WHERE a.roleid = 'g'::regrole ORDER BY 1";
    assert_eq!(ok(&mut s, members), ["m1|f", "m2|t"]);
    child.kill().unwrap();
    child.wait().unwrap();
}
