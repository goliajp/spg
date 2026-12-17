//! 9.2.0 — MySQL's all-zero dates are stored values. SPG had no such value:
//! a mysqldump holding `'0000-00-00'` did not restore. Every MySQL answer
//! here was measured on MySQL 9.7.4; a PostgreSQL session, whose types hold
//! no such day, is refused with 22008 instead of being given a made-up one.

use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

/// A session without `NO_ZERO_DATE` over a zero row and a dated one.
fn my() -> Engine {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    run(&mut e, "SET sql_mode = ''");
    run(
        &mut e,
        "CREATE TABLE z (id int PRIMARY KEY, d date NOT NULL, dt datetime(3) NOT NULL, \
         dn date, s varchar(20))",
    );
    run(
        &mut e,
        "INSERT INTO z VALUES (1, '0000-00-00', '0000-00-00 00:00:00', NULL, '0000-00-00'), \
         (2, '2020-01-02', '2020-01-02 03:04:05', '2020-01-02', '2020-01-02')",
    );
    e
}

fn run(e: &mut Engine, sql: &str) {
    e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x}"));
}

/// The rows of `sql`, as the engine's text.
fn rows(e: &mut Engine, sql: &str) -> Vec<String> {
    let QueryResult::Rows { rows, columns } =
        e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x}"))
    else {
        panic!("{sql}: no rows");
    };
    rows.iter()
        .map(|r| {
            let cell = |(v, c): (&Value<'_>, &spg_storage::ColumnSchema)| match v {
                Value::Null => "NULL".to_string(),
                Value::Bool(b) => u8::from(*b).to_string(),
                v => spg_engine::eval::value_to_text_with_fsp(v, c.mysql_fsp),
            };
            let cells: Vec<_> = r.values.iter().zip(&columns).map(cell).collect();
            cells.join("|")
        })
        .collect()
}

fn check(e: &mut Engine, cases: &[(&str, &[&str])]) {
    for (sql, want) in cases {
        assert_eq!(rows(e, sql), *want, "{sql}");
    }
}

#[test]
fn a_zero_date_is_stored_and_keeps_its_place() {
    let mut e = my();
    run(
        &mut e,
        "INSERT INTO z VALUES (3, 0, false, 0.0, NULL), (4, '1000-01-01', '1000-01-01', NULL, NULL)",
    );
    check(
        &mut e,
        &[
            (
                "SELECT d, dt FROM z WHERE id = 3",
                &["0000-00-00|0000-00-00 00:00:00.000"],
            ),
            ("SELECT id FROM z ORDER BY d, id", &["1", "3", "4", "2"]),
            (
                "SELECT id FROM z ORDER BY dt DESC, id",
                &["2", "4", "1", "3"],
            ),
            (
                "SELECT d, count(*) FROM z GROUP BY d ORDER BY d",
                &["0000-00-00|2", "1000-01-01|1", "2020-01-02|1"],
            ),
            ("SELECT count(DISTINCT d), count(dn) FROM z", &["3|2"]),
            (
                "SELECT DISTINCT dt FROM z ORDER BY dt LIMIT 1",
                &["0000-00-00 00:00:00.000"],
            ),
            (
                "SELECT min(d), max(d), min(dt) FROM z",
                &["0000-00-00|2020-01-02|0000-00-00 00:00:00.000"],
            ),
            (
                "SELECT a.id, b.id FROM z a JOIN z b ON a.d = b.d WHERE a.id < b.id",
                &["1|3"],
            ),
            // a DATE's zero is a DATETIME's
            (
                "SELECT a.id, b.id FROM z a JOIN z b ON a.d = b.dt WHERE a.id <> b.id ORDER BY 1",
                &["1|3", "3|1"],
            ),
            (
                "SELECT d FROM z WHERE id = 1 UNION SELECT dn FROM z WHERE id = 3",
                &["0000-00-00"],
            ),
            (
                "SELECT id, rank() OVER (ORDER BY d) FROM z ORDER BY id",
                &["1|1", "2|4", "3|1", "4|3"],
            ),
        ],
    );
}

#[test]
fn it_compares_below_every_date_and_equals_its_text_and_zero() {
    let mut e = my();
    for (cond, ids) in [
        ("d = '0000-00-00'", "1"),
        ("dt = '0000-00-00 00:00:00'", "1"),
        ("d = 0", "1"),
        ("d = s", "1,2"),
        ("d < '1000-01-01'", "1"),
        ("d > '0000-00-00'", "2"),
        ("d IN ('0000-00-00', '2020-01-02')", "1,2"),
        ("d NOT IN ('2020-01-02')", "1"),
        ("dt BETWEEN '0000-00-00' AND '2020-01-01'", "1"),
        ("d <=> dt", "1"),
        ("'0000-00-00' <=> dt", "1"),
        ("CASE d WHEN '0000-00-00' THEN 1 ELSE 0 END", "1"),
        ("d LIKE '0000%'", "1"),
        ("d", "2"),
        ("NOT d", "1"),
    ] {
        let sql = format!("SELECT group_concat(id ORDER BY id) FROM z WHERE {cond}");
        assert_eq!(rows(&mut e, &sql), [ids], "{cond}");
    }
    check(
        &mut e,
        &[(
            "SELECT coalesce(dn, d), ifnull(dn, d), nullif(d, dt), greatest(d, dt), \
             least(d, '2020-01-01'), CASE d WHEN '0000-00-00' THEN 'z' ELSE 'n' END, \
             if(d, 1, 0) FROM z WHERE id = 1",
            &["0000-00-00|0000-00-00|NULL|0000-00-00 00:00:00.000|0000-00-00|z|0"],
        )],
    );
}

#[test]
fn its_parts_are_zero_and_no_day_is_counted_from_it() {
    let mut e = my();
    check(
        &mut e,
        &[
            (
                "SELECT year(d), month(d), day(d), quarter(d), hour(dt), minute(dt), second(dt), \
                 microsecond(dt), extract(year_month FROM d), extract(week FROM d) \
                 FROM z WHERE id = 1",
                &["0|0|0|0|0|0|0|0|0|613566757"],
            ),
            (
                "SELECT d + 0, d + 1, d * 2, abs(d), unix_timestamp(d), time_to_sec(dt) \
                 FROM z WHERE id = 1",
                &["0|1|0|0|0|0"],
            ),
            (
                "SELECT dayofweek(d), weekday(d), dayofyear(d), week(d), to_days(d), \
                 to_seconds(d), dayname(d), monthname(d), datediff(d, d), last_day(d), \
                 d + INTERVAL 1 DAY, date_sub(dt, INTERVAL 1 MONTH), \
                 timestampdiff(DAY, d, '2020-01-01'), addtime(dt, '01:00:00'), \
                 convert_tz(dt, '+00:00', '+01:00') FROM z WHERE id = 1",
                &["NULL|NULL|NULL|NULL|NULL|NULL|NULL|NULL|NULL|NULL|NULL|NULL|NULL|NULL|NULL"],
            ),
            (
                "SELECT date_format(d, '%Y-%m-%d %H:%i:%s.%f %c %e %D %y %j %p %h %k %T %r %U %v %x'), \
                 date_format(d, '%W'), time_format(dt, '%H:%i') FROM z WHERE id = 1",
                &[
                    "0000-00-00 00:00:00.000000 0 0 0th 00 000 AM 12 0 00:00:00 12:00:00 AM \
                   613566757 01 0001|NULL|00:00",
                ],
            ),
            (
                "SELECT cast(d AS date), cast(d AS datetime), cast(dt AS time), cast(d AS signed), \
                 cast(d AS char), date(dt), concat(d, '/'), hex(d), length(d), json_array(d, dt) \
                 FROM z WHERE id = 1",
                &[
                    "0000-00-00|0000-00-00 00:00:00|00:00:00|0|0000-00-00|0000-00-00|0000-00-00/|\
                   303030302D30302D3030|10|[\"0000-00-00\", \"0000-00-00 00:00:00.000000\"]",
                ],
            ),
            ("SELECT max(d + 0), count(d) FROM z WHERE id = 1", &["0|1"]),
        ],
    );
}

#[test]
fn is_null_finds_the_zero_dates_of_a_not_null_column_in_where_alone() {
    let mut e = my();
    run(
        &mut e,
        "CREATE TABLE ts (id int PRIMARY KEY, t timestamp NOT NULL)",
    );
    run(&mut e, "INSERT INTO ts VALUES (1, '0000-00-00 00:00:00')");
    check(
        &mut e,
        &[
            ("SELECT id, d IS NULL FROM z WHERE d IS NULL", &["1|0"]),
            ("SELECT id FROM z WHERE id > 0 AND isnull(dt)", &["1"]),
            ("SELECT id FROM z q WHERE q.d IS NULL", &["1"]),
            ("SELECT id FROM z WHERE d IS NULL OR id = 2", &["2"]),
            ("SELECT count(*) FROM z WHERE NOT (d IS NULL)", &["2"]),
            ("SELECT count(*) FROM z WHERE d IS NOT NULL", &["2"]),
            ("SELECT count(*) FROM ts WHERE t IS NULL", &["0"]),
            (
                "SELECT count(*) FROM (SELECT * FROM z) q WHERE d IS NULL",
                &["0"],
            ),
            (
                "SELECT z.id FROM z LEFT JOIN z y ON y.id = z.id + 100 WHERE y.d IS NULL ORDER BY 1",
                &["1", "2"],
            ),
            (
                "SELECT count(*) FROM z a, z b WHERE a.d IS NULL AND b.dt IS NULL",
                &["1"],
            ),
        ],
    );
    run(&mut e, "DELETE FROM z WHERE d IS NULL");
    check(&mut e, &[("SELECT id FROM z", &["2"])]);
}

#[test]
fn no_zero_date_refuses_a_literal_and_keeps_a_stored_value() {
    let mut e = my();
    run(&mut e, "SET sql_mode = 'STRICT_TRANS_TABLES,NO_ZERO_DATE'");
    let refused = |e: &mut Engine, sql: &str| e.execute(sql).unwrap_err().to_string();
    let got = refused(
        &mut e,
        "INSERT INTO z VALUES (9, '0000-00-00', '2020-01-01', NULL, NULL)",
    );
    assert!(
        got.contains("Incorrect date value: '0000-00-00' for column 'd' at row 1"),
        "{got}"
    );
    let got = refused(&mut e, "SELECT id FROM z WHERE d = '0000-00-00'");
    assert!(got.contains("Incorrect DATE value: '0000-00-00'"), "{got}");
    run(&mut e, "CREATE TABLE c (id int, d date, dt datetime)");
    run(&mut e, "INSERT INTO c SELECT id, d, dt FROM z WHERE id = 1");
    run(&mut e, "CREATE TABLE a AS SELECT id, d, dt FROM z");
    check(
        &mut e,
        &[
            ("SELECT d, dt FROM c", &["0000-00-00|0000-00-00 00:00:00"]),
            (
                "SELECT d, dt FROM a WHERE id = 1",
                &["0000-00-00|0000-00-00 00:00:00.000"],
            ),
            (
                "SELECT cast(d AS date), date(dt), d = 0, year(d) FROM z WHERE id = 1",
                &["NULL|NULL|1|0"],
            ),
            (
                "SELECT d FROM z WHERE id = 1 UNION ALL SELECT d FROM c",
                &["0000-00-00", "0000-00-00"],
            ),
        ],
    );
    // without a strict mode the same literal is stored, warned of
    run(&mut e, "SET sql_mode = 'NO_ZERO_DATE'");
    run(
        &mut e,
        "INSERT INTO z VALUES (9, '0000-00-00', 0, NULL, NULL)",
    );
    let warned: Vec<_> = e.mysql_warnings().iter().map(|w| w.code).collect();
    assert_eq!(warned, [1264, 1264]);
    check(
        &mut e,
        &[(
            "SELECT d, dt FROM z WHERE id = 9",
            &["0000-00-00|0000-00-00 00:00:00.000"],
        )],
    );
}

#[test]
fn a_bound_value_a_default_and_a_view_keep_it() {
    let mut e = my();
    let stmt = e
        .prepare("INSERT INTO z VALUES ($1, $2, $3, $2, NULL)")
        .unwrap();
    e.execute_prepared(
        stmt,
        &[Value::Int(5), Value::ZeroDate, Value::ZeroTimestamp],
    )
    .unwrap();
    run(
        &mut e,
        "CREATE TABLE f (id int, d date NOT NULL DEFAULT '0000-00-00')",
    );
    run(
        &mut e,
        "CREATE VIEW v AS SELECT id FROM z WHERE d = '0000-00-00'",
    );
    run(&mut e, "SET sql_mode = DEFAULT");
    run(&mut e, "INSERT INTO f (id) VALUES (1)");
    check(
        &mut e,
        &[
            (
                "SELECT d, dt, dn FROM z WHERE id = 5",
                &["0000-00-00|0000-00-00 00:00:00.000|0000-00-00"],
            ),
            ("SELECT d FROM f", &["0000-00-00"]),
            (
                "SELECT (SELECT d FROM z WHERE id = 1), (SELECT dt FROM z WHERE id = 1)",
                &["0000-00-00|0000-00-00 00:00:00.000"],
            ),
        ],
    );
    let shown = rows(&mut e, "SHOW CREATE TABLE f").concat();
    assert!(shown.contains("DEFAULT '0000-00-00'"), "{shown}");
}

#[test]
fn a_date_compares_with_a_number_by_its_digits() {
    let mut e = my();
    run(
        &mut e,
        "CREATE TABLE n (id int, d date, dt datetime, KEY (d), KEY (dt))",
    );
    run(
        &mut e,
        "INSERT INTO n VALUES (1, '2020-01-02', '2020-01-02 03:04:05'), (2, '1970-01-03', NULL)",
    );
    for (cond, ids) in [
        ("d = 20200102", "1"),
        // an index holds days: 2 is none of them
        ("d = 2", "NULL"),
        ("d > 19700103", "1"),
        ("d IN (19700103, 5)", "2"),
        ("dt = 20200102030405", "1"),
        ("dt < 20200102030405.5", "1"),
        ("19700103 = d", "2"),
    ] {
        let sql = format!("SELECT group_concat(id ORDER BY id) FROM n WHERE {cond}");
        assert_eq!(rows(&mut e, &sql), [ids], "{cond}");
    }
    check(
        &mut e,
        &[
            (
                "SELECT count(*) FROM n JOIN (SELECT 20200102 AS k) q ON n.d = q.k",
                &["1"],
            ),
            (
                "SELECT cast(d AS signed), cast(dt AS unsigned) FROM n WHERE id = 1",
                &["20200102|20200102030405"],
            ),
        ],
    );
}

#[test]
fn an_interval_frame_and_a_partition_hold_it() {
    let mut e = my();
    check(
        &mut e,
        &[(
            "SELECT id, count(*) OVER (ORDER BY d RANGE BETWEEN UNBOUNDED PRECEDING AND \
             INTERVAL 1 DAY FOLLOWING) FROM z ORDER BY id",
            &["1|1", "2|2"],
        )],
    );
    e.set_mysql_dialect(false);
    run(&mut e, "CREATE TABLE h (d date) PARTITION BY HASH (d)");
    run(
        &mut e,
        "CREATE TABLE h0 PARTITION OF h FOR VALUES WITH (MODULUS 1, REMAINDER 0)",
    );
    run(&mut e, "CREATE TABLE r (d date) PARTITION BY RANGE (d)");
    run(
        &mut e,
        "CREATE TABLE r0 PARTITION OF r FOR VALUES FROM (MINVALUE) TO ('2000-01-01')",
    );
    e.set_mysql_dialect(true);
    run(&mut e, "INSERT INTO h SELECT d FROM z WHERE id = 1");
    run(&mut e, "INSERT INTO r SELECT d FROM z WHERE id = 1");
    check(
        &mut e,
        &[
            ("SELECT d FROM h", &["0000-00-00"]),
            ("SELECT d FROM r0", &["0000-00-00"]),
        ],
    );
}

#[test]
fn statistics_and_plans_read_it() {
    let mut e = my();
    for n in 10..200 {
        let d = if n % 3 == 0 {
            "0000-00-00"
        } else {
            "2021-01-01"
        };
        run(
            &mut e,
            &format!("INSERT INTO z VALUES ({n}, '{d}', '{d}', '{d}', NULL)"),
        );
    }
    run(&mut e, "ANALYZE TABLE z");
    check(
        &mut e,
        &[
            ("SELECT count(*) FROM z WHERE dn < '2021-01-01'", &["64"]),
            ("SELECT count(*) FROM z WHERE d <= '0000-00-00'", &["64"]),
        ],
    );
    run(
        &mut e,
        "EXPLAIN ANALYZE SELECT * FROM z WHERE d > '0000-00-00' ORDER BY d",
    );
}

#[test]
fn postgresql_refuses_to_read_it() {
    let mut e = my();
    e.set_mysql_dialect(false);
    let state = |e: &mut Engine, sql: &str| {
        let err = e.execute(sql).expect_err(sql);
        let (code, text) = spg_engine::sqlstate::error_to_wire(&err);
        (code.into_owned(), text)
    };
    for sql in [
        "SELECT d::text FROM z",
        "SELECT d::timestamp FROM z",
        "SELECT d + 1 FROM z",
        "SELECT d || 'x' FROM z",
        "SELECT extract(year FROM d) FROM z",
        "SELECT date_trunc('day', d) FROM z",
        "SELECT to_char(d, 'YYYY') FROM z",
        "SELECT row_to_json(z) FROM z",
        "SELECT ARRAY[d, '2020-01-02'::date] FROM z",
        "SELECT ARRAY[d] FROM z",
        "SELECT array_agg(d) FROM z",
        "SELECT id, array_agg(d ORDER BY id) FROM z GROUP BY id",
        "SELECT json_agg(d) FROM z",
        "SELECT jsonb_object_agg(id, d) FROM z",
        "SELECT json_agg(z) FROM z",
    ] {
        let (code, text) = state(&mut e, sql);
        assert_eq!(code, "22008", "{sql}: {text}");
        assert!(
            text.contains("MySQL zero date '0000-00-00' cannot be represented as date"),
            "{sql}: {text}"
        );
    }
    let (code, text) = state(&mut e, "SELECT dt - interval '1 day' FROM z");
    assert_eq!(code, "22008", "{text}");
    assert!(
        text.contains(
            "MySQL zero datetime '0000-00-00 00:00:00' cannot be represented as timestamp \
             without time zone"
        ),
        "{text}"
    );
    check(
        &mut e,
        &[
            ("SELECT id FROM z WHERE d < '2020-01-01'", &["1"]),
            ("SELECT id FROM z ORDER BY d", &["1", "2"]),
        ],
    );
}

#[test]
fn the_error_names_the_column_and_its_type() {
    use spg_storage::DataType;
    let said = |v, ty, c| {
        spg_engine::zero_dates::unrepresentable(&v, ty, c)
            .unwrap()
            .to_string()
    };
    assert!(
        said(Value::ZeroDate, None, Some("d")).ends_with(
            "MySQL zero date '0000-00-00' in column \"d\" cannot be represented as date"
        )
    );
    assert!(
        said(Value::ZeroTimestamp, Some(DataType::Timestamptz), Some("t")).ends_with(
            "MySQL zero datetime '0000-00-00 00:00:00' in column \"t\" cannot be represented as \
             timestamp with time zone"
        )
    );
    assert!(spg_engine::zero_dates::unrepresentable(&Value::Date(0), None, None).is_none());
}
