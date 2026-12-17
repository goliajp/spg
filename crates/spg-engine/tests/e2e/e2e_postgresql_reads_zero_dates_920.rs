//! A PostgreSQL session over a MySQL zero date: it filters and sorts by it,
//! and an expression that reads it is an error naming the value.

use spg_engine::Engine;
use spg_storage::Value;

use super::e2e_mysql_zero_dates_920::{check, my};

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
        "SELECT z::text FROM z",
        "SELECT '' || z FROM z",
        "SELECT z || '' FROM z",
        "SELECT md5(z::text) FROM z",
        "SELECT concat(z) FROM z",
        "SELECT (array_agg(z))::text FROM z",
    ] {
        let (code, text) = state(&mut e, sql);
        assert_eq!(code, "22008", "{sql}: {text}");
        assert!(
            text.contains("MySQL zero date '0000-00-00' cannot be represented as date"),
            "{sql}: {text}"
        );
    }
    for sql in [
        "SELECT dt - interval '1 day' FROM z",
        "SELECT dt AT TIME ZONE 'UTC' FROM z",
        "SELECT extract(epoch FROM dt) FROM z",
        "SELECT age(dt) FROM z",
        "SELECT dt::date FROM z",
    ] {
        let (code, text) = state(&mut e, sql);
        assert_eq!(code, "22008", "{sql}: {text}");
        assert!(
            text.contains(
                "MySQL zero datetime '0000-00-00 00:00:00' cannot be represented as timestamp \
                 without time zone"
            ),
            "{sql}: {text}"
        );
    }
    check(
        &mut e,
        &[
            ("SELECT id FROM z WHERE d < '2020-01-01'", &["1"]),
            ("SELECT id FROM z ORDER BY d", &["1", "2"]),
        ],
    );
}

#[test]
fn a_message_shows_no_zero_date() {
    let mut e = my();
    e.set_mysql_dialect(false);
    let told = |e: &mut Engine, how: &str| {
        e.execute(&format!(
            "DO $$ DECLARE r record; BEGIN SELECT id, d INTO r FROM z WHERE id = 1; {how}; END $$"
        ))
        .map(|_| ())
        .map_err(|e| spg_engine::sqlstate::error_to_wire(&e).0.into_owned())
    };
    assert_eq!(told(&mut e, "RAISE NOTICE '%', r.id"), Ok(()));
    for how in [
        "RAISE NOTICE '%', r.d",
        "RAISE NOTICE '%', r",
        "RAISE NOTICE 'x' USING DETAIL = r.d",
        "ASSERT false, r.d",
    ] {
        assert_eq!(told(&mut e, how), Err("22008".into()), "{how}");
    }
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

/// COPY is PostgreSQL's whatever dialect runs it.
#[test]
fn a_copy_of_a_mysql_session_refuses_it() {
    let mut e = my();
    for copy in ["z (id, d)", "(SELECT id, d FROM z)"] {
        let sql = format!("COPY {copy} TO STDOUT");
        let err = e.execute(&sql).expect_err(&sql);
        let (code, text) = spg_engine::sqlstate::error_to_wire(&err);
        assert_eq!(code, "22008", "{sql}: {text}");
        assert!(text.contains("in column \"d\""), "{sql}: {text}");
    }
}

/// A host that sends rows to a PostgreSQL client refuses their zero dates
/// itself, so the engine leaves a read's rows to it; a write's rows and an
/// embedded session's are still refused here.
#[test]
fn only_a_read_for_a_postgresql_client_is_left_to_its_host() {
    let code = |r: Result<spg_engine::QueryResult, spg_engine::EngineError>| match r {
        Ok(spg_engine::QueryResult::Rows { rows, .. }) => format!("{} rows", rows.len()),
        Ok(other) => format!("{other:?}"),
        Err(e) => spg_engine::sqlstate::error_to_wire(&e).0.into_owned(),
    };
    for item in [
        "CASE WHEN id = 1 THEN z ELSE 'none' END",
        "CASE WHEN id = 1 THEN z ELSE 1 END",
    ] {
        let sql = format!("SELECT {item} FROM z ORDER BY id");
        let mut embedded = my();
        embedded.set_mysql_dialect(false);
        let mut host = my();
        host.set_mysql_dialect(false);
        host.set_postgresql_client();
        let answers = [
            code(host.execute_readonly(&sql)),
            code(host.execute(&sql)),
            code(embedded.execute_readonly(&sql)),
            code(embedded.execute(&sql)),
        ];
        assert_eq!(answers, ["2 rows", "22008", "22008", "22008"], "{sql}");
    }
}
