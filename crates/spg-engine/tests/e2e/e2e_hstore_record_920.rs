//! 9.2.0 — hstore and records, against PostgreSQL 18 with the extension:
//! `hstore(record)` read a row as an array and refused it, and
//! `populate_record` and `#=` did not exist.

use spg_engine::{Engine, QueryResult};

fn rows(e: &mut Engine, sql: &str) -> Vec<String> {
    let QueryResult::Rows { rows, .. } =
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"))
    else {
        panic!("no rows for {sql}");
    };
    rows.into_iter()
        .map(|r| {
            let cell = |v: &spg_storage::Value| match v {
                v if v.is_null() => String::new(),
                spg_storage::Value::Bool(b) => String::from(if *b { "t" } else { "f" }),
                v => spg_engine::eval::value_to_text(v),
            };
            r.values.iter().map(cell).collect::<Vec<_>>().join("|")
        })
        .collect()
}

fn seeded() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE EXTENSION hstore",
        "CREATE TABLE t (id int, name text, score numeric, flag bool)",
        "INSERT INTO t VALUES (1, 'a', 1.5, true), (2, NULL, NULL, false)",
        "CREATE TYPE pair AS (a int, b text)",
    ] {
        e.execute(sql).unwrap();
    }
    e
}

#[test]
fn a_record_reads_as_an_hstore_of_its_fields() {
    let mut e = seeded();
    let cases: &[(&str, &[&str])] = &[
        (
            "SELECT hstore(t) FROM t ORDER BY id",
            &[
                r#""id"=>"1", "flag"=>"t", "name"=>"a", "score"=>"1.5""#,
                r#""id"=>"2", "flag"=>"f", "name"=>NULL, "score"=>NULL"#,
            ],
        ),
        (
            "SELECT hstore(ROW(1, 'x')::pair)",
            &[r#""a"=>"1", "b"=>"x""#],
        ),
        (
            "SELECT hstore(t.*) -> 'name' FROM t ORDER BY id",
            &["a", ""],
        ),
        (
            "SELECT hstore(NULL::t)",
            &[r#""id"=>NULL, "flag"=>NULL, "name"=>NULL, "score"=>NULL"#],
        ),
        ("SELECT pg_typeof(hstore(t)) FROM t LIMIT 1", &["hstore"]),
        ("SELECT hstore(NULL::pair)", &[r#""a"=>NULL, "b"=>NULL"#]),
    ];
    for (sql, want) in cases {
        assert_eq!(rows(&mut e, sql), *want, "{sql}");
    }
}

#[test]
fn populate_record_fills_the_fields_an_hstore_names() {
    let mut e = seeded();
    let cases: &[(&str, &[&str])] = &[
        (
            "SELECT populate_record(NULL::t, 'id=>7, name=>z, score=>2.25, flag=>f'::hstore)",
            &["(7,z,2.25,f)"],
        ),
        (
            "SELECT (populate_record(NULL::t, 'id=>7, name=>z'::hstore)).*",
            &["7|z||"],
        ),
        (
            "SELECT populate_record(t, 'name=>new'::hstore) FROM t ORDER BY id",
            &["(1,new,1.5,t)", "(2,new,,f)"],
        ),
        (
            "SELECT populate_record(ROW(1, 'x')::pair, 'b=>y'::hstore)",
            &["(1,y)"],
        ),
        // a key set to NULL clears the field; a key not there keeps it
        (
            "SELECT populate_record(t, 'name=>NULL'::hstore) FROM t WHERE id = 1",
            &["(1,,1.5,t)"],
        ),
        (
            "SELECT populate_record(NULL::t, 'nosuch=>1'::hstore)",
            &["(,,,)"],
        ),
        (
            "SELECT populate_record(t, NULL::hstore) FROM t ORDER BY id",
            &["(1,a,1.5,t)", "(2,,,f)"],
        ),
        (
            "SELECT * FROM populate_record(NULL::t, 'id=>3, flag=>t'::hstore)",
            &["3|||t"],
        ),
        (
            "SELECT t #= 'score=>9'::hstore FROM t ORDER BY id",
            &["(1,a,9,t)", "(2,,9,f)"],
        ),
        (
            "SELECT (t #= 'name=>q'::hstore).name FROM t ORDER BY id",
            &["q", "q"],
        ),
        // a NULL field's type is still the table's
        (
            "SELECT pg_typeof((t #= 'score=>9'::hstore).score) FROM t WHERE id = 2",
            &["numeric"],
        ),
        (
            "SELECT populate_record(NULL::pair, 'a=>1'::hstore)",
            &["(1,)"],
        ),
        (
            "SELECT pg_typeof((populate_record(NULL::pair, 'a=>1'::hstore)).a)",
            &["integer"],
        ),
        // a row the FROM names by an alias types its NULL fields too
        (
            "SELECT pg_typeof((x #= 'score=>9'::hstore).score) FROM t AS x WHERE id = 2",
            &["numeric"],
        ),
        (
            "SELECT pg_typeof((x #= 'score=>9'::hstore).score) \
             FROM t AS x, (SELECT 1 AS one) y WHERE id = 2",
            &["numeric"],
        ),
    ];
    for (sql, want) in cases {
        assert_eq!(rows(&mut e, sql), *want, "{sql}");
    }
    let err = e
        .execute("SELECT populate_record(NULL::t, 'id=>notanint'::hstore)")
        .unwrap_err()
        .to_string();
    assert!(
        err.contains(r#"invalid input syntax for type integer: "notanint""#),
        "{err}"
    );
}

/// Without the extension neither function exists, as PostgreSQL says.
#[test]
fn without_hstore_installed_the_record_functions_do_not_exist() {
    let mut e = Engine::new();
    e.execute("CREATE TYPE pair AS (a int, b text)").unwrap();
    for (sql, want) in [
        (
            "SELECT hstore(ROW(1, 'x')::pair)",
            "function hstore(pair) does not exist",
        ),
        (
            "SELECT populate_record(NULL::pair, NULL)",
            "function populate_record(pair, unknown) does not exist",
        ),
    ] {
        let err = e.execute(sql).unwrap_err().to_string();
        assert!(err.contains(want), "{sql}: {err}");
    }
}
