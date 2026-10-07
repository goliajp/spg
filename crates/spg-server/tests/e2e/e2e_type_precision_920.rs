//! 9.2.0 — a column keeps the type it was declared with: `time(2)`,
//! `timetz(1)`, `timestamp(0)` and `timestamptz(3)` keep their precision
//! and round what is written to it, and a `varchar` without a length is
//! still a varchar. SPG refused `timetz(1)`, stored every value to the
//! microsecond and reported the bare types, and stored `varchar` as text.
//! A change of type with no assignment cast needs USING. Expected values
//! are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

const TYPES: &str = "SELECT string_agg(format_type(atttypid, atttypmod), ',' ORDER BY attnum) \
                     FROM pg_attribute WHERE attrelid = 'tp'::regclass AND attnum > 0";
const VALUES: &str = "SELECT a, b, c, d, e FROM tp ORDER BY k";

#[test]
fn a_column_keeps_its_declared_type() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    ok(
        &mut s,
        "CREATE TABLE tp (k int, a varchar, b time(2), c timetz(1), d timestamp(0), \
         e timestamptz(3), f text)",
    );
    ok(&mut s, "SET TIME ZONE 'UTC'");
    ok(
        &mut s,
        "INSERT INTO tp VALUES (1, 'x', '01:02:03.4567', '01:02:03.4567+00', \
         '2024-01-01 10:00:00.6', '2024-01-01 10:00:00.12345+00', '1')",
    );
    let types = "integer,character varying,time(2) without time zone,time(1) with time zone,\
                 timestamp(0) without time zone,timestamp(3) with time zone,text";
    assert_eq!(one(&mut s, TYPES), types);
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(coalesce(datetime_precision::text, '-') || ':' || data_type, ',' \
             ORDER BY ordinal_position) FROM information_schema.columns WHERE table_name = 'tp'"
        ),
        "-:integer,-:character varying,2:time without time zone,1:time with time zone,\
         0:timestamp without time zone,3:timestamp with time zone,-:text"
    );
    let first = "x|01:02:03.46|01:02:03.5+00|2024-01-01 10:00:01|2024-01-01 10:00:00.123+00";
    assert_eq!(one(&mut s, VALUES), first);
    assert_eq!(
        one(
            &mut s,
            "SELECT pg_typeof(a), pg_typeof('01:02:03.4567+00'::timetz(2)) FROM tp"
        ),
        "character varying|time with time zone"
    );
    assert_eq!(
        one(&mut s, "SELECT '01:02:03.4567+00'::timetz(2)"),
        "01:02:03.46+00"
    );
    ok(&mut s, "UPDATE tp SET b = '11:11:11.499'");
    ok(&mut s, "ALTER TABLE tp ALTER COLUMN e TYPE timestamptz(1)");
    let after = "x|11:11:11.5|01:02:03.5+00|2024-01-01 10:00:01|2024-01-01 10:00:00.1+00";
    assert_eq!(one(&mut s, VALUES), after);
    let msgs = query(&mut s, "ALTER TABLE tp ALTER COLUMN f TYPE int");
    let e = msgs.iter().find(|m| m.ty == b'E').expect("refused");
    assert_eq!(field(&e.body, b'C').as_deref(), Some("42804"));
    assert_eq!(
        field(&e.body, b'M').as_deref(),
        Some("column \"f\" cannot be cast automatically to type integer")
    );
    assert_eq!(
        field(&e.body, b'H').as_deref(),
        Some("You might need to specify \"USING f::integer\".")
    );
    ok(
        &mut s,
        "ALTER TABLE tp ALTER COLUMN f TYPE int USING f::int",
    );
    ok(&mut s, "CREATE TABLE tp2 AS SELECT b, e FROM tp");
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(format_type(atttypid, atttypmod), ',' ORDER BY attnum) \
             FROM pg_attribute WHERE attrelid = 'tp2'::regclass AND attnum > 0"
        ),
        "time(2) without time zone,timestamp(1) with time zone"
    );
    // a result column carries its precision as the type modifier
    let msgs = query(&mut s, "SELECT b FROM tp");
    let desc = msgs.iter().find(|m| m.ty == b'T').expect("row description");
    let at = desc
        .body
        .iter()
        .skip(2)
        .position(|&b| b == 0)
        .expect("name")
        + 3;
    let typmod = i32::from_be_bytes(desc.body[at + 12..at + 16].try_into().unwrap());
    assert_eq!(typmod, 2);
    ok(
        &mut s,
        "CREATE TABLE tq (c timetz(1), h character varying, j char(2))",
    );
    ok(&mut s, "INSERT INTO tq VALUES ('01:00+00', 'x', 'y')");
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(udt_name || ':' || format_type(atttypid, atttypmod), ',' \
             ORDER BY attnum) FROM pg_attribute JOIN information_schema.columns \
             ON table_name = 'tq' AND column_name = attname \
             WHERE attrelid = 'tq'::regclass AND attnum > 0"
        ),
        "timetz:time(1) with time zone,varchar:character varying,bpchar:character(2)"
    );
    assert_eq!(
        one(&mut s, "SELECT pg_typeof(j), pg_typeof(h) FROM tq"),
        "character|character varying"
    );
    let types = types
        .replace("timestamp(3)", "timestamp(1)")
        .replace(",text", ",integer");
    let mut child = across_restarts(&dir, child, |s| {
        ok(s, "SET TIME ZONE 'UTC'");
        assert_eq!(one(s, TYPES), types);
        assert_eq!(one(s, VALUES), after);
    });
    let _ = child.kill();
    let _ = child.wait();
}
