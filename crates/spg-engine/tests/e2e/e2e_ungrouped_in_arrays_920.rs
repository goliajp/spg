//! A column that is not grouped is refused inside an ARRAY constructor, a
//! subscript or slice, a COLLATE, `= ANY` and EXTRACT as anywhere else, in
//! PostgreSQL's words; a grouped one, or one under an aggregate, is not.
//! SPG reported the first kinds as a missing column. Every expected value
//! is PostgreSQL 18.6's.

use spg_engine::{Engine, QueryResult};

fn rows(e: &mut Engine, sql: &str) -> Vec<String> {
    match e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}")) {
        QueryResult::Rows { rows, .. } => rows
            .iter()
            .map(|r| {
                (r.values.iter())
                    .map(spg_engine::eval::value_to_text)
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect(),
        other => panic!("{sql}: {other:?}"),
    }
}

#[test]
fn an_ungrouped_column_is_refused_inside_arrays_too() {
    let mut e = Engine::new();
    for sql in [
        "create table g (a int, b int, c text, d int[], t timestamp)",
        "insert into g values (1, 2, 'x', '{5,6}', '2024-01-01')",
    ] {
        e.execute(sql).unwrap();
    }
    for (sql, col) in [
        ("select a, array[b] from g group by a", "g.b"),
        ("select a, array[b, a] from g group by a", "g.b"),
        ("select a, d[1] from g group by a", "g.d"),
        ("select a, d[1:1] from g group by a", "g.d"),
        ("select a, c collate \"C\" from g group by a", "g.c"),
        ("select a, b = any(d) from g group by a", "g.b"),
        ("select a, extract(year from t) from g group by a", "g.t"),
    ] {
        let err = e.execute(sql).map(|_| ()).unwrap_err();
        let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
        assert_eq!(code, "42803", "{sql}");
        // the engine's text carries its internal prefix; the wire strips it
        assert!(
            msg.ends_with(&format!(
                "column \"{col}\" must appear in the GROUP BY clause or be used in an aggregate \
                 function"
            )),
            "{sql}: {msg}"
        );
    }
    for (sql, want) in [
        ("select a, array[a] from g group by a", "1|{1}"),
        ("select d[1], count(*) from g group by d[1]", "5|1"),
        (
            "select a, array[max(b)], d[1] from g group by a, d",
            "1|{2}|5",
        ),
        ("select c collate \"C\", count(*) from g group by c", "x|1"),
        ("select array[a, b] from g group by a, b", "{1,2}"),
    ] {
        assert_eq!(rows(&mut e, sql), [want], "{sql}");
    }
}
