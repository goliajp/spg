//! A built-in operator over two operands of known types that PostgreSQL
//! 18.6 reaches only by converting one of them: `ts - d` is `timestamp -
//! timestamp`, `t * 2` is `interval * double precision`, `t < tt` compares
//! two timetz. SPG refused these as `operator does not exist`, and the
//! pairs no operator takes it refused only once a row was read, in words of
//! its own (`cannot convert date to FLOAT`), or answered (`d + bigint`).
//! The expectations are PostgreSQL 18.6's, over the same row.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};
use std::net::TcpStream;

/// `CODE message` of the error a statement raises.
fn refusal(s: &mut TcpStream, sql: &str) -> String {
    let msgs = query(s, sql);
    let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
    let get = |c| field(&e.body, c).unwrap_or_default();
    format!("{} {}", get(b'C'), get(b'M'))
}

const ANSWERS: &[(&str, &str)] = &[
    ("d + tt", "timestamp with time zone|2020-01-01 08:00:00+00"),
    ("tt + d", "timestamp with time zone|2020-01-01 08:00:00+00"),
    ("d - t", "timestamp without time zone|2019-12-31 14:00:00"),
    ("d - ts", "interval|-10:00:00"),
    ("ts - d", "interval|10:00:00"),
    ("f4 * m", "money|$1.50"),
    ("m / f4", "money|$0.67"),
    ("f4 * t", "interval|15:00:00"),
    ("i2 * t", "interval|20:00:00"),
    ("i8 * t", "interval|40:00:00"),
    ("n * t", "interval|35:00:00"),
    ("t / i4", "interval|03:20:00"),
    ("t / n", "interval|02:51:25.714286"),
    ("iv + tt", "time with time zone|10:00:00+02"),
    ("tt - iv", "time with time zone|10:00:00+02"),
    ("t + tt", "time with time zone|20:00:00+02"),
    ("tt - t", "time with time zone|00:00:00+02"),
    ("iv - t", "interval|1 day -10:00:00"),
    ("iv < t", "boolean|false"),
    ("t < iv", "boolean|true"),
    ("t < tt", "boolean|false"),
    ("t = tt", "boolean|false"),
    ("tt < t", "boolean|true"),
];

const REFUSED: &[(&str, &str)] = &[
    ("d + i8", "date + bigint"),
    ("i8 + d", "bigint + date"),
    ("ts * i4", "timestamp without time zone * integer"),
    ("b + i4", "boolean + integer"),
    ("tx - i4", "text - integer"),
    ("j * d", "jsonb * date"),
    ("z * d", "timestamp with time zone * date"),
];

#[test]
fn an_operator_converts_its_operands_as_postgresql_resolves_it() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "set timezone = 'UTC'");
    ok(
        &mut s,
        "create table ty (i2 int2, i4 int4, i8 int8, f4 float4, n numeric, d date, t time, \
         tt timetz, ts timestamp, z timestamptz, iv interval, m money, tx text, b bool, j jsonb)",
    );
    // refused before a row is read, accepted likewise
    for (e, want) in REFUSED {
        assert_eq!(
            refusal(&mut s, &format!("select {e} from ty")),
            format!("42883 operator does not exist: {want}"),
            "{e}"
        );
    }
    for (e, _) in ANSWERS {
        ok(&mut s, &format!("select {e} from ty"));
    }
    ok(
        &mut s,
        "insert into ty values (2, 3, 4, 1.5, 3.5, '2020-01-01', '10:00', '10:00+02', \
         '2020-01-01 10:00', '2020-01-01 10:00+00', '1 day', 1, 'x', true, '{\"a\":1}')",
    );
    for (e, want) in ANSWERS {
        let got = one(
            &mut s,
            &format!("select pg_typeof({e})::text || '|' || ({e})::text from ty"),
        );
        assert_eq!(got, *want, "{e}");
    }
    for (e, want) in REFUSED {
        assert_eq!(
            refusal(&mut s, &format!("select {e} from ty")),
            format!("42883 operator does not exist: {want}"),
            "{e}"
        );
    }
}

/// The conversion is the evaluator's, so a default, a check and a PL/pgSQL
/// assignment take it too, not only a query.
#[test]
fn a_default_a_check_and_plpgsql_convert_alike() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(
        &mut s,
        "create table cx (a interval, b timestamp, \
         c interval default ('2020-01-02'::date - '2020-01-01 10:00'::timestamp), \
         d interval check (d < '10:00'::time))",
    );
    ok(
        &mut s,
        "insert into cx (a, b) values ('2020-01-02'::date - '2020-01-01 10:00'::timestamp, \
         '2020-01-01'::timestamp + '10:00'::time)",
    );
    ok(&mut s, "insert into cx (a, d) values ('1 day', '1 hour')");
    assert_eq!(
        one(
            &mut s,
            "select string_agg(concat_ws('/', a, b, c, d), ' ' order by a) from cx"
        ),
        "14:00:00/2020-01-01 10:00:00/14:00:00 1 day/14:00:00/01:00:00"
    );
    ok(
        &mut s,
        "create function iv() returns interval language plpgsql as $$ declare x interval; \
         begin x := '2020-01-02'::date - '2020-01-01 10:00'::timestamp; return x; end $$",
    );
    assert_eq!(one(&mut s, "select iv()"), "14:00:00");
}
