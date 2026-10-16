//! 9.2.0 — hstore's operators and functions, against PostgreSQL 18 with
//! the extension: before, an hstore answered `->`, `?`, `@>` as JSON and
//! refused, had no `=`, could not be sorted, and none of the functions
//! existed.

use spg_engine::{Engine, QueryResult};

fn rows(e: &mut Engine, sql: &str) -> Vec<String> {
    let QueryResult::Rows { rows, .. } =
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"))
    else {
        panic!("no rows for {sql}");
    };
    rows.into_iter()
        .map(|r| {
            r.values
                .iter()
                .map(|v| match v {
                    v if v.is_null() => String::new(),
                    // as the wire prints a boolean
                    spg_storage::Value::Bool(b) => String::from(if *b { "t" } else { "f" }),
                    v => spg_engine::eval::value_to_text(v),
                })
                .collect::<Vec<_>>()
                .join("|")
        })
        .collect()
}

fn seeded() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE EXTENSION hstore",
        "CREATE TABLE h (id int, x hstore)",
        "INSERT INTO h VALUES (1, 'a=>1, b=>2, c=>NULL'), (2, 'b=>3, d=>4'), (3, NULL)",
    ] {
        e.execute(sql).unwrap();
    }
    e
}

#[test]
fn the_operators_answer_as_postgres_does() {
    let mut e = seeded();
    let cases: &[(&str, &[&str])] = &[
        (
            "SELECT id, x -> 'a', x -> 'c', x -> 'z' FROM h ORDER BY id",
            &["1|1||", "2|||", "3|||"],
        ),
        (
            "SELECT id, x -> ARRAY['a','b','z'] FROM h ORDER BY id",
            &["1|{1,2,NULL}", "2|{NULL,3,NULL}", "3|"],
        ),
        (
            "SELECT id, x ? 'b', x ?& ARRAY['a','b'], x ?| ARRAY['z','d'] FROM h ORDER BY id",
            &["1|t|t|f", "2|t|f|t", "3|||"],
        ),
        (
            "SELECT id, x @> 'b=>2', x <@ 'a=>1, b=>2, c=>NULL, e=>5' FROM h ORDER BY id",
            &["1|t|t", "2|f|f", "3||"],
        ),
        (
            "SELECT id, x || hstore('z', 'y') FROM h ORDER BY id",
            &[
                r#"1|"a"=>"1", "b"=>"2", "c"=>NULL, "z"=>"y""#,
                r#"2|"b"=>"3", "d"=>"4", "z"=>"y""#,
                "3|",
            ],
        ),
        (
            "SELECT 'a=>1'::hstore = 'a=>1'::hstore, 'a=>1'::hstore <> 'a=>2'::hstore, \
             'a=>1, b=>2'::hstore = 'b=>2, a=>1'::hstore",
            &["t|t|t"],
        ),
        ("SELECT count(*), count(DISTINCT x) FROM h", &["3|2"]),
        (
            "SELECT count(DISTINCT v) FROM (VALUES ('a=>1, b=>2'::hstore), ('b=>2, a=>1'::hstore)) s(v)",
            &["1"],
        ),
        (
            "SELECT x FROM h ORDER BY x",
            &[
                r#""a"=>"1", "b"=>"2", "c"=>NULL"#,
                r#""b"=>"3", "d"=>"4""#,
                "",
            ],
        ),
        (
            "SELECT %% 'a=>1, b=>2'::hstore, %# 'a=>1, b=>2'::hstore",
            &["{a,1,b,2}|{{a,1},{b,2}}"],
        ),
    ];
    for (sql, want) in cases {
        assert_eq!(rows(&mut e, sql), *want, "{sql}");
    }
}

#[test]
fn the_functions_answer_as_postgres_does() {
    let mut e = seeded();
    let cases: &[(&str, &[&str])] = &[
        (
            "SELECT id, akeys(x), avals(x) FROM h ORDER BY id",
            &["1|{a,b,c}|{1,2,NULL}", "2|{b,d}|{3,4}", "3||"],
        ),
        (
            "SELECT id, exist(x, 'a'), defined(x, 'c'), defined(x, 'a') FROM h ORDER BY id",
            &["1|t|f|t", "2|f|f|f", "3|||"],
        ),
        (
            "SELECT id, delete(x, 'a'), slice(x, ARRAY['a','b','z']) FROM h ORDER BY id",
            &[
                r#"1|"b"=>"2", "c"=>NULL|"a"=>"1", "b"=>"2""#,
                r#"2|"b"=>"3", "d"=>"4"|"b"=>"3""#,
                "3||",
            ],
        ),
        (
            "SELECT id, hstore_to_json(x), hstore_to_jsonb(x), hstore_to_array(x), \
             hstore_to_matrix(x) FROM h ORDER BY id",
            &[
                r#"1|{"a": "1", "b": "2", "c": null}|{"a": "1", "b": "2", "c": null}|{a,1,b,2,c,NULL}|{{a,1},{b,2},{c,NULL}}"#,
                r#"2|{"b": "3", "d": "4"}|{"b": "3", "d": "4"}|{b,3,d,4}|{{b,3},{d,4}}"#,
                "3||||",
            ],
        ),
        (
            "SELECT hstore('k', 'v'), hstore('k', NULL), hstore(ARRAY['a','1','b','2']), \
             hstore(ARRAY['a','b'], ARRAY['1','2']), hstore(ARRAY[['a','1'],['b','2']])",
            &[r#""k"=>"v"|"k"=>NULL|"a"=>"1", "b"=>"2"|"a"=>"1", "b"=>"2"|"a"=>"1", "b"=>"2""#],
        ),
        (
            "SELECT id, x::json, x::jsonb FROM h ORDER BY id",
            &[
                r#"1|{"a": "1", "b": "2", "c": null}|{"a": "1", "b": "2", "c": null}"#,
                r#"2|{"b": "3", "d": "4"}|{"b": "3", "d": "4"}"#,
                "3||",
            ],
        ),
        (
            "SELECT hstore_to_json_loose('a=>1, b=>true, c=>x'::hstore)",
            &[r#"{"a": 1, "b": "true", "c": "x"}"#],
        ),
        (
            "SELECT isexists('a=>1'::hstore, 'a'), isdefined('a=>NULL'::hstore, 'a')",
            &["t|f"],
        ),
        ("SELECT tconvert('a', 'b')", &[r#""a"=>"b""#]),
    ];
    for (sql, want) in cases {
        assert_eq!(rows(&mut e, sql), *want, "{sql}");
    }
}

/// hstore's btree order, which ORDER BY and DISTINCT follow, as PG 18 sorts.
#[test]
fn hstores_sort_in_hstores_order() {
    let mut e = Engine::new();
    e.execute("CREATE EXTENSION hstore").unwrap();
    e.execute("CREATE TABLE o (n int, x hstore)").unwrap();
    e.execute(
        "INSERT INTO o VALUES (1,''), (2,'a=>1'), (3,'b=>1'), (4,'a=>2'), (5,'a=>1, b=>2'), \
         (6,'aa=>1'), (7,'a=>NULL'), (8,'b=>0, c=>1'), (9,'a=>10'), (10,'z=>1'), \
         (11,'a=>1, b=>1'), (12,'aaa=>1'), (13,'b=>1, c=>1, d=>1'), (14,'a=>\"\"'), \
         (15, 'ab=>1'), (16, 'ba=>1')",
    )
    .unwrap();
    let want = [
        "1", "14", "7", "2", "9", "11", "5", "4", "6", "12", "15", "8", "3", "13", "16", "10",
    ];
    for sql in [
        "SELECT n FROM o ORDER BY x, n",
        "SELECT n FROM o ORDER BY x, n LIMIT 16",
        "SELECT n FROM (SELECT n, row_number() OVER (ORDER BY x, n) r FROM o) s ORDER BY r",
        "SELECT DISTINCT ON (x) n FROM o ORDER BY x, n",
    ] {
        assert_eq!(rows(&mut e, sql), want, "{sql}");
    }
}

/// The input's errors, in hstore's words and at a byte offset.
#[test]
fn malformed_input_is_refused_in_hstores_words() {
    let mut e = Engine::new();
    e.execute("CREATE EXTENSION hstore").unwrap();
    for (text, want) in [
        ("a", "syntax error in hstore: unexpected end of string"),
        ("a b", "syntax error in hstore, near \"b\" at position 2"),
        ("=>1", "syntax error in hstore, near \"=\" at position 0"),
        (
            "a=>1 b=>2",
            "syntax error in hstore, near \"b\" at position 5",
        ),
        (
            "ключ=>1 z",
            "syntax error in hstore, near \"z\" at position 12",
        ),
        (
            "a = > 1",
            "syntax error in hstore, near \" \" at position 3",
        ),
    ] {
        let err = e.execute(&format!("SELECT '{text}'::hstore")).unwrap_err();
        assert!(err.to_string().contains(want), "{text}: {err}");
    }
    let taken = [
        ("a=>1,,b=>2", r#""a"=>"1", ",b"=>"2""#),
        ("a,b=>1", r#""a,b"=>"1""#),
        ("a=>1=2", r#""a"=>"1=2""#),
        ("a=>NULLx", r#""a"=>"NULLx""#),
        ("a=>null", r#""a"=>NULL"#),
        ("a=>,b=>1", r#""a"=>",b=>1""#),
        ("a=>1,", r#""a"=>"1""#),
        ("a=>1, a=>2", r#""a"=>"1""#),
    ];
    for (text, want) in taken {
        assert_eq!(
            rows(&mut e, &format!("SELECT '{text}'::hstore")),
            [want],
            "{text}"
        );
    }
}

/// skeys, svals and each, a row per pair, wherever a set-returning
/// function goes.
#[test]
fn the_set_returning_functions_give_a_row_per_pair() {
    let mut e = seeded();
    let cases: &[(&str, &[&str])] = &[
        (
            "SELECT id, skeys(x) FROM h ORDER BY id, 2",
            &["1|a", "1|b", "1|c", "2|b", "2|d"],
        ),
        (
            "SELECT id, svals(x) FROM h ORDER BY id, 2",
            &["1|1", "1|2", "1|", "2|3", "2|4"],
        ),
        (
            "SELECT id, each(x) FROM h ORDER BY id, 2",
            &["1|(a,1)", "1|(b,2)", "1|(c,)", "2|(b,3)", "2|(d,4)"],
        ),
        (
            "SELECT pg_typeof(value), value FROM each('a=>1'::hstore)",
            &["text|1"],
        ),
        ("SELECT * FROM skeys('b=>1, a=>2'::hstore)", &["a", "b"]),
        ("SELECT * FROM svals('b=>1, a=>NULL'::hstore)", &["", "1"]),
        (
            "SELECT * FROM each('b=>1, a=>NULL'::hstore)",
            &["a|", "b|1"],
        ),
        (
            "SELECT key, value FROM each('b=>1, a=>2'::hstore) WHERE value = '2'",
            &["a|2"],
        ),
        (
            "SELECT h.id, e.key, e.value FROM h, LATERAL each(h.x) e ORDER BY 1, 2",
            &["1|a|1", "1|b|2", "1|c|", "2|b|3", "2|d|4"],
        ),
    ];
    for (sql, want) in cases {
        assert_eq!(rows(&mut e, sql), *want, "{sql}");
    }
}
