//! 9.2.0 — `DROP ROLE` answers as PostgreSQL 18 does.
//!
//! It took one name, so `DROP ROLE a, b` was a syntax error, and so was
//! the `DROP GROUP` spelling. A missing role said `DROP USER: user not
//! found` under 42000 instead of 42704 `role "x" does not exist`, and
//! the roles no CREATE ROLE made — the bootstrap superuser, the login
//! role, `pg_monitor` — got the same sentence although they exist.

use spg_engine::{Engine, QueryResult};

fn err(e: &mut Engine, sql: &str) -> String {
    let err = e.execute(sql).expect_err(sql);
    let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
    format!("{code} {msg}")
}

fn roles(e: &mut Engine) -> String {
    match e
        .execute("SELECT string_agg(rolname, ',' ORDER BY rolname) FROM pg_roles WHERE rolname LIKE 'dr%'")
        .unwrap()
    {
        QueryResult::Rows { rows, .. } => spg_engine::eval::value_to_text(&rows[0].values[0]),
        other => panic!("{other:?}"),
    }
}

#[test]
fn drop_role_takes_a_list_and_drops_all_or_none() {
    let mut e = Engine::new();
    for sql in ["CREATE ROLE dra", "CREATE ROLE drb", "CREATE ROLE drc"] {
        e.execute(sql).unwrap();
    }
    assert_eq!(
        err(&mut e, "DROP ROLE dra, nosuchrole, drb"),
        "42704 role \"nosuchrole\" does not exist"
    );
    assert_eq!(roles(&mut e), "dra,drb,drc");
    // The missing role is named before the pinned one, wherever it stands.
    assert_eq!(
        err(&mut e, "DROP ROLE pg_monitor, nosuchrole"),
        "42704 role \"nosuchrole\" does not exist"
    );
    e.execute("DROP ROLE IF EXISTS dra, nosuchrole, drb")
        .unwrap();
    assert_eq!(roles(&mut e), "drc");
    e.execute("DROP GROUP drc").unwrap();
    assert_eq!(roles(&mut e), "NULL");
    e.execute("DROP GROUP IF EXISTS drc").unwrap();
}

#[test]
fn drop_role_refuses_what_postgres_refuses() {
    let mut e = Engine::new();
    for (sql, want) in [
        (
            "DROP ROLE nosuchrole",
            "42704 role \"nosuchrole\" does not exist",
        ),
        (
            "DROP USER nosuchrole",
            "42704 role \"nosuchrole\" does not exist",
        ),
        (
            "DROP ROLE CURRENT_USER",
            "22023 cannot use special role specifier in DROP ROLE",
        ),
        (
            "DROP ROLE PUBLIC",
            "22023 cannot use special role specifier in DROP ROLE",
        ),
        (
            "DROP ROLE \"public\"",
            "22023 cannot use special role specifier in DROP ROLE",
        ),
        ("DROP ROLE admin", "55006 current user cannot be dropped"),
        (
            "DROP ROLE pg_monitor",
            "2BP01 cannot drop role pg_monitor because it is required by the database system",
        ),
        (
            "DROP ROLE IF EXISTS postgres",
            "2BP01 cannot drop role postgres because it is required by the database system",
        ),
    ] {
        assert_eq!(err(&mut e, sql), want, "{sql}");
    }
    e.execute("CREATE ROLE drs SUPERUSER").unwrap();
    e.execute("SET ROLE drs").unwrap();
    assert_eq!(
        err(&mut e, "DROP ROLE admin"),
        "55006 session user cannot be dropped"
    );
    assert_eq!(
        err(&mut e, "DROP ROLE drs"),
        "55006 current user cannot be dropped"
    );
}
