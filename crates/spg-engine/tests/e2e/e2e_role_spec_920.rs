//! 9.2.0 — unquoted CURRENT_USER / CURRENT_ROLE / SESSION_USER in GRANT,
//! REVOKE and DROP OWNED BY name the session's role, as in PostgreSQL 18.
//! Each was read as a role name, and said `role "current_user" does not
//! exist`. Quoted, the name is a role called that.

use spg_engine::{Engine, QueryResult};

fn one(e: &mut Engine, sql: &str) -> String {
    match e
        .execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"))
    {
        QueryResult::Rows { rows, .. } => spg_engine::eval::value_to_text(&rows[0].values[0]),
        other => panic!("{sql}: {other:?}"),
    }
}

#[test]
fn grant_and_revoke_take_the_sessions_role() {
    let mut e = Engine::new();
    for sql in ["CREATE ROLE rr", "CREATE TABLE rg (id int)"] {
        e.execute(sql).unwrap();
    }
    // Counted in pg_auth_members: pg_has_role is true for a superuser
    // whatever it was granted.
    let member = "SELECT count(*) FROM pg_auth_members m \
                  JOIN pg_roles r ON r.oid = m.roleid \
                  JOIN pg_roles u ON u.oid = m.member \
                  WHERE r.rolname = 'rr' AND u.rolname = current_user";
    e.execute("GRANT rr TO CURRENT_USER").unwrap();
    assert_eq!(one(&mut e, member), "1");
    e.execute("REVOKE rr FROM SESSION_USER").unwrap();
    assert_eq!(one(&mut e, member), "0");
    for sql in [
        "GRANT SELECT ON rg TO CURRENT_USER",
        "REVOKE SELECT ON rg FROM CURRENT_ROLE",
        "GRANT SELECT ON rg TO PUBLIC, CURRENT_USER",
    ] {
        e.execute(sql)
            .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
    }
    // the engine's own identity owns the system's objects
    let dropped = format!("{}", e.execute("DROP OWNED BY CURRENT_USER").unwrap_err());
    assert!(
        dropped.contains("required by the database system"),
        "{dropped}"
    );
    for sql in [
        "GRANT SELECT ON rg TO \"current_user\"",
        "GRANT rr TO \"session_user\"",
        "DROP OWNED BY \"current_user\"",
    ] {
        let refused = format!("{}", e.execute(sql).unwrap_err());
        assert!(refused.contains("does not exist"), "{sql}: {refused}");
    }
}
