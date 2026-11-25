//! 9.2.0 — a domain keeps what its type declares beside the base type: a
//! length, a numeric's precision, a time type's precision, an interval's
//! fields and a `char(n)[]`'s element length. Its columns and the casts to
//! it are sized by them, `pg_type.typtypmod` shows them, and so pg_dump
//! writes them. `information_schema.domains` has PostgreSQL's columns, and
//! a column of a NOT NULL domain is refused a NULL by the domain, not by a
//! NOT NULL of its own. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

pub(crate) fn check(s: &mut std::net::TcpStream, cases: &[(&str, &str)]) {
    for (sql, want) in cases {
        match want.strip_prefix("ERROR:  ") {
            Some(msg) => {
                let (code, got, _) = refused(s, sql);
                assert_eq!(
                    format!("{code}: {got}"),
                    msg.lines().next().unwrap(),
                    "{sql}"
                );
            }
            None => assert_eq!(ok(s, sql).join("\n"), *want, "{sql}"),
        }
    }
}

#[test]
fn a_domain_sizes_its_values_after_a_restart() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let guard = crate::common::ChildGuard(child);
    for sql in [
        "create schema sd",
        "create domain d1 as text collate \"C\" default 'x'",
        "create domain d2 as varchar(3)",
        "create domain d3 as numeric(8,2) not null",
        "create domain d5 as timestamp(3)",
        "create domain d6 as interval hour to minute",
        "create domain d7 as int[]",
        "create domain d8 as d1",
        "create domain d13 as char(2)[]",
        "create domain d14 as time(1) with time zone",
        "create domain sd.d10 as char(4)",
        "create domain d15 as d5",
        "create table tr (a d5, b d6, c d2, e d13, f d3)",
        "insert into tr values ('2020-01-01 00:00:00.123456', '1 day 2 hours 3 minutes 4 seconds', 'ab', '{a}', 1.005)",
        "checkpoint",
    ] {
        ok(&mut s, sql);
    }
    drop(guard);
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    let cases = [
        (
            "select typname, typtypmod, format_type(typbasetype, typtypmod), typdefault from pg_type where typname ~ '^d[0-9]+$' order by 1",
            "d1|-1|text|'x'::text\nd10|8|character(4)|NULL\nd13|6|character(2)[]|NULL\nd14|1|time(1) with time zone|NULL\nd15|-1|d5|NULL\nd2|7|character varying(3)|NULL\nd3|524294|numeric(8,2)|NULL\nd5|3|timestamp(3) without time zone|NULL\nd6|201392127|interval hour to minute|NULL\nd7|-1|integer[]|NULL\nd8|-1|d1|'x'::text",
        ),
        (
            "select a, b, e, f from tr",
            "2020-01-01 00:00:00.123|1 day 02:03:00|{\"a \"}|1.01",
        ),
        (
            "select '2020-01-01 00:00:00.123456'::d5, '2020-01-01 00:00:00.123456'::d15, '3 min 4 s'::d6, '{abc,x}'::d13, 'abcd'::d2, 1.006::d3",
            "2020-01-01 00:00:00.123|2020-01-01 00:00:00.123|00:03:00|{ab,\"x \"}|abc|1.01",
        ),
        (
            "insert into tr (f, c) values (1, 'abcd')",
            "ERROR:  22001: value too long for type character varying(3)",
        ),
        (
            "select attname, atttypmod, format_type(atttypid, atttypmod) from pg_attribute where attrelid = 'tr'::regclass and attnum > 0 order by attnum",
            "a|-1|d5\nb|-1|d6\nc|-1|d2\ne|-1|d13\nf|-1|d3",
        ),
        (
            "select domain_schema, domain_name, data_type, character_maximum_length, character_octet_length, collation_name, numeric_precision, numeric_precision_radix, numeric_scale, datetime_precision, interval_type, domain_default, udt_schema, udt_name, dtd_identifier from information_schema.domains order by domain_name",
            "information_schema|cardinal_number|integer|NULL|NULL|NULL|32|2|0|NULL|NULL|NULL|pg_catalog|int4|1\ninformation_schema|character_data|character varying|NULL|1073741824|C|NULL|NULL|NULL|NULL|NULL|NULL|pg_catalog|varchar|1\npublic|d1|text|NULL|1073741824|C|NULL|NULL|NULL|NULL|NULL|'x'::text|pg_catalog|text|1\nsd|d10|character|4|16|NULL|NULL|NULL|NULL|NULL|NULL|NULL|pg_catalog|bpchar|1\npublic|d13|character[]|NULL|NULL|NULL|NULL|NULL|NULL|NULL|NULL|NULL|pg_catalog|_bpchar|1\npublic|d14|time with time zone|NULL|NULL|NULL|NULL|NULL|NULL|1|NULL|NULL|pg_catalog|timetz|1\npublic|d15|USER-DEFINED|NULL|NULL|NULL|NULL|NULL|NULL|NULL|NULL|NULL|public|d5|1\npublic|d2|character varying|3|12|NULL|NULL|NULL|NULL|NULL|NULL|NULL|pg_catalog|varchar|1\npublic|d3|numeric|NULL|NULL|NULL|8|10|2|NULL|NULL|NULL|pg_catalog|numeric|1\npublic|d5|timestamp without time zone|NULL|NULL|NULL|NULL|NULL|NULL|3|NULL|NULL|pg_catalog|timestamp|1\npublic|d6|interval|NULL|NULL|NULL|NULL|NULL|NULL|6|HOUR TO MINUTE|NULL|pg_catalog|interval|1\npublic|d7|integer[]|NULL|NULL|NULL|NULL|NULL|NULL|NULL|NULL|NULL|pg_catalog|_int4|1\npublic|d8|USER-DEFINED|NULL|NULL|C|NULL|NULL|NULL|NULL|NULL|'x'::text|public|d1|1\ninformation_schema|sql_identifier|name|NULL|NULL|C|NULL|NULL|NULL|NULL|NULL|NULL|pg_catalog|name|1\ninformation_schema|time_stamp|timestamp with time zone|NULL|NULL|NULL|NULL|NULL|NULL|2|NULL|CURRENT_TIMESTAMP(2)|pg_catalog|timestamptz|1\ninformation_schema|yes_or_no|character varying|3|12|C|NULL|NULL|NULL|NULL|NULL|NULL|pg_catalog|varchar|1",
        ),
    ];
    check(&mut s, &cases);
}

#[test]
fn a_not_null_domain_refuses_a_null_itself() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("create domain dn as int not null", ""),
            ("create table nt (a int, c dn, g dn[])", ""),
            (
                "insert into nt (a) values (1)",
                "ERROR:  23502: domain dn does not allow null values",
            ),
            (
                "insert into nt values (1, null)",
                "ERROR:  23502: domain dn does not allow null values",
            ),
            ("insert into nt values (1, 5, null)", ""),
            (
                "update nt set c = null",
                "ERROR:  23502: domain dn does not allow null values",
            ),
            ("alter table nt drop column g", ""),
            (
                "select attname, attnotnull from pg_attribute where attrelid = 'nt'::regclass and attnum > 0 order by attnum",
                "a|f\nc|f\n........pg.dropped.3........|f",
            ),
            (
                "select column_name, is_nullable from information_schema.columns where table_name = 'nt' order by ordinal_position",
                "a|YES\nc|NO",
            ),
            ("alter domain dn drop not null", ""),
            ("insert into nt values (2, null)", ""),
            ("select a, c from nt order by a", "1|5\n2|NULL"),
            (
                "alter domain dn set not null",
                "ERROR:  23502: column \"c\" of table \"nt\" contains null values",
            ),
            ("delete from nt where c is null", ""),
            ("alter domain dn set not null", ""),
            (
                "insert into nt values (3, null)",
                "ERROR:  23502: domain dn does not allow null values",
            ),
            ("select count(*) from nt", "1"),
        ],
    );
}
