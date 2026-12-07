//! 9.2.0 — MySQL's CAST of a string to a number, as MySQL 9.7 answers it.
//! DOUBLE and FLOAT read its leading number, exponent included (`'1e3x'` is
//! 1000); DECIMAL reads the same and rounds it to the scale; SIGNED and
//! UNSIGNED read the leading digits only (`'2.7'` is 2, `'1e3x'` 1). What
//! each drops is a 1292 warning naming the type, and a negative string cast
//! UNSIGNED a 1105. In a write under a strict `sql_mode` the warning is the
//! statement's error. SPG refused a DOUBLE or DECIMAL cast of a string that
//! was no number ("invalid input syntax"), read SIGNED by rounding (`'2.7'`
//! 3, `'.5'` 1, `'1e3x'` 1000) without a warning, refused `abs('2x')` and
//! every CAST in an INSERT's VALUES, and warned twice for a cast constant.

use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, err_of, exec_ok, query_rows, spawn};

fn cells(s: &mut std::net::TcpStream, sql: &str) -> Vec<String> {
    (query_rows(s, sql).into_iter())
        .map(|r| {
            let r: Vec<String> = r
                .into_iter()
                .map(|c| c.unwrap_or_else(|| "NULL".into()))
                .collect();
            r.join(" ")
        })
        .collect()
}

fn warnings(s: &mut std::net::TcpStream) -> Vec<String> {
    (query_rows(s, "show warnings").into_iter())
        .map(|r| {
            format!(
                "{} {}",
                r[1].clone().unwrap_or_default(),
                r[2].clone().unwrap_or_default()
            )
        })
        .collect()
}

#[test]
fn a_string_casts_to_its_leading_number() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "sc");
    let cast = |v: &str| {
        format!(
            "select cast({v} as double), cast({v} as decimal(6,2)), cast({v} as signed), \
             cast({v} as float), cast({v} as unsigned)"
        )
    };
    for (v, want, warned) in [
        ("' 2 '", "2 2.00 2 2 2", &[][..]),
        (
            "'2.555x'",
            "2.555 2.56 2 2.555 2",
            &[
                "1292 Truncated incorrect DOUBLE value: '2.555x'",
                "1292 Truncated incorrect DECIMAL value: '2.555x'",
                "1292 Truncated incorrect INTEGER value: '2.555x'",
                "1292 Truncated incorrect DOUBLE value: '2.555x'",
                "1292 Truncated incorrect INTEGER value: '2.555x'",
            ][..],
        ),
        (
            "'1e3x'",
            "1000 1000.00 1 1000 1",
            &[
                "1292 Truncated incorrect DOUBLE value: '1e3x'",
                "1292 Truncated incorrect DECIMAL value: '1e3x'",
                "1292 Truncated incorrect INTEGER value: '1e3x'",
                "1292 Truncated incorrect DOUBLE value: '1e3x'",
                "1292 Truncated incorrect INTEGER value: '1e3x'",
            ][..],
        ),
        (
            "'.5'",
            "0.5 0.50 0 0.5 0",
            &[
                "1292 Truncated incorrect INTEGER value: '.5'",
                "1292 Truncated incorrect INTEGER value: '.5'",
            ][..],
        ),
        (
            "''",
            "0 0.00 0 0 0",
            &[
                "1292 Truncated incorrect DECIMAL value: ''",
                "1292 Truncated incorrect INTEGER value: ''",
                "1292 Truncated incorrect INTEGER value: ''",
            ][..],
        ),
        (
            "'-2.5'",
            "-2.5 -2.50 -2 -2.5 18446744073709551614",
            &[
                "1292 Truncated incorrect INTEGER value: '-2.5'",
                "1292 Truncated incorrect INTEGER value: '-2.5'",
                "1105 Cast to unsigned converted negative integer to its positive complement",
            ][..],
        ),
    ] {
        assert_eq!(cells(&mut s, &cast(v)), [want], "{v}");
        assert_eq!(warnings(&mut s), warned, "{v}");
    }
    assert_eq!(
        cells(
            &mut s,
            "select cast('2.5x' as real), cast('2.5x' as float8), cast('2.5x' as float4)"
        ),
        ["2.5 2.5 2.5"]
    );
    assert_eq!(
        warnings(&mut s),
        ["1292 Truncated incorrect DOUBLE value: '2.5x'"; 3]
    );
    exec_ok(&mut s, "create table t (v varchar(9))");
    exec_ok(&mut s, "insert into t values ('2.7x'), ('-1')");
    assert_eq!(
        cells(
            &mut s,
            "select cast(v as double), cast(v as signed), cast(v as unsigned) from t"
        ),
        ["2.7 2 2", "-1 -1 18446744073709551615"]
    );
}

#[test]
fn a_write_reads_a_cast_string_as_mysql_does() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "sw");
    exec_ok(&mut s, "create table n (d double)");
    for (e, warned) in [
        ("abs('2x')", "1292 Truncated incorrect DOUBLE value: '2x'"),
        (
            "cast('2x' as double)",
            "1292 Truncated incorrect DOUBLE value: '2x'",
        ),
        (
            "cast('2.7x' as signed)",
            "1292 Truncated incorrect INTEGER value: '2.7x'",
        ),
    ] {
        exec_ok(&mut s, &format!("insert ignore into n values ({e})"));
        assert_eq!(warnings(&mut s), [warned], "{e}");
        let (code, _, msg) = err_of(&mut s, &format!("insert into n values ({e})"));
        assert_eq!(
            (code, format!("1292 {msg}")),
            (1292, warned.to_string()),
            "{e}"
        );
    }
    assert_eq!(cells(&mut s, "select d from n order by d"), ["2", "2", "2"]);
}

#[test]
fn signed_text_cast_keeps_all_significant_digits() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "signed_text");
    assert_eq!(
        cells(
            &mut s,
            "select cast(-9223372036854775808 as signed),              cast('  -0009223372036854775808  ' as signed),              cast('	+0009223372036854775807	' as signed),              cast('000000000000000000000000000000000000000017' as signed)"
        ),
        ["-9223372036854775808 -9223372036854775808 9223372036854775807 17"]
    );
    assert_eq!(warnings(&mut s), Vec::<String>::new());

    exec_ok(
        &mut s,
        "create table t (text_value varchar(48), int_value bigint)",
    );
    exec_ok(
        &mut s,
        "insert into t values ('  -0009223372036854775808  ', '  -0009223372036854775808  ')",
    );
    assert_eq!(
        cells(
            &mut s,
            "select cast(text_value as signed), int_value from t"
        ),
        ["-9223372036854775808 -9223372036854775808"]
    );
    assert_eq!(warnings(&mut s), Vec::<String>::new());
}

#[test]
fn signed_text_cast_reports_truncation_before_complement() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "signed_warnings");
    assert_eq!(
        cells(
            &mut s,
            "select cast('-0009223372036854775808x' as signed),              cast('+0009223372036854775808y' as signed),              cast('18446744073709551616' as signed),              cast('-0009223372036854775809' as signed)"
        ),
        ["-9223372036854775808 -9223372036854775808 -1 -9223372036854775808"]
    );
    assert_eq!(
        warnings(&mut s),
        [
            "1292 Truncated incorrect INTEGER value: '-0009223372036854775808x'",
            "1292 Truncated incorrect INTEGER value: '+0009223372036854775808y'",
            "1105 Cast to signed converted positive out-of-range integer to its negative complement",
            "1292 Truncated incorrect INTEGER value: '18446744073709551616'",
            "1292 Truncated incorrect INTEGER value: '-0009223372036854775809'",
        ]
    );
}

#[test]
fn signed_text_cast_keeps_binary_parameter_precision() {
    use crate::e2e_mysqlwire_stmt::{
        build_execute_text, read_packet, read_prepare_ok, send_prepare, write_packet,
    };

    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "signed_bind");
    send_prepare(&mut s, "select cast(? as signed)");
    let (id, columns, params) = read_prepare_ok(&mut s);
    assert_eq!((columns, params), (1, 1));

    for (text, want, warning) in [
        ("  -0009223372036854775808  ", i64::MIN, None),
        ("+0009223372036854775807", i64::MAX, None),
        (
            "-0009223372036854775808x",
            i64::MIN,
            Some("1292 Truncated incorrect INTEGER value: '-0009223372036854775808x'"),
        ),
    ] {
        write_packet(&mut s, 0, &build_execute_text(id, text));
        assert_eq!(read_packet(&mut s).1, [1]);
        assert_eq!(read_packet(&mut s).1[0], 3);
        assert_eq!(read_packet(&mut s).1[0], 0xfe);
        let (_, row) = read_packet(&mut s);
        assert_eq!(&row[..2], &[0, 0]);
        assert_eq!(&row[2..], &want.to_le_bytes(), "{text}");
        assert_eq!(read_packet(&mut s).1[0], 0xfe);
        assert_eq!(
            warnings(&mut s),
            warning.into_iter().collect::<Vec<_>>(),
            "{text}"
        );
    }
}

#[test]
fn unsigned_text_cast_keeps_significant_digits_in_literals_and_columns() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "unsigned_text");
    let cases = [
        ("000000000000000000000000000000000000000017", "17"),
        (
            "\t  +00018446744073709551615\r\n\x0b\x0c\t ",
            "18446744073709551615",
        ),
    ];
    exec_ok(
        &mut s,
        "create table t (text_value varchar(64), int_value bigint unsigned)",
    );
    for (text, want) in cases {
        assert_eq!(
            cells(&mut s, &format!("select cast('{text}' as unsigned)")),
            [want]
        );
        assert_eq!(warnings(&mut s), Vec::<String>::new());
        exec_ok(
            &mut s,
            &format!("insert into t values ('{text}', '{text}')"),
        );
    }
    assert_eq!(
        cells(
            &mut s,
            "select text_value, cast(text_value as unsigned), int_value from t order by int_value"
        ),
        cases.map(|(text, want)| format!("{text} {want} {want}"))
    );
    assert_eq!(warnings(&mut s), Vec::<String>::new());
}

#[test]
fn unsigned_text_cast_reports_overflow_and_suffix_in_order() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "unsigned_warnings");
    let cases = [
        ("  -00000000000000000000000017xyz", "18446744073709551599"),
        ("1y", "1"),
        ("00018446744073709551616", "18446744073709551615"),
        ("-0009223372036854775809xyz", "9223372036854775808"),
        ("-18446744073709551616", "9223372036854775808"),
        ("\n+00000000000000000000000017", "0"),
        ("-00000000000000000000000000", "0"),
        ("-0009223372036854775808", "9223372036854775808"),
    ];
    let expressions = cases.map(|(text, _)| format!("cast('{text}' as unsigned)"));
    assert_eq!(
        cells(&mut s, &format!("select {}", expressions.join(", "))),
        [cases.map(|(_, want)| want).join(" ")]
    );
    let complement = "1105 Cast to unsigned converted negative integer to its positive complement";
    assert_eq!(
        warnings(&mut s),
        [
            "1292 Truncated incorrect INTEGER value: '  -00000000000000000000000017xyz'",
            complement,
            "1292 Truncated incorrect INTEGER value: '1y'",
            "1292 Truncated incorrect INTEGER value: '00018446744073709551616'",
            "1292 Truncated incorrect INTEGER value: '-0009223372036854775809xyz'",
            "1292 Truncated incorrect INTEGER value: '-18446744073709551616'",
            "1292 Truncated incorrect INTEGER value: '\n+00000000000000000000000017'",
            complement,
            complement,
        ]
    );
}

#[test]
fn unsigned_text_cast_preserves_padded_binary_integer_parameters() {
    use crate::e2e_mysqlwire_stmt::{
        build_execute_text, read_packet, read_prepare_ok, send_prepare, write_packet,
    };

    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "unsigned_bind");
    send_prepare(&mut s, "select cast(? as unsigned)");
    let (id, columns, params) = read_prepare_ok(&mut s);
    assert_eq!((columns, params), (1, 1));

    for (text, want) in [
        ("000000000000000000000000000000000000000017", 17_u64),
        ("\t-00000000000000000000000017\t", u64::MAX - 16),
        ("-0009223372036854775808", 1 << 63),
        ("-00000000000000000000000000", 0),
    ] {
        write_packet(&mut s, 0, &build_execute_text(id, text));
        assert_eq!(read_packet(&mut s).1, [1]);
        assert_eq!(read_packet(&mut s).1[0], 3);
        assert_eq!(read_packet(&mut s).1[0], 0xfe);
        let (_, row) = read_packet(&mut s);
        assert_eq!(&row[..2], &[0, 0]);
        assert_eq!(&row[2..], &want.to_le_bytes(), "{text}");
        assert_eq!(read_packet(&mut s).1[0], 0xfe);
        assert_eq!(warnings(&mut s), Vec::<String>::new(), "{text}");
    }
}
