//! 9.2.0 — `REASSIGN OWNED` rewrites the lists of what it moves, the old
//! owner's entry and its grants becoming the new owner's, so the old role
//! can then be dropped, as on PostgreSQL.
//!
//! The owners changed and every list kept naming the old role, which
//! `DROP ROLE` then refused. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn reassigned_objects_carry_their_grants_to_the_new_owner() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE ro",
        "CREATE ROLE rn",
        "CREATE ROLE rg",
        "CREATE SCHEMA sr AUTHORIZATION ro",
        "CREATE TABLE sr.t (a int)",
        "CREATE SEQUENCE sr.q",
        "CREATE FUNCTION sr.f() RETURNS int LANGUAGE sql AS 'SELECT 1'",
        "CREATE VIEW sr.v AS SELECT 1 AS x",
        "CREATE TYPE sr.e AS ENUM ('x')",
        "CREATE AGGREGATE sr.ag(int) (sfunc = int4pl, stype = int)",
        "ALTER TABLE sr.t OWNER TO ro",
        "ALTER SEQUENCE sr.q OWNER TO ro",
        "ALTER FUNCTION sr.f() OWNER TO ro",
        "ALTER VIEW sr.v OWNER TO ro",
        "ALTER TYPE sr.e OWNER TO ro",
        "ALTER AGGREGATE sr.ag(int) OWNER TO ro",
        "GRANT SELECT ON sr.t, sr.v TO rg",
        "SET ROLE ro",
        "GRANT SELECT (a) ON sr.t TO rn",
        "RESET ROLE",
        "GRANT USAGE ON SEQUENCE sr.q TO rg",
        "GRANT EXECUTE ON FUNCTION sr.f(), sr.ag(int) TO rg",
        "GRANT USAGE ON TYPE sr.e TO rg",
        "GRANT USAGE ON SCHEMA sr TO rg",
    ] {
        ok(&mut s, sql);
    }
    // the database's list is kept for its owner, PUBLIC's entry first
    let db = one(&mut s, "SELECT current_database()");
    let me = one(&mut s, "SELECT current_user");
    let alter = |owner: &str| format!("ALTER DATABASE \"{db}\" OWNER TO {owner}");
    // its owner may create in it without a grant
    ok(&mut s, "SET ROLE ro");
    assert_eq!(
        err(&mut s, "CREATE SCHEMA s_ro"),
        format!("42501 permission denied for database {db}")
    );
    ok(&mut s, "RESET ROLE");
    ok(&mut s, &alter("ro"));
    ok(&mut s, "SET ROLE ro");
    ok(&mut s, "CREATE SCHEMA s_ro");
    ok(&mut s, "RESET ROLE");
    ok(&mut s, "DROP SCHEMA s_ro");
    // a list granted under one owner is rewritten for the next
    ok(&mut s, &alter(&me));
    ok(&mut s, &format!("GRANT CONNECT ON DATABASE \"{db}\" TO rg"));
    ok(&mut s, &alter("ro"));
    let datacl = "SELECT datdba::regrole || ':' || datacl::text FROM pg_database \
                  WHERE datname = current_database()";
    assert_eq!(one(&mut s, datacl), "ro:{=Tc/ro,ro=CTc/ro,rg=c/ro}");
    ok(&mut s, "REASSIGN OWNED BY ro TO rn");
    assert_eq!(one(&mut s, datacl), "rn:{=Tc/rn,rn=CTc/rn,rg=c/rn}");
    for (sql, want) in [
        (
            "SELECT string_agg(relname || ':' || relowner::regrole || ':' || relacl::text, ' ' \
             ORDER BY relname) FROM pg_class WHERE relnamespace = 'sr'::regnamespace",
            "q:rn:{rn=rwU/rn,rg=U/rn} t:rn:{rn=arwdDxtm/rn,rg=r/rn} \
             v:rn:{rn=arwdDxtm/rn,rg=r/rn}",
        ),
        (
            "SELECT attacl FROM pg_attribute WHERE attrelid = 'sr.t'::regclass AND attname = 'a'",
            "{rn=r/rn}",
        ),
        (
            "SELECT string_agg(proname || ':' || proowner::regrole || ':' || proacl::text, ' ' \
             ORDER BY proname) FROM pg_proc WHERE pronamespace = 'sr'::regnamespace",
            "ag:rn:{=X/rn,rn=X/rn,rg=X/rn} f:rn:{=X/rn,rn=X/rn,rg=X/rn}",
        ),
        (
            "SELECT typowner::regrole || ':' || typacl::text FROM pg_type WHERE typname = 'e'",
            "rn:{=U/rn,rn=U/rn,rg=U/rn}",
        ),
        (
            "SELECT nspowner::regrole || ':' || nspacl::text FROM pg_namespace \
             WHERE nspname = 'sr'",
            "rn:{rn=UC/rn,rg=U/rn}",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "DROP ROLE ro");
    let _ = child.kill();
}
