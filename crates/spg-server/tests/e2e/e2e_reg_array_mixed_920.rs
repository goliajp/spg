//! 9.2.0 — `ARRAY[…]` of a reg* value and integers is an array of that
//! reg* type, each integer read as an oid.
//!
//! `ARRAY['pg_class'::regclass, 5]` answered `{1259,5}` of type `bigint[]`:
//! an integer beside a reg* value now goes through the implicit cast to
//! that type, as PostgreSQL resolves the elements' common type. Expected
//! values are PostgreSQL 18.6's for the same statements.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn integers_beside_a_reg_value_are_read_as_oids() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(
        &mut s,
        "CREATE TABLE rt (i int, b bigint, s smallint, o oid)",
    );
    ok(&mut s, "INSERT INTO rt VALUES (1259, 1247, 5, 1259)");
    for (sql, want) in [
        (
            "SELECT ARRAY['pg_class'::regclass, 5], pg_typeof(ARRAY['pg_class'::regclass, 5])",
            "{pg_class,5}|regclass[]",
        ),
        (
            "SELECT ARRAY[5, 'pg_class'::regclass], pg_typeof(ARRAY[5, 'pg_class'::regclass])",
            "{5,pg_class}|regclass[]",
        ),
        (
            "SELECT ARRAY['pg_class'::regclass, 1259], ARRAY['pg_class'::regclass, 5::bigint], \
             ARRAY['pg_class'::regclass, 5::smallint]",
            "{pg_class,pg_class}|{pg_class,5}|{pg_class,5}",
        ),
        (
            "SELECT ARRAY['pg_class'::regclass, NULL, 5]",
            "{pg_class,NULL,5}",
        ),
        (
            "SELECT ARRAY['pg_class'::regclass, i, b, s, o], \
             pg_typeof(ARRAY['pg_class'::regclass, i]) FROM rt",
            "{pg_class,pg_class,pg_type,5,pg_class}|regclass[]",
        ),
        (
            "SELECT ARRAY['int4'::regtype, 25], pg_typeof(ARRAY['int4'::regtype, 25])",
            "{integer,text}|regtype[]",
        ),
        (
            "SELECT ARRAY['now'::regproc, 1], ARRAY['public'::regnamespace, 2200]",
            "{now,1}|{public,public}",
        ),
        (
            "SELECT (ARRAY['pg_class'::regclass, 1247])[2], \
             pg_typeof((ARRAY['pg_class'::regclass, 1247])[2])",
            "pg_type|regclass",
        ),
        (
            "SELECT ARRAY['pg_class'::regclass, 5] = ARRAY['pg_class'::regclass, 5::regclass]",
            "t",
        ),
        (
            "SELECT ARRAY['pg_class'::regclass, 'pg_type']",
            "{pg_class,pg_type}",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    assert_eq!(
        err(
            &mut s,
            "SELECT ARRAY['pg_class'::regclass, 'int4'::regtype]"
        ),
        "42804 ARRAY could not convert type regtype to regclass"
    );
    assert!(
        err(&mut s, "SELECT ARRAY['pg_class'::regclass, 'pg_nosuch']")
            .starts_with("42P01 relation \"pg_nosuch\" does not exist")
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
