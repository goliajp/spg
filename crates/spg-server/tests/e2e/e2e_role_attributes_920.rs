//! 9.2.0 — `ALTER ROLE … [NO]LOGIN [NO]INHERIT [NO]SUPERUSER` changes the
//! role, and a role that may not log in cannot.
//!
//! Each attribute answered `ALTER ROLE` and changed nothing, so `ALTER ROLE
//! x NOLOGIN` left x able to connect and `NOSUPERUSER` left it a superuser;
//! and a role made NOLOGIN with a password could log in anyway. Expected
//! values are PostgreSQL 18.6's for the same statements.

use std::io::{Read, Write};

use crate::e2e_drop_column_920::{across_restarts, err, one, reconnect, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

/// What the server answers a startup as `user`: `ok`, or `CODE message`.
fn log_in_as(addr: &str, user: &str) -> String {
    let mut s = crate::common::connect_to(addr);
    let mut body = 196_608u32.to_be_bytes().to_vec();
    body.extend_from_slice(format!("user\0{user}\0\0").as_bytes());
    let mut out = ((body.len() + 4) as u32).to_be_bytes().to_vec();
    out.extend_from_slice(&body);
    s.write_all(&out).unwrap();
    answer(&mut s, false)
}

/// `sql`'s error as `CODE message / detail`.
fn error_with_detail(s: &mut std::net::TcpStream, sql: &str) -> String {
    let mut b = sql.as_bytes().to_vec();
    b.push(0);
    let mut out = vec![b'Q'];
    out.extend_from_slice(&((b.len() + 4) as u32).to_be_bytes());
    out.extend_from_slice(&b);
    s.write_all(&out).unwrap();
    answer(s, true)
}

fn answer(s: &mut std::net::TcpStream, detail: bool) -> String {
    let mut seen = String::from("ok");
    loop {
        let mut h = [0u8; 5];
        s.read_exact(&mut h).unwrap();
        let len = u32::from_be_bytes([h[1], h[2], h[3], h[4]]) as usize;
        let mut b = vec![0u8; len - 4];
        s.read_exact(&mut b).unwrap();
        match h[0] {
            b'Z' => return seen,
            b'E' => {
                let field = |t: u8| {
                    b.split(|c| *c == 0)
                        .find(|f| f.first() == Some(&t))
                        .map(|f| String::from_utf8_lossy(&f[1..]).into_owned())
                        .unwrap_or_default()
                };
                seen = format!("{} {}", field(b'C'), field(b'M'));
                if detail {
                    seen = format!("{seen} / {}", field(b'D'));
                } else {
                    return seen;
                }
            }
            _ => {}
        }
    }
}

#[test]
fn a_role_s_attributes_change_and_bind() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let addr = std::fs::read_to_string(dir.join("addr")).unwrap();
    for sql in [
        "CREATE ROLE rn LOGIN",
        "CREATE ROLE rt LOGIN",
        "CREATE ROLE rs SUPERUSER",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(log_in_as(&addr, "rt"), "ok");
    // a role that is not a superuser changes no one's attributes
    ok(&mut s, "SET ROLE rn");
    for (sql, detail) in [
        (
            "ALTER ROLE rt NOLOGIN",
            "Only roles with the CREATEROLE attribute",
        ),
        (
            "ALTER ROLE rn SUPERUSER",
            "Only roles with the SUPERUSER attribute",
        ),
        (
            "ALTER ROLE rn NOLOGIN",
            "Only roles with the CREATEROLE attribute",
        ),
    ] {
        let e = error_with_detail(&mut s, sql);
        assert!(
            e.starts_with("42501 permission denied to alter role / "),
            "{sql}: {e}"
        );
        assert!(e.contains(detail), "{sql}: {e}");
    }
    ok(&mut s, "RESET ROLE");
    for sql in [
        "ALTER ROLE rt NOLOGIN NOINHERIT",
        "ALTER ROLE rn SUPERUSER",
        "SET ROLE rs",
        "ALTER ROLE rs NOSUPERUSER",
        "RESET ROLE",
    ] {
        ok(&mut s, sql);
    }
    let e = err(&mut s, "ALTER ROLE pg_monitor LOGIN");
    assert!(
        e.starts_with("42939 role name \"pg_monitor\" is reserved"),
        "{e}"
    );
    let me = one(&mut s, "SELECT session_user");
    // a pg_dumpall role block restores onto the bootstrap superuser
    ok(
        &mut s,
        &format!("ALTER ROLE {me} WITH SUPERUSER INHERIT LOGIN"),
    );
    let e = err(&mut s, &format!("ALTER ROLE {me} NOSUPERUSER"));
    assert!(
        e.starts_with("0A000 permission denied to alter role"),
        "{e}"
    );
    let e = err(&mut s, "ALTER ROLE nope NOLOGIN");
    assert!(e.starts_with("42704 role \"nope\" does not exist"), "{e}");
    let mut child = across_restarts(&dir, child, |s| {
        for (sql, want) in [
            (
                "SELECT rolcanlogin, rolinherit FROM pg_roles WHERE rolname = 'rt'",
                "f|f",
            ),
            ("SELECT rolsuper FROM pg_roles WHERE rolname = 'rn'", "t"),
            ("SELECT rolsuper FROM pg_roles WHERE rolname = 'rs'", "f"),
        ] {
            assert_eq!(one(s, sql), want, "{sql}");
        }
    });
    let addr = std::fs::read_to_string(dir.join("addr")).unwrap();
    assert_eq!(
        log_in_as(&addr, "rt"),
        "28000 role \"rt\" is not permitted to log in"
    );
    let mut s = reconnect(&dir);
    ok(&mut s, "ALTER ROLE rt LOGIN");
    assert_eq!(log_in_as(&addr, "rt"), "ok");
    child.kill().unwrap();
    child.wait().unwrap();
}
