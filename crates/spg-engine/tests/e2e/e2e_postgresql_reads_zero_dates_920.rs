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
