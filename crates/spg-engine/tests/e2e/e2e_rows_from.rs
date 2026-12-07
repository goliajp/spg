//! ROWS FROM ( srf(), srf() ) — SQL-standard explicit
//! parallel-zip syntax over the multi-arg unnest channel.

use spg_engine::{Engine, QueryResult};

fn rows(e: &mut Engine, sql: &str) -> Vec<Vec<spg_storage::Value<'static>>> {
    let r = e
        .execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
    let QueryResult::Rows { rows, .. } = r else {
        panic!("expected Rows");
    };
    rows.iter().map(|row| row.values.clone()).collect()
}

fn as_i64(v: &spg_storage::Value<'_>) -> i64 {
    match v {
        spg_storage::Value::Int(n) => i64::from(*n),
        spg_storage::Value::BigInt(n) => *n,
        other => panic!("expected integer, got {other:?}"),
    }
}

fn text(v: &spg_storage::Value<'_>) -> String {
    match v {
        spg_storage::Value::Text(s) => s.to_string(),
        other => panic!("expected text, got {other:?}"),
    }
}

#[test]
fn zips_two_unnests() {
    let mut e = Engine::new();
    let got = rows(
        &mut e,
        "SELECT * FROM ROWS FROM (unnest(ARRAY[1, 2, 3]), \
         unnest(ARRAY['a','b'])) AS t(n, s)",
    );
    assert_eq!(got.len(), 3);
    assert_eq!(as_i64(&got[0][0]), 1);
    assert_eq!(text(&got[0][1]), "a");
    assert!(matches!(&got[2][1], spg_storage::Value::Null));
}

#[test]
fn mixes_srf_families_with_ordinality() {
    let mut e = Engine::new();
    // string_to_table rides its scalar array form inside ROWS FROM.
    let got = rows(
        &mut e,
        "SELECT s, k, ordinality FROM ROWS FROM (\
         string_to_table('x,y', ','), \
         jsonb_object_keys('{\"a\":1}')) WITH ORDINALITY AS t(s, k)",
    );
    assert_eq!(got.len(), 2);
    assert_eq!(text(&got[0][0]), "x");
    assert_eq!(text(&got[0][1]), "a");
    assert_eq!(as_i64(&got[1][2]), 2);
    assert!(matches!(&got[1][1], spg_storage::Value::Null));
}

#[test]
fn single_entry_and_srfs_without_an_array_form() {
    let mut e = Engine::new();
    // Single entry rides the plain unnest channel.
    let got = rows(&mut e, "SELECT * FROM ROWS FROM (unnest(ARRAY[7])) AS t(v)");
    assert_eq!(got.len(), 1);
    assert_eq!(as_i64(&got[0][0]), 7);
    // v7.39 (read01 round 74) — generate_series has no scalar array form, so it
    // used to be an honest error here. It now rides the generic rows_from
    // channel, which RUNS each function and zips the rows themselves — so it
    // works, and so does a user set-returning function (see
    // e2e_rows_from_round74).
    let got = rows(
        &mut e,
        "SELECT * FROM ROWS FROM (generate_series(1, 3)) AS t(v)",
    );
    assert_eq!(got.len(), 3);
    assert_eq!(as_i64(&got[2][0]), 3);
}

#[test]
fn single_string_to_table_view_keeps_the_written_call() {
    let mut e = Engine::new();
    e.execute(
        "CREATE VIEW split_words AS SELECT txt.* \
         FROM ROWS FROM (string_to_table('a,b', ',')) AS txt",
    )
    .unwrap();
    let def = rows(&mut e, "SELECT pg_get_viewdef('split_words'::regclass)");
    assert_eq!(
        text(&def[0][0]),
        " SELECT txt\n   FROM string_to_table('a,b'::text, ','::text) txt(txt);"
    );
    let got = rows(&mut e, "SELECT txt FROM split_words ORDER BY txt");
    assert_eq!(got.len(), 2);
    assert_eq!(text(&got[0][0]), "a");
    assert_eq!(text(&got[1][0]), "b");
}

#[test]
fn single_string_to_table_view_keeps_the_null_marker_and_column_alias() {
    let mut e = Engine::new();
    e.execute(
        "CREATE VIEW split_words AS SELECT * \
         FROM ROWS FROM (string_to_table('a,-', ',', '-')) AS s(word)",
    )
    .unwrap();
    let def = rows(&mut e, "SELECT pg_get_viewdef('split_words'::regclass)");
    assert_eq!(
        text(&def[0][0]),
        " SELECT word\n   FROM string_to_table('a,-'::text, ','::text, '-'::text) s(word);"
    );
    let got = rows(
        &mut e,
        "SELECT word FROM split_words ORDER BY word NULLS LAST",
    );
    assert_eq!(got.len(), 2);
    assert_eq!(text(&got[0][0]), "a");
    assert_eq!(got[1][0], spg_storage::Value::Null);
}

#[test]
fn explicit_unnest_of_string_to_array_is_preserved_in_a_view() {
    let mut e = Engine::new();
    e.execute(
        "CREATE VIEW split_words AS SELECT * FROM unnest(string_to_array('a,b', ',')) AS txt",
    )
    .unwrap();
    let def = rows(&mut e, "SELECT pg_get_viewdef('split_words'::regclass)");
    assert_eq!(
        text(&def[0][0]),
        " SELECT txt\n   FROM unnest(string_to_array('a,b'::text, ','::text)) txt(txt);"
    );
}
