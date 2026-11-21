//! 9.2.0 — ALTER SUBSCRIPTION's forms besides OWNER TO, which were all a
//! syntax error: ENABLE, DISABLE, CONNECTION, SET / ADD / DROP PUBLICATION,
//! REFRESH PUBLICATION, SET (…), SKIP and RENAME, with PostgreSQL 18.6's
//! errors. Where SPG differs on purpose it says so below.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn alter_subscription_changes_what_postgresql_changes() {
    let mut e = Engine::new();
    let row = "SELECT subname, subenabled, subconninfo, subpublications, subslotname \
               FROM pg_subscription ORDER BY 1";
    for (sql, want) in [
        (
            "CREATE SUBSCRIPTION s9 CONNECTION 'host=up dbname=x' PUBLICATION p1, p2 WITH (connect = false)",
            "",
        ),
        ("ALTER SUBSCRIPTION s9 ENABLE", ""),
        ("SELECT subenabled FROM pg_subscription", "t"),
        (
            "ALTER SUBSCRIPTION s9 SET (slot_name = none)",
            "ERROR:  55000: cannot set slot_name = NONE for enabled subscription",
        ),
        ("ALTER SUBSCRIPTION s9 DISABLE", ""),
        ("ALTER SUBSCRIPTION s9 CONNECTION 'host=up2 dbname=y'", ""),
        (
            "ALTER SUBSCRIPTION s9 CONNECTION 'not a conninfo'",
            "ERROR:  42601: invalid connection string syntax: missing \"=\" after \"not\" in connection info string\n",
        ),
        (
            "ALTER SUBSCRIPTION s9 SET PUBLICATION p3",
            "ERROR:  55000: ALTER SUBSCRIPTION with refresh is not allowed for disabled subscriptions\n\
             HINT:  Use ALTER SUBSCRIPTION ... SET PUBLICATION ... WITH (refresh = false).",
        ),
        (
            "ALTER SUBSCRIPTION s9 SET PUBLICATION p3 WITH (refresh = false)",
            "",
        ),
        (
            "ALTER SUBSCRIPTION s9 ADD PUBLICATION p4 WITH (refresh = false)",
            "",
        ),
        (
            "ALTER SUBSCRIPTION s9 ADD PUBLICATION p4 WITH (refresh = false)",
            "ERROR:  42710: publication \"p4\" is already in subscription \"s9\"",
        ),
        (
            "ALTER SUBSCRIPTION s9 SET PUBLICATION p2, p2 WITH (refresh = false)",
            "ERROR:  42710: publication name \"p2\" used more than once",
        ),
        (
            "ALTER SUBSCRIPTION s9 DROP PUBLICATION p3 WITH (refresh = false)",
            "",
        ),
        (
            "ALTER SUBSCRIPTION s9 DROP PUBLICATION nosuch WITH (refresh = false)",
            "ERROR:  42P17: publication \"nosuch\" is not in subscription \"s9\"",
        ),
        (
            "ALTER SUBSCRIPTION s9 DROP PUBLICATION p4 WITH (refresh = false)",
            "ERROR:  42P17: cannot drop all the publications from a subscription",
        ),
        (
            "ALTER SUBSCRIPTION s9 REFRESH PUBLICATION",
            "ERROR:  55000: ALTER SUBSCRIPTION ... REFRESH is not allowed for disabled subscriptions",
        ),
        ("ALTER SUBSCRIPTION s9 SET (slot_name = none)", ""),
        (
            "ALTER SUBSCRIPTION s9 ENABLE",
            "ERROR:  55000: cannot enable subscription that does not have a slot name",
        ),
        (
            "ALTER SUBSCRIPTION s9 SET (nosuch = 1)",
            "ERROR:  42601: unrecognized subscription parameter: \"nosuch\"",
        ),
        (
            "ALTER SUBSCRIPTION s9 SET (connect = false)",
            "ERROR:  42601: unrecognized subscription parameter: \"connect\"",
        ),
        (
            "ALTER SUBSCRIPTION s9 SKIP (lsn = 'junk')",
            "ERROR:  22P02: invalid input syntax for type pg_lsn: \"junk\"",
        ),
        ("ALTER SUBSCRIPTION s9 SKIP (lsn = none)", ""),
        // SPG implements no other option but at its default, and has no
        // PostgreSQL LSN to skip to: refused rather than taken and ignored
        (
            "ALTER SUBSCRIPTION s9 SET (synchronous_commit = 'local')",
            "ERROR:  0A000: subscription parameter \"synchronous_commit\" = local is not supported",
        ),
        (
            "ALTER SUBSCRIPTION s9 SET (binary = false, origin = any)",
            "",
        ),
        (
            "ALTER SUBSCRIPTION s9 SKIP (lsn = '0/12345')",
            "ERROR:  0A000: subscription parameter \"lsn\" = 0/12345 is not supported",
        ),
        (
            "CREATE SUBSCRIPTION s8 CONNECTION 'host=up dbname=x' PUBLICATION p1 WITH (connect = false)",
            "",
        ),
        (
            "ALTER SUBSCRIPTION s9 RENAME TO s8",
            "ERROR:  42710: subscription \"s8\" already exists",
        ),
        ("CREATE ROLE subo", ""),
        ("ALTER SUBSCRIPTION s9 OWNER TO subo", ""),
        ("ALTER SUBSCRIPTION s9 RENAME TO s9b", ""),
        (
            "ALTER SUBSCRIPTION nosuch ENABLE",
            "ERROR:  42704: subscription \"nosuch\" does not exist",
        ),
        // a subscription is not undone with a transaction: refused in one
        ("BEGIN", ""),
        (
            "ALTER SUBSCRIPTION s8 DISABLE",
            "ERROR:  25001: ALTER SUBSCRIPTION cannot run inside a transaction block",
        ),
        ("ROLLBACK", ""),
        (
            row,
            "s8|f|host=up dbname=x|{p1}|s8\ns9b|f|host=up2 dbname=y|{p4}|",
        ),
        // its owner goes with the new name
        (
            "SELECT pg_get_userbyid(subowner) FROM pg_subscription WHERE subname = 's9b'",
            "subo",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
