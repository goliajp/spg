//! A CASE or a call of the conditional family (COALESCE, GREATEST, NULLIF)
//! keeps the precision of its inputs when every one has the same, as
//! PostgreSQL describes it: `coalesce(d, e)` over two `numeric(5,2)` is
//! `numeric(5,2)` and over `timestamp(0)` columns `timestamp(0)`; an
//! untyped input, a missing ELSE or any other call (`round`, `-d`) gives
//! none. Expected values are PostgreSQL 18.6's.

use std::io::Write;
use std::net::TcpStream;

use crate::e2e_derived_column_types_920::described_typmods;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{msg, ok, q, unique_dir};

/// Each column's type modifier in the RowDescription a simple query sends.
fn executed_typmods(s: &mut TcpStream, sql: &str) -> Vec<i32> {
    let mut q = vec![b'Q'];
    q.extend_from_slice(&((sql.len() + 5) as u32).to_be_bytes());
    q.extend_from_slice(sql.as_bytes());
    q.push(0);
    s.write_all(&q).unwrap();
    let mut mods = Vec::new();
    loop {
        let (ty, body) = msg(s);
        if ty == b'T' {
            let n = u16::from_be_bytes([body[0], body[1]]) as usize;
            let mut at = 2;
            for _ in 0..n {
                at += body[at..].iter().position(|&c| c == 0).unwrap() + 1;
                let m = &body[at + 12..at + 16];
                mods.push(i32::from_be_bytes([m[0], m[1], m[2], m[3]]));
                at += 18;
            }
        }
        if ty == b'Z' {
            return mods;
        }
    }
}

const N52: i32 = (5 << 16 | 2) + 4;

#[test]
fn the_conditional_family_keeps_a_shared_precision() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(
        &mut s,
        "create table tm (d numeric(5,2), e numeric(5,2), t timestamp(0), i int)",
    );
    let sql = "select coalesce(d, e), case when i = 1 then d else e end, nullif(d, 1), \
               greatest(d, e), coalesce(t, t), coalesce(d, 1), round(d, 1), -d, abs(d), \
               case when i = 1 then t end, case when i = 1 then d end, coalesce(t, null), \
               coalesce(coalesce(t, t), t), d from tm";
    let want = vec![N52, N52, N52, N52, 0, -1, -1, -1, -1, -1, -1, -1, 0, N52];
    assert_eq!(described_typmods(&mut s, sql), want);
    assert_eq!(executed_typmods(&mut s, sql), want);
}

#[test]
fn numeric_typmods_keep_declared_negative_scales() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(
        &mut s,
        "CREATE TABLE measurements (id int, neg numeric(8,-2), pos numeric(8,2),          bare numeric, whole numeric(8), frac numeric(3,5), edge numeric(1,-1000))",
    );
    ok(
        &mut s,
        "INSERT INTO measurements VALUES          (1, 149.99, 1.235, 12.340, 12.5, .001234, NULL),          (2, -150, -1.235, NULL, NULL, NULL, NULL),          (3, NULL, NULL, 0, 0, 0, NULL)",
    );
    let sql = "SELECT neg, pos, bare, whole, frac, edge FROM measurements ORDER BY id";
    let modifiers = [526338, 524294, -1, 524292, 196617, 66588];
    assert_eq!(described_typmods(&mut s, sql), modifiers);
    assert_eq!(executed_typmods(&mut s, sql), modifiers);
    assert_eq!(
        described_typmods(
            &mut s,
            "SELECT 150::numeric(8,-2), neg::numeric(8,-2), neg::numeric(8,-3) FROM measurements",
        ),
        [526338, 526338, 526337]
    );
    assert_eq!(
        ok(&mut s, sql),
        [
            "100|1.24|12.340|13|0.00123|NULL",
            "-200|-1.24|NULL|NULL|NULL|NULL",
            "NULL|NULL|0|0|0.00000|NULL"
        ]
    );
}

#[test]
fn numeric_typmods_are_consistent_in_the_catalog() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(
        &mut s,
        "CREATE TABLE measurements (neg numeric(8,-2), pos numeric(8,2), bare numeric)",
    );
    assert_eq!(
        ok(
            &mut s,
            "SELECT attname, atttypid, atttypmod, format_type(atttypid, atttypmod)              FROM pg_attribute WHERE attrelid='measurements'::regclass AND attnum>0 ORDER BY attnum",
        ),
        [
            "neg|1700|526338|numeric(8,-2)",
            "pos|1700|524294|numeric(8,2)",
            "bare|1700|-1|numeric"
        ]
    );
    assert_eq!(
        ok(
            &mut s,
            "SELECT column_name, numeric_precision, numeric_scale FROM information_schema.columns              WHERE table_name='measurements' ORDER BY ordinal_position",
        ),
        ["neg|8|2046", "pos|8|2", "bare|NULL|NULL"]
    );
}

#[test]
fn matching_negative_numeric_modifiers_keep_statistics_column_keys() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(
        &mut s,
        "CREATE TABLE measurements (id int, neg numeric(8,-2), pos numeric(8,2))",
    );
    ok(
        &mut s,
        "CREATE STATISTICS rounded ON (CAST(neg AS decimal(8,-2))::pg_catalog.numeric(8,-2)),          id FROM measurements",
    );
    assert_eq!(
        ok(
            &mut s,
            "SELECT stxkeys::text, stxexprs IS NULL, pg_get_statisticsobjdef(oid)              FROM pg_statistic_ext WHERE stxname='rounded'",
        ),
        ["1 2|t|CREATE STATISTICS public.rounded ON id, neg FROM measurements"]
    );
    for expr in [
        "neg::numeric(9,-2)",
        "neg::numeric(8,-3)",
        "pos::numeric(8,-2)",
    ] {
        let sql = format!("CREATE STATISTICS other ON ({expr}), id FROM measurements");
        assert_eq!(
            q(&mut s, &sql).expect_err(&sql),
            "42601 CREATE STATISTICS supports only plain column keys"
        );
    }
}

#[test]
fn wide_varchar_casts_keep_the_declared_modifier_and_clip_values() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    let cast = "SELECT repeat('a',260)::varchar(255) AS narrow,                        CAST(repeat('é',260) AS character varying(256)) AS boundary,                        repeat('c',1002)::pg_catalog.varchar(1000) AS wide";
    assert_eq!(described_typmods(&mut s, cast), [259, 260, 1004]);
    assert_eq!(executed_typmods(&mut s, cast), [259, 260, 1004]);
    assert_eq!(
        ok(
            &mut s,
            &format!(
                "SELECT pg_typeof(wide)::oid, length(narrow), length(boundary), length(wide) FROM ({cast}) AS v"
            ),
        ),
        ["1043|255|256|1000"]
    );
}

#[test]
fn matching_wide_varchar_modifiers_keep_statistics_column_keys() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "CREATE DOMAIN label_domain AS varchar(256)",
        "CREATE TABLE labels (id int, a varchar(255), b varchar(256), c varchar(1000), d label_domain)",
        "CREATE STATISTICS matching ON id, (a::varchar(255)), (CAST(b AS character varying(256))),          (c::pg_catalog.varchar(1000)::varchar(1000)) FROM labels",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(
            &mut s,
            "SELECT stxkeys::text, stxexprs IS NULL, pg_get_statisticsobjdef(oid)              FROM pg_statistic_ext WHERE stxname='matching'",
        ),
        ["1 2 3 4|t|CREATE STATISTICS public.matching ON id, a, b, c FROM labels"]
    );
    assert_eq!(
        ok(
            &mut s,
            "SELECT d.refobjsubid, d.deptype FROM pg_statistic_ext s              JOIN pg_depend d ON d.objid=s.oid WHERE s.stxname='matching'              AND d.refobjid='labels'::regclass ORDER BY d.refobjsubid",
        ),
        ["1|a", "2|a", "3|a", "4|a"]
    );
    for expr in [
        "c::varchar(256)",
        "b::varchar(1000)",
        "c::text",
        "c::char(1000)",
        "d::varchar(256)",
        "b::label_domain",
        "b::varchar(256) COLLATE \"C\"",
    ] {
        let sql = format!("CREATE STATISTICS other ON id, ({expr}) FROM labels");
        assert_eq!(
            q(&mut s, &sql).expect_err(&sql),
            "42601 CREATE STATISTICS supports only plain column keys"
        );
    }
}
