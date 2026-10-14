//! 9.2.0 — `ALTER OPERATOR` and an operator's attributes, as on
//! PostgreSQL 18.6: OWNER TO and SET SCHEMA move it, SET (…) gives it
//! estimators, HASHES, MERGES, a commutator or a negator and points that
//! one back at it, and refuses to change what is already set. A commutator
//! or negator named before it is made is a shell with no function until
//! CREATE fills it; DROP takes the operator out of its partner. SPG
//! accepted ALTER and changed nothing, and dropped the estimators and
//! flags CREATE (and so a restored dump) gave.

use crate::e2e_collations_920::notices;
use crate::e2e_drop_column_920::{across_restarts, one, reconnect, start};
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

const ROWS: &str = "SELECT oprname, oprcode, oprcom::regoperator, oprnegate::regoperator, \
                    oprcanhash, oprcanmerge, oprrest, oprjoin FROM pg_operator \
                    WHERE oprname IN ('<<<', '>>>', '>>=') AND oprleft = 23 \
                    ORDER BY oprname COLLATE \"C\"";

#[test]
fn an_operator_is_altered_and_keeps_what_it_was_given() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE alice",
        "CREATE FUNCTION f10(int, int) RETURNS int LANGUAGE sql AS $$ SELECT $1 * 10 + $2 $$",
        "CREATE OPERATOR ### (LEFTARG = int, RIGHTARG = int, FUNCTION = f10)",
        "ALTER OPERATOR ### (int, int) OWNER TO alice",
        "CREATE SCHEMA s2",
        "ALTER OPERATOR ### (int, int) SET SCHEMA s2",
        "CREATE FUNCTION f11(int, int) RETURNS bool LANGUAGE sql AS $$ SELECT $1 < $2 $$",
        "CREATE FUNCTION f12(int, int) RETURNS bool LANGUAGE sql AS $$ SELECT $1 >= $2 $$",
        "CREATE OPERATOR <<< (LEFTARG = int, RIGHTARG = int, FUNCTION = f11, COMMUTATOR = >>>, \
         HASHES, MERGES, RESTRICT = scalarltsel, JOIN = scalarltjoinsel)",
        "CREATE OPERATOR >>= (LEFTARG = int, RIGHTARG = int, FUNCTION = f12)",
        "ALTER OPERATOR <<< (int, int) SET (NEGATOR = >>=)",
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(
            one(
                s,
                "SELECT oprnamespace::regnamespace, oprowner::regrole, 1 OPERATOR(s2.###) 2 \
                 FROM pg_operator WHERE oprname = '###'"
            ),
            "s2|alice|12"
        );
        // the commutator not made yet is a shell, pointing back
        assert_eq!(
            ok(s, ROWS),
            [
                "<<<|f11|>>>(integer,integer)|>>=(integer,integer)|t|t|scalarltsel|scalarltjoinsel",
                ">>=|f12|0|<<<(integer,integer)|f|f|-|-",
                ">>>|-|<<<(integer,integer)|0|f|f|-|-",
            ]
        );
    });
    let mut s = reconnect(&dir);
    ok(
        &mut s,
        "CREATE OPERATOR >>> (LEFTARG = int, RIGHTARG = int, FUNCTION = f11)",
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT oprcode, oprcom, 1 >>> 2 FROM pg_operator WHERE oprname = '>>>'"
        ),
        "f11|0|t"
    );
    ok(
        &mut s,
        "CREATE OPERATOR ~~~ (LEFTARG = int, RIGHTARG = int, FUNCTION = f11, NEGATOR = !~~)",
    );
    for (sql, code, message) in [
        (
            "ALTER OPERATOR s2.### (int, int) SET (RESTRICT = eqsel)",
            "42P13",
            "only boolean operators can have restriction selectivity",
        ),
        (
            "ALTER OPERATOR s2.### (int, int) SET (COMMUTATOR = ###)",
            "42883",
            "operator does not exist: integer ### integer",
        ),
        (
            "ALTER OPERATOR s2.### (int, int) OWNER TO nobody",
            "42704",
            "role \"nobody\" does not exist",
        ),
        (
            "ALTER OPERATOR <<< (int, int) SET (HASHES = false)",
            "42P13",
            "operator attribute \"hashes\" cannot be changed if it has already been set",
        ),
        (
            "ALTER OPERATOR <<< (int, int) SET (NEGATOR = <<<)",
            "42P13",
            "operator cannot be its own negator",
        ),
        (
            "ALTER OPERATOR <<< (int, int) SET (COMMUTATOR = NONE)",
            "42601",
            "commutator requires a parameter",
        ),
        (
            "ALTER OPERATOR <<< (int, int) SET (HASHES = maybe)",
            "42601",
            "hashes requires a Boolean value",
        ),
        (
            "ALTER OPERATOR <<< (int, int) SET (RESTRICT = nosuchfn)",
            "42883",
            "function nosuchfn(internal, oid, internal, integer) does not exist",
        ),
        (
            "ALTER OPERATOR <<< (int, int) SET (FUNCTION = f12)",
            "42601",
            "operator attribute \"function\" cannot be changed",
        ),
        (
            "ALTER OPERATOR >>> (int, int) SET (NEGATOR = !~~)",
            "42883",
            "operator is only a shell: integer !~~ integer",
        ),
        (
            "ALTER OPERATOR >>> (int, int) SET (NEGATOR = >>=)",
            "42P13",
            "negator operator >>= is already the negator of operator <<<",
        ),
        (
            "CREATE OPERATOR @@@ (LEFTARG = int, RIGHTARG = int, FUNCTION = f10, HASHES)",
            "42P13",
            "only boolean operators can hash",
        ),
        (
            "CREATE OPERATOR @@@ (LEFTARG = int, RIGHTARG = int, FUNCTION = f11, NEGATOR = @@@)",
            "42P13",
            "operator cannot be its own negator",
        ),
    ] {
        let r = refused(&mut s, sql);
        assert_eq!((r.0.as_str(), r.1.as_str()), (code, message), "{sql}");
    }
    // a word where the operator goes is read as its schema
    let r = refused(&mut s, "ALTER OPERATOR nosuch (int, int) OWNER TO alice");
    assert_eq!((r.0.as_str(), r.2.as_deref()), ("42601", Some("23")));
    // a built-in one keeps no owner to change
    ok(&mut s, "ALTER OPERATOR + (int, int) OWNER TO alice");
    assert_eq!(
        notices(
            &mut s,
            "CREATE OPERATOR %%% (LEFTARG = int, RIGHTARG = int, FUNCTION = f11, FOO = bar)"
        ),
        [(
            String::from("operator attribute \"foo\" not recognized"),
            String::new()
        )]
    );
    // a dropped operator is no longer its partner's negator, nor is one
    // made again under its name
    ok(&mut s, "DROP OPERATOR >>= (int, int)");
    ok(
        &mut s,
        "CREATE OPERATOR >>= (LEFTARG = int, RIGHTARG = int, FUNCTION = f12)",
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT oprnegate FROM pg_operator WHERE oprname = '<<<'"
        ),
        "0"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
