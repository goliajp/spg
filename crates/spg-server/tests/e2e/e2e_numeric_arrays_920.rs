//! 9.2.0 — a `numeric[]` holds every numeric, as PostgreSQL 18.6 does: a
//! value past 38 digits, NaN, Infinity and -Infinity. Its elements were an
//! `i128` and a scale, so `array['1e39']::numeric[]` was `{0}`, `'{1e39}'`
//! was `{NULL}`, NaN and the infinities were 0, and every subscript,
//! comparison, cast and stored row carried the wrong value.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

const E39: &str = "1000000000000000000000000000000000000000";

#[test]
fn a_numeric_array_holds_every_numeric() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    let e40 = format!("{E39}0");
    let tiny = "0.000000000000000000000000000000000000000001";
    for (sql, want) in [
        ("select array['1e39']::numeric[]", format!("{{{E39}}}")),
        (
            "select array['-123456789012345678901234567890123456789012.5']::numeric[]",
            String::from("{-123456789012345678901234567890123456789012.5}"),
        ),
        (
            "select array['NaN','Infinity','-Infinity']::numeric[]",
            String::from("{NaN,Infinity,-Infinity}"),
        ),
        (
            "select '{1e39,NaN,Infinity}'::numeric[]",
            format!("{{{E39},NaN,Infinity}}"),
        ),
        ("select array[1e39, 2]::numeric[]", format!("{{{E39},2}}")),
        ("select pg_typeof(array[1e39])", String::from("numeric[]")),
        (
            "select array[1, 1e39, 'Infinity'::numeric, null]",
            format!("{{1,{E39},Infinity,NULL}}"),
        ),
        (
            "select array_append(array[1.5], 1e40)",
            format!("{{1.5,{e40}}}"),
        ),
        (
            "select array_agg(x) from (values (1e39), ('NaN'::numeric), (1.5)) v(x)",
            format!("{{{E39},NaN,1.5}}"),
        ),
        (
            "select array['1e39','NaN']::numeric[] || array[1.5]",
            format!("{{{E39},NaN,1.5}}"),
        ),
        (
            &format!("select array['{tiny}']::numeric[]"),
            format!("{{{tiny}}}"),
        ),
        (
            "select (array['1e39']::numeric[])[1] + 1",
            format!("{}1", &E39[..39]),
        ),
        (
            "select array_position(array['1e39','NaN']::numeric[], 'NaN')",
            String::from("2"),
        ),
        (
            "select array['1e39']::numeric[] < array['2e39']::numeric[]",
            String::from("t"),
        ),
        (
            "select array['NaN']::numeric[] = array['NaN']::numeric[], \
             array['1.10']::numeric[] = array['1.1']::numeric[]",
            String::from("t|t"),
        ),
        (
            "select array['1e39']::numeric(50,2)[]",
            format!("{{{E39}.00}}"),
        ),
        (
            "select array['1e39']::numeric[]::float8[]",
            String::from("{1e+39}"),
        ),
        (
            "select array['NaN','-Infinity']::numeric[]::float8[]",
            String::from("{NaN,-Infinity}"),
        ),
        (
            "select array[2.5, 1e39, 'NaN'::numeric]::float8[]",
            String::from("{2.5,1e+39,NaN}"),
        ),
        (
            "select array[1.5::float8, 1e39]",
            String::from("{1.5,1e+39}"),
        ),
        (
            "select array[1.5::real, 'NaN'::numeric]",
            String::from("{1.5,NaN}"),
        ),
        (
            "select array_append(null::numeric[], 1e39), \
             pg_typeof(array_append(null::numeric[], 1e39))",
            format!("{{{E39}}}|numeric[]"),
        ),
        (
            "select array_agg(x), pg_typeof(array_agg(x)) \
             from (values (1.5::real), ('NaN'::numeric)) v(x)",
            String::from("{1.5,NaN}|real[]"),
        ),
        (
            "select percentile_cont(array[0.25, 0.5]) within group (order by x) \
             from generate_series(1,5) x",
            String::from("{2,3}"),
        ),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
    assert_eq!(
        ok(&mut s, "select unnest(array['1e39','NaN']::numeric[])"),
        [E39, "NaN"]
    );
    assert_eq!(
        ok(
            &mut s,
            "select array['NaN'::float8, '1e300', '-Infinity']::numeric[]"
        ),
        [format!("{{NaN,1{},-Infinity}}", "0".repeat(300))]
    );
}

#[test]
fn a_numeric_array_is_cast_and_refused_as_its_elements_are() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "create extension vector");
    let e50 = format!("0.{}1", "0".repeat(49));
    for (sql, want) in [
        (
            "select array['1e39']::numeric[]::vector",
            format!("22003 \"{E39}\" is out of range for type real"),
        ),
        (
            "select array['NaN']::numeric[]::vector",
            String::from("22000 NaN not allowed in vector"),
        ),
        (
            "select array['Infinity']::numeric[]::vector",
            String::from("22000 infinite value not allowed in vector"),
        ),
        (
            "select array['1e-50']::numeric[]::vector",
            format!("22003 \"{e50}\" is out of range for type real"),
        ),
        (
            "select array['1e-50']::numeric[]::real[]",
            format!("22003 \"{e50}\" is out of range for type real"),
        ),
        (
            "select array['1e400']::numeric[]::float8[]",
            format!(
                "22003 \"1{}\" is out of range for type double precision",
                "0".repeat(400)
            ),
        ),
        (
            "select array['1e20']::numeric[]::int[]",
            String::from("22003 integer out of range"),
        ),
        (
            "select array['NaN']::numeric[]::int[]",
            String::from("0A000 cannot convert NaN to integer"),
        ),
        (
            "select '{1e39}'::numeric(5,2)[]",
            String::from("22003 numeric field overflow"),
        ),
        (
            "select 'Infinity'::numeric::bigint",
            String::from("0A000 cannot convert infinity to bigint"),
        ),
        (
            "select ts_rank(array[0.1,0.2,0.4,1e39], to_tsvector('a b'), to_tsquery('b'))",
            format!("22003 \"{E39}\" is out of range for type real"),
        ),
        (
            "select percentile_disc(array[0.25, 1e39]) within group (order by x) \
             from generate_series(1,5) x",
            String::from("22003 percentile value 1e+39 is not between 0 and 1"),
        ),
    ] {
        assert_eq!(err_detail(&mut s, sql).0, want, "{sql}");
    }
}

#[test]
fn a_numeric_array_reads_back_after_a_restart() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "create table nb (a numeric[])");
    ok(
        &mut s,
        "insert into nb values ('{1e39,NaN,-Infinity,3.25}'), (array[1e40])",
    );
    ok(&mut s, "checkpoint");
    ok(
        &mut s,
        "insert into nb values ('{Infinity,-0.000000000000000000000000000000000000000001}')",
    );
    let want = [
        format!("{{{E39},NaN,-Infinity,3.25}}"),
        format!("{{{E39}0}}"),
        String::from("{Infinity,-0.000000000000000000000000000000000000000001}"),
    ];
    assert_eq!(ok(&mut s, "select a from nb order by a"), want);
    child.kill().unwrap();
    child.wait().unwrap();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    assert_eq!(ok(&mut s, "select a from nb order by a"), want);
}

#[test]
fn a_numeric_reaches_a_binary_client_as_numeric_send_writes_it() {
    use crate::e2e_pg_extended::{local_spawn, open, unique_tmpdir};
    use crate::e2e_user_type_wire_920::binary;
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    let hex = |h: &str| -> Vec<u8> {
        (0..h.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap())
            .collect()
    };
    // PG 18.6's numeric_send and array_send of the same values
    let rows = binary(
        &mut s,
        "select 'NaN'::numeric, '-Infinity'::numeric, 1e39, -0.000123, 0.00, \
         array['1e39', 'NaN', null, '-1.5']::numeric[]",
    );
    let want = [
        "00000000c0000000",
        "00000000f0000020",
        "000100090000000003e8",
        "0002ffff40000006000108fc",
        "0000000000000002",
        "0000000100000001000006a400000004000000010000000a000100090000000003e8000000080000\
         0000c0000000ffffffff0000000c000200004000000100011388",
    ];
    let got: Vec<Vec<u8>> = rows[0].iter().map(|c| c.clone().unwrap()).collect();
    assert_eq!(got, want.map(hex));
}
