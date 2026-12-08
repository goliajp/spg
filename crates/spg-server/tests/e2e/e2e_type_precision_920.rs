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

const TIMESTAMP_CASTS: &str = "SELECT CAST('2024-01-02 03:04:05.123789' AS timestamp(7)) AS local_time, \
     '2024-01-02 03:04:05.123789+00'::timestamp(7) with time zone AS utc_time";
const TIMESTAMP_WARNINGS: [&str; 2] = [
    "TIMESTAMP(7) precision reduced to maximum allowed, 6",
    "TIMESTAMP(7) WITH TIME ZONE precision reduced to maximum allowed, 6",
];

fn precision_warnings(messages: &[crate::e2e_error_position_900::PgMessage]) -> Vec<String> {
    messages
        .iter()
        .filter(|m| m.ty == b'N')
        .map(|m| {
            assert_eq!(field(&m.body, b'S').as_deref(), Some("WARNING"));
            assert_eq!(field(&m.body, b'C').as_deref(), Some("22023"));
            field(&m.body, b'M').expect("warning message")
        })
        .collect()
}

#[test]
fn timestamp_casts_warn_and_keep_the_effective_precision() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "SET TIME ZONE 'UTC'");
    let direct = query(&mut s, TIMESTAMP_CASTS);
    assert_eq!(precision_warnings(&direct), TIMESTAMP_WARNINGS);
    assert_eq!(
        one(&mut s, TIMESTAMP_CASTS),
        "2024-01-02 03:04:05.123789|2024-01-02 03:04:05.123789+00"
    );
    let sql_prepare = query(&mut s, &format!("PREPARE time_casts AS {TIMESTAMP_CASTS}"));
    assert_eq!(precision_warnings(&sql_prepare), TIMESTAMP_WARNINGS);
    assert_eq!(
        precision_warnings(&query(&mut s, "EXECUTE time_casts")),
        Vec::<String>::new()
    );
    assert_extended_timestamp_precision(&mut s);
}

fn assert_extended_timestamp_precision(s: &mut std::net::TcpStream) {
    use crate::e2e_error_position_900::{read_until_ready, send_msg};

    for statement in ["first", "second"] {
        send_msg(
            s,
            b'P',
            format!("{statement}\0{TIMESTAMP_CASTS}\0\0\0").as_bytes(),
        );
        send_msg(s, b'D', format!("S{statement}\0").as_bytes());
        send_msg(s, b'S', &[]);
        let messages = read_until_ready(s);
        assert_eq!(precision_warnings(&messages), TIMESTAMP_WARNINGS);
        let complete = messages
            .iter()
            .position(|m| m.ty == b'1')
            .expect("ParseComplete");
        assert!(messages[..complete].iter().any(|m| m.ty == b'N'));
        let row = &messages
            .iter()
            .find(|m| m.ty == b'T')
            .expect("RowDescription")
            .body;
        assert_eq!(&row[..2], &2_i16.to_be_bytes());
        let mut fields = &row[2..];
        for (name, oid) in [("local_time", 1114_u32), ("utc_time", 1184)] {
            let end = fields.iter().position(|&b| b == 0).expect("field name");
            assert_eq!(&fields[..end], name.as_bytes());
            let metadata = &fields[end + 1..];
            assert_eq!(&metadata[6..10], &oid.to_be_bytes());
            assert_eq!(&metadata[12..16], &6_i32.to_be_bytes());
            fields = &metadata[18..];
        }
        assert_eq!(fields, &[] as &[u8]);
    }
}

#[test]
fn statistics_casts_warn_when_executed() {
    use crate::e2e_error_position_900::{read_until_ready, send_msg};

    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    ok(
        &mut s,
        "CREATE TABLE times (i int, t timestamp(6), z timestamptz(6), narrow timestamp(3))",
    );
    let create = "CREATE STATISTICS time_stats ON i, (t::timestamp(7)), \
                  (CAST(z AS timestamptz(7))) FROM times";
    send_msg(&mut s, b'P', format!("stats\0{create}\0\0\0").as_bytes());
    send_msg(&mut s, b'D', b"Sstats\0");
    send_msg(&mut s, b'S', &[]);
    let parsed = read_until_ready(&mut s);
    assert_eq!(precision_warnings(&parsed), Vec::<String>::new());
    assert!(parsed.iter().any(|m| m.ty == b'1'));
    send_msg(&mut s, b'B', b"\0stats\0\0\0\0\0\0\0");
    send_msg(&mut s, b'E', b"\0\0\0\0\0");
    send_msg(&mut s, b'S', &[]);
    let executed = read_until_ready(&mut s);
    assert_eq!(precision_warnings(&executed), TIMESTAMP_WARNINGS);
    assert!(executed.iter().any(|m| m.ty == b'C'));
    assert_eq!(
        one(
            &mut s,
            "SELECT stxkeys::text, stxexprs IS NULL, pg_get_statisticsobjdef(oid)              FROM pg_statistic_ext WHERE stxname = 'time_stats'"
        ),
        "1 2 3|t|CREATE STATISTICS public.time_stats ON i, t, z FROM times"
    );
    let direct = query(
        &mut s,
        "CREATE STATISTICS time_direct ON i, (t::timestamp(7)) FROM times",
    );
    assert_eq!(precision_warnings(&direct), [TIMESTAMP_WARNINGS[0]]);
    let different = query(
        &mut s,
        "CREATE STATISTICS time_other ON i, (narrow::timestamp(7)) FROM times",
    );
    let err = different
        .iter()
        .find(|m| m.ty == b'E')
        .expect("expression unsupported");
    assert_eq!(field(&err.body, b'C').as_deref(), Some("42601"));
}
