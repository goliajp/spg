//! 9.2.0 — `CREATE SUBSCRIPTION … WITH (…)`, which pg_dump writes for every
//! subscription (`WITH (connect = false, slot_name = '…')`), was a syntax
//! error, and so was the `ALTER SUBSCRIPTION … OWNER TO` after it. The
//! options are checked as PostgreSQL 18.6 checks them; connect, enabled and
//! slot_name take effect, and an option SPG does not implement is accepted
//! at PostgreSQL's default and refused at any other value.
//! Messages, SQLSTATEs and catalog rows are PostgreSQL 18.6's.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query, refused};
use crate::e2e_table_locks_920::{ok, unique_dir};

const HEAD: &str = "create subscription q connection 'host=nowhere' publication p with ";

#[test]
fn subscription_options_are_checked_and_the_ones_spg_has_take_effect() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    let long = "a".repeat(64);
    let mut wrong = Vec::new();
    for (opts, code, msg) in [
        (
            "(nosuch = 1)",
            "42601",
            "unrecognized subscription parameter: \"nosuch\"",
        ),
        (
            "(connect = false, enabled = true)",
            "42601",
            "connect = false and enabled = true are mutually exclusive options",
        ),
        (
            "(connect = false, create_slot = true)",
            "42601",
            "connect = false and create_slot = true are mutually exclusive options",
        ),
        (
            "(connect = false, copy_data = true)",
            "42601",
            "connect = false and copy_data = true are mutually exclusive options",
        ),
        (
            "(slot_name = none)",
            "42601",
            "subscription with slot_name = NONE must also set enabled = false",
        ),
        (
            "(slot_name = none, enabled = false)",
            "42601",
            "subscription with slot_name = NONE must also set create_slot = false",
        ),
        (
            "(connect = 'maybe')",
            "42601",
            "connect requires a Boolean value",
        ),
        (
            "(connect = false, connect = false)",
            "42601",
            "conflicting or redundant options",
        ),
        (
            "(connect = false, streaming = 'bogus')",
            "42601",
            "streaming requires a Boolean value or \"parallel\"",
        ),
        (
            "(connect = false, origin = 'x')",
            "22023",
            "unrecognized origin value: \"x\"",
        ),
        (
            "(connect = false, synchronous_commit = 'bogus')",
            "22023",
            "invalid value for parameter \"synchronous_commit\": \"bogus\"",
        ),
        (
            "(connect = false, slot_name = 'Bad Name')",
            "42602",
            "replication slot name \"Bad Name\" contains invalid character",
        ),
        (
            "(connect = false, slot_name = '')",
            "42602",
            "replication slot name \"\" is too short",
        ),
        (
            "(connect = false, binary = maybe)",
            "42601",
            "binary requires a Boolean value",
        ),
        // what SPG does not implement, at a value other than the default
        (
            "(connect = false, binary = true)",
            "0A000",
            "subscription parameter \"binary\" = true is not supported",
        ),
        (
            "(connect = false, origin = none)",
            "0A000",
            "subscription parameter \"origin\" = none is not supported",
        ),
    ] {
        let sql = format!("{HEAD}{opts}");
        let (c, m, _) = refused(&mut s, &sql);
        if (c.as_str(), m.as_str()) != (code, msg) {
            wrong.push(format!("{opts}: {c} {m}"));
        }
    }
    let (c, m, _) = refused(
        &mut s,
        &format!("{HEAD}(connect = false, slot_name = '{long}')"),
    );
    if (c.as_str(), m.as_str())
        != (
            "42622",
            format!("replication slot name \"{long}\" is too long").as_str(),
        )
    {
        wrong.push(format!("long slot name: {c} {m}"));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");

    // connect = false: created, disabled, with PostgreSQL's warning
    let msgs = query(
        &mut s,
        &format!(
            "{HEAD}(connect = false, origin = 'ANY', streaming = parallel, \
             synchronous_commit = off, password_required = true, binary = false)"
        ),
    );
    assert!(
        msgs.iter().all(|m| m.ty != b'E'),
        "refused a default-valued option"
    );
    let warning = msgs.iter().find(|m| m.ty == b'N').expect("a warning");
    assert_eq!(
        field(&warning.body, b'M').as_deref(),
        Some("subscription was created, but is not connected")
    );
    assert_eq!(field(&warning.body, b'C').as_deref(), Some("01000"));
    assert_eq!(
        field(&warning.body, b'H').as_deref(),
        Some(
            "To initiate replication, you must manually create the replication slot, \
             enable the subscription, and refresh the subscription."
        )
    );
    ok(
        &mut s,
        "create subscription q2 connection 'host=nowhere' publication p \
         with (slot_name = none, enabled = false, create_slot = false, connect = false)",
    );
    ok(
        &mut s,
        "create subscription q3 connection 'host=nowhere' publication p \
         with (connect = false, slot_name = 'zz')",
    );
    assert_eq!(
        ok(
            &mut s,
            "select subname, subenabled, coalesce(subslotname::text, 'NULL') \
             from pg_subscription order by 1"
        ),
        vec!["q|f|q", "q2|f|NULL", "q3|f|zz"]
    );
    // they are the session database's, which is how pg_dump finds them
    assert_eq!(
        ok(
            &mut s,
            "select count(*) from pg_subscription \
             where subdbid = (select oid from pg_database where datname = current_database())"
        ),
        vec!["3"]
    );

    // ALTER SUBSCRIPTION … OWNER TO, which a dump writes after each one
    for (sql, code, msg) in [
        (
            "alter subscription nosuch owner to postgres",
            "42704",
            "subscription \"nosuch\" does not exist",
        ),
        (
            "alter subscription q owner to nosuchrole",
            "42704",
            "role \"nosuchrole\" does not exist",
        ),
    ] {
        let (c, m, _) = refused(&mut s, sql);
        assert_eq!((c.as_str(), m.as_str()), (code, msg), "{sql}");
    }
    ok(&mut s, "create role zsub_r");
    ok(&mut s, "alter subscription q owner to zsub_r");
    assert_eq!(
        ok(
            &mut s,
            "select subname, subowner::regrole::text from pg_subscription order by 1"
        ),
        vec!["q|zsub_r", "q2|postgres", "q3|postgres"]
    );
    let msgs = query(&mut s, "drop role zsub_r");
    let e = msgs
        .iter()
        .find(|m| m.ty == b'E')
        .expect("drop role refused");
    assert_eq!(field(&e.body, b'C').as_deref(), Some("2BP01"));
    assert_eq!(
        field(&e.body, b'D').as_deref(),
        Some("owner of subscription q")
    );
    ok(&mut s, "drop subscription q");
    // a namesake made later does not inherit the owner
    ok(
        &mut s,
        "create subscription q connection 'host=nowhere' publication p with (connect = false)",
    );
    assert_eq!(
        ok(
            &mut s,
            "select subowner::regrole::text from pg_subscription where subname = 'q'"
        ),
        vec!["postgres"]
    );
    ok(&mut s, "drop role zsub_r");
}
