//! 9.2.0 — JSON_TABLE's columns as PostgreSQL 18.6 reads them: a column
//! read as JSON_QUERY reads (FORMAT JSON, a json type, a wrapper or a
//! quotes clause) with its wrapper and quotes, one read as JSON_VALUE
//! reads with its scalar rules, an EXISTS column, each ON EMPTY and ON
//! ERROR behavior a column takes and the one the table takes, with
//! PostgreSQL's errors naming the column and its refusals of a behavior a
//! column does not take and of a DEFAULT that is not a constant, function
//! or operator.

use spg_engine::Engine;

use crate::e2e_system_indexes_920::answer;

/// Each statement and PostgreSQL's answer, as in the system index cases.
const CASES: &str = r#"
SELECT * FROM JSON_TABLE(jsonb '[{"s":"x","a":[1,2],"o":{"k":1},"n":5}]', '$[*]' COLUMNS (q1 jsonb PATH '$.s', q2 jsonb PATH '$.s' OMIT QUOTES, q3 text PATH '$.s' OMIT QUOTES, q4 text FORMAT JSON PATH '$.s', q5 text FORMAT JSON PATH '$.s' OMIT QUOTES)) t	"x"||x|"x"|x
SELECT * FROM JSON_TABLE(jsonb '[{"a":[1,2]}]', '$[*]' COLUMNS (w1 jsonb PATH '$.a[*]' WITH WRAPPER, w2 jsonb PATH '$.a[*]' WITH CONDITIONAL WRAPPER, w3 jsonb PATH '$.a[0]' WITH CONDITIONAL WRAPPER, w4 jsonb PATH '$.a[0]' WITH UNCONDITIONAL ARRAY WRAPPER, w5 jsonb PATH '$.a[*]', w6 jsonb PATH '$.a' WITHOUT WRAPPER)) t	[1, 2]|[1, 2]|1|[1]||[1, 2]
SELECT * FROM JSON_TABLE(jsonb '[{"a":[1,2]}]', '$[*]' COLUMNS (w5 jsonb PATH '$.a[*]' ERROR ON ERROR)) t	ERROR: 22034: JSON path expression for column "w5" must return single item when no wrapper is requested
SELECT * FROM JSON_TABLE(jsonb '[{}]', '$[*]' COLUMNS (e1 jsonb PATH '$.z' EMPTY ON EMPTY, e2 jsonb PATH '$.z' EMPTY ARRAY ON EMPTY, e3 jsonb PATH '$.z' EMPTY OBJECT ON EMPTY, e4 text PATH '$.z' DEFAULT 'd' ON EMPTY, e5 jsonb PATH 'strict $.z' EMPTY OBJECT ON ERROR, e6 int PATH '$.z' NULL ON EMPTY)) t	[]|[]|{}|d|{}|
SELECT * FROM JSON_TABLE(jsonb '[{"a":[1,2],"s":"x"}]', '$[*]' COLUMNS (v1 int PATH '$.a', v2 int PATH '$.s', v3 text PATH '$.a', v4 int PATH '$.s' DEFAULT 7 ON ERROR)) t	|||7
SELECT * FROM JSON_TABLE(jsonb '[{"s":"x"}]', '$[*]' COLUMNS (v2 int PATH '$.s' ERROR ON ERROR)) t	ERROR: 22P02: invalid input syntax for type integer: "x"
SELECT * FROM JSON_TABLE(jsonb '[{"a":[1,2]}]', '$[*]' COLUMNS (v1 int PATH '$.a' ERROR ON ERROR)) t	ERROR: 2203F: JSON path expression for column "v1" must return single scalar item
SELECT * FROM JSON_TABLE(jsonb '[{}]', '$[*]' COLUMNS (v1 int PATH '$.z' ERROR ON EMPTY)) t	ERROR: 22035: no SQL/JSON item found for specified path of column "v1"
SELECT * FROM JSON_TABLE(jsonb '[{"x":1}]', '$[*]' COLUMNS (x1 bool EXISTS PATH '$.x', x2 bool EXISTS PATH '$.y', x3 int EXISTS PATH '$.x', x4 text EXISTS PATH '$.x', x5 bool EXISTS PATH 'strict $.y.z' TRUE ON ERROR, x6 bool EXISTS PATH 'strict $.y.z' UNKNOWN ON ERROR)) t	t|f|1|true|t|
SELECT * FROM JSON_TABLE(jsonb '[{"x":1}]', '$[*]' COLUMNS (x5 bool EXISTS PATH 'strict $.x.z' ERROR ON ERROR)) t	ERROR: 2203A: jsonpath member accessor can only be applied to an object
SELECT * FROM JSON_TABLE(jsonb '{"a":1}', 'strict $.b[*]' COLUMNS (v int PATH '$')) t	
SELECT * FROM JSON_TABLE(jsonb '{"a":1}', 'strict $.b[*]' COLUMNS (v int PATH '$') ERROR ON ERROR) t	ERROR: 2203A: JSON object does not contain key "b"
SELECT * FROM JSON_TABLE(jsonb '{"a":1}', 'strict $.b[*]' COLUMNS (v int PATH '$') EMPTY ON ERROR) t	
SELECT * FROM JSON_TABLE(jsonb '[{"s":"x"}]', '$[*]' COLUMNS (v int PATH '$.s') ERROR ON ERROR) t	
SELECT * FROM JSON_TABLE(jsonb '[{"s":"x"}]', '$[*]' COLUMNS (v int PATH '$.s' NULL ON ERROR) ERROR ON ERROR) t	
SELECT * FROM JSON_TABLE(jsonb '[{}]', '$[*]' COLUMNS (v int PATH '$.z' DEFAULT coalesce(1, 2) ON EMPTY)) t	ERROR: 42804: can only specify a constant, non-aggregate function, or operator expression for DEFAULT
SELECT * FROM (SELECT 1 AS x) s, JSON_TABLE(jsonb '[{}]', '$[*]' COLUMNS (v int PATH '$.z' DEFAULT x ON EMPTY)) t	ERROR: 42804: can only specify a constant, non-aggregate function, or operator expression for DEFAULT
SELECT * FROM (SELECT 1 AS x) s, JSON_TABLE(jsonb '[{}]', '$[*]' COLUMNS (v int PATH '$.z' DEFAULT x + 1 ON EMPTY)) t	ERROR: 42804: DEFAULT expression must not contain column references
SELECT * FROM JSON_TABLE(jsonb '[{}]', '$[*]' COLUMNS (v int PATH '$.z' DEFAULT 'zz' ON EMPTY)) t	ERROR: 22P02: invalid input syntax for type integer: "zz"
SELECT * FROM JSON_TABLE(jsonb '[{}]', '$[*]' COLUMNS (v int PATH '$.z' DEFAULT 'zz' ON ERROR)) t	ERROR: 22P02: invalid input syntax for type integer: "zz"
SELECT * FROM JSON_TABLE(jsonb '[{}]', '$[*]' COLUMNS (v int PATH '$.z' EMPTY ON EMPTY)) t	ERROR: 42601: invalid ON EMPTY behavior for column "v"\nDETAIL: Only ERROR, NULL, or DEFAULT expression is allowed in ON EMPTY for scalar columns.
SELECT * FROM JSON_TABLE(jsonb '[{}]', '$[*]' COLUMNS (v jsonb PATH '$.z' WITH WRAPPER OMIT QUOTES)) t	ERROR: 42601: SQL/JSON QUOTES behavior must not be specified when WITH WRAPPER is used
SELECT * FROM JSON_TABLE(jsonb '[{}]', '$[*]' COLUMNS (v bool EXISTS PATH '$.z' EMPTY ON ERROR)) t	ERROR: 42601: invalid ON ERROR behavior for column "v"\nDETAIL: Only ERROR, TRUE, FALSE, or UNKNOWN is allowed in ON ERROR for EXISTS columns.
SELECT * FROM JSON_TABLE(jsonb '[{"d":"2024-01-02","n":1.50,"b":true}]', '$[*]' COLUMNS (d date PATH '$.d', n numeric(5,1) PATH '$.n', b text PATH '$.b', b2 bool PATH '$.b', c varchar(1) PATH '$.d')) t	2024-01-02|1.5|t|t|
SELECT * FROM JSON_TABLE(jsonb '[{"a":[1,2]}]', '$[*]' COLUMNS (a int[] PATH '$.a', a2 text[] PATH '$.a')) t	{1,2}|{1,2}
SELECT * FROM JSON_TABLE(jsonb '[1,2]', '$[*]' COLUMNS (v int PATH '$') EMPTY ARRAY ON ERROR) t	1\n2
CREATE VIEW jcv8 AS SELECT * FROM JSON_TABLE('[1]'::jsonb, '$[*]' COLUMNS (a int[] PATH '$', b jsonb PATH '$' EMPTY ARRAY ON EMPTY EMPTY OBJECT ON ERROR, c bool EXISTS PATH '$' TRUE ON ERROR, d text PATH '$' WITHOUT WRAPPER, e text PATH '$' KEEP QUOTES, f jsonb PATH '$' WITH CONDITIONAL WRAPPER NULL ON EMPTY, g int EXISTS PATH '$' FALSE ON ERROR) ERROR ON ERROR) t	
SELECT pg_get_viewdef('jcv8'::regclass, true)	 SELECT a,\n    b,\n    c,\n    d,\n    e,\n    f,\n    g\n   FROM JSON_TABLE(\n            '[1]'::jsonb, '$[*]' AS json_table_path_0\n            COLUMNS (\n                a integer[] PATH '$' WITHOUT WRAPPER KEEP QUOTES,\n                b jsonb PATH '$' WITHOUT WRAPPER KEEP QUOTES EMPTY ARRAY ON EMPTY EMPTY OBJECT ON ERROR,\n                c boolean EXISTS PATH '$' TRUE ON ERROR,\n                d text FORMAT JSON PATH '$' WITHOUT WRAPPER KEEP QUOTES,\n                e text FORMAT JSON PATH '$' WITHOUT WRAPPER KEEP QUOTES,\n                f jsonb PATH '$' WITH CONDITIONAL WRAPPER KEEP QUOTES,\n                g integer EXISTS PATH '$'\n            ) ERROR ON ERROR\n        ) t;
CREATE VIEW jcv9 AS SELECT * FROM JSON_TABLE('{"a":[{"x":1,"y":[2]}]}'::jsonb, '$.a[*] ? (@.x > $m)' PASSING 0 AS m COLUMNS (o FOR ORDINALITY, x int PATH '$.x', x2 text PATH '$.x' DEFAULT 'd' ON EMPTY ERROR ON ERROR, y jsonb FORMAT JSON PATH '$.y', y2 jsonb PATH '$.y' WITH CONDITIONAL WRAPPER, y3 text PATH '$.y' OMIT QUOTES, e bool EXISTS PATH '$.x', e2 int EXISTS, z int, NESTED PATH '$.y[*]' COLUMNS (n int PATH '$'))) t	
SELECT pg_get_viewdef('jcv9'::regclass, true)	 SELECT o,\n    x,\n    x2,\n    y,\n    y2,\n    y3,\n    e,\n    e2,\n    z,\n    n\n   FROM JSON_TABLE(\n            '{"a": [{"x": 1, "y": [2]}]}'::jsonb, '$."a"[*]?(@."x" > $"m")' AS json_table_path_0\n            PASSING\n                0 AS m\n            COLUMNS (\n                o FOR ORDINALITY,\n                x integer PATH '$."x"',\n                x2 text PATH '$."x"' DEFAULT 'd'::text ON EMPTY ERROR ON ERROR,\n                y jsonb PATH '$."y"' WITHOUT WRAPPER KEEP QUOTES,\n                y2 jsonb PATH '$."y"' WITH CONDITIONAL WRAPPER KEEP QUOTES,\n                y3 text FORMAT JSON PATH '$."y"' WITHOUT WRAPPER OMIT QUOTES,\n                e boolean EXISTS PATH '$."x"',\n                e2 integer EXISTS PATH '$."e2"',\n                z integer PATH '$."z"',\n                NESTED PATH '$."y"[*]' AS json_table_path_1\n                COLUMNS (\n                    n integer PATH '$'\n                )\n            )\n        ) t;
SELECT * FROM jcv9	1|1|1|[2]|[2]|[2]|t|0||2
SELECT * FROM JSON_TABLE(jsonb '[{}]', '$[*]' COLUMNS (v bool EXISTS PATH '$.z' TRUE ON EMPTY)) t	ERROR: 42601: syntax error at or near "EMPTY"
SELECT * FROM JSON_TABLE(jsonb '[{}]', '$[*]' COLUMNS (v int PATH '$') NULL ON ERROR) t	ERROR: 42601: invalid ON ERROR behavior\nDETAIL: Only EMPTY [ ARRAY ] or ERROR is allowed in the top-level ON ERROR clause.
SELECT pg_typeof(x3), pg_typeof(x4) FROM JSON_TABLE(jsonb '[{"x":1}]', '$[*]' COLUMNS (x3 int EXISTS PATH '$.x', x4 text EXISTS PATH '$.x')) t	integer|text
SELECT * FROM JSON_TABLE(jsonb '[{"a":1}]', '$[*]' COLUMNS (v int PATH '$.a', NESTED PATH 'strict $.b[*]' COLUMNS (n int PATH '$')) ERROR ON ERROR) t	ERROR: 2203A: JSON object does not contain key "b"
SELECT * FROM JSON_TABLE(jsonb '[{"a":1}]', '$[*]' COLUMNS (v int PATH '$.a', NESTED PATH 'strict $.b[*]' COLUMNS (n int PATH '$'))) t	1|
"#;

#[test]
fn json_table_columns_read_as_postgresql_reads_them() {
    let mut e = Engine::new();
    let mut wrong = Vec::new();
    for line in CASES.lines().filter(|l| !l.is_empty()) {
        let (sql, want) = line.split_once('\t').unwrap();
        let got = answer(&mut e, sql);
        if got != want {
            wrong.push(format!("{sql}\n  want {want}\n  got  {got}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// A function a DEFAULT calls needs EXECUTE before any row asks for it, in a
/// NESTED column too.
#[test]
fn a_default_calls_only_what_the_role_may_execute() {
    let denied = "ERROR:  42501: permission denied for function df";
    crate::harness_920::check(&[
        ("CREATE ROLE dr", "CREATE ROLE"),
        (
            "CREATE FUNCTION df() RETURNS int LANGUAGE sql AS 'SELECT 3'",
            "CREATE FUNCTION",
        ),
        ("REVOKE EXECUTE ON FUNCTION df() FROM PUBLIC", "REVOKE"),
        (
            "SELECT v FROM JSON_TABLE(jsonb '[{\"a\":7}]', '$[*]' COLUMNS (v int PATH '$.z' DEFAULT df() ON EMPTY))",
            "3",
        ),
        ("SET ROLE dr", "SET"),
        (
            "SELECT v FROM JSON_TABLE(jsonb '[{\"a\":7}]', '$[*]' COLUMNS (v int PATH '$.z' DEFAULT df() ON EMPTY))",
            denied,
        ),
        (
            "SELECT v FROM JSON_TABLE(jsonb '[{\"a\":7}]', '$[*]' COLUMNS (v int PATH '$.a' DEFAULT df() ON EMPTY))",
            denied,
        ),
        (
            "SELECT v FROM JSON_TABLE(jsonb '[{\"a\":7}]', '$[*]' COLUMNS (v int PATH '$.a' DEFAULT 1 + df() ON ERROR))",
            denied,
        ),
        (
            "SELECT v FROM JSON_TABLE(jsonb '[{\"a\":[7]}]', '$[*]' COLUMNS (NESTED PATH '$.a[*]' COLUMNS (v int PATH '$.z' DEFAULT df() ON EMPTY)))",
            denied,
        ),
        (
            "SELECT v FROM JSON_TABLE(jsonb '[{\"a\":7}]', '$[*]' COLUMNS (v int PATH '$.z' DEFAULT 2 ON EMPTY))",
            "2",
        ),
    ]);
}

/// What fills the names of a body or the parameters of a statement in, and
/// what looks a statement's calls through, reaches a DEFAULT.
#[test]
fn a_default_reads_what_the_statement_around_it_reads() {
    crate::harness_920::check(&[
        // a routine's parameter, by name and by number, and a variable
        (
            "CREATE FUNCTION pd(p int) RETURNS int LANGUAGE sql AS $$ SELECT x FROM JSON_TABLE('{}'::jsonb, '$' COLUMNS (x int PATH '$.a' DEFAULT p + 1 ON EMPTY)) $$",
            "CREATE FUNCTION",
        ),
        ("SELECT pd(4)", "5"),
        ("SELECT pd(NULL) IS NULL", "t"),
        (
            "CREATE FUNCTION pe(p int) RETURNS int LANGUAGE sql AS $$ SELECT x FROM JSON_TABLE('\"z\"'::jsonb, '$' COLUMNS (x int PATH '$' DEFAULT $1 * 2 ON ERROR)) $$",
            "CREATE FUNCTION",
        ),
        ("SELECT pe(4)", "8"),
        (
            "CREATE FUNCTION pl(p int) RETURNS int LANGUAGE plpgsql AS $$ DECLARE r int; k int := 10; BEGIN SELECT x INTO r FROM JSON_TABLE('{}'::jsonb, '$' COLUMNS (x int PATH '$.a' DEFAULT p + k ON EMPTY)); RETURN r; END $$",
            "CREATE FUNCTION",
        ),
        ("SELECT pl(4)", "14"),
        // a trigger's rows
        ("CREATE TABLE jn (i int, k int)", "CREATE TABLE"),
        (
            "CREATE FUNCTION jt() RETURNS trigger LANGUAGE plpgsql AS $$ DECLARE r int; BEGIN IF TG_OP = 'INSERT' THEN SELECT x INTO r FROM JSON_TABLE('{}'::jsonb, '$' COLUMNS (x int PATH '$.a' DEFAULT NEW.i + 1 ON EMPTY)); ELSE SELECT x INTO r FROM JSON_TABLE('{}'::jsonb, '$' COLUMNS (x int PATH '$.a' DEFAULT OLD.i + 2 ON EMPTY)); END IF; NEW.k := r; RETURN NEW; END $$",
            "CREATE FUNCTION",
        ),
        (
            "CREATE TRIGGER jg BEFORE INSERT OR UPDATE ON jn FOR EACH ROW EXECUTE FUNCTION jt()",
            "CREATE TRIGGER",
        ),
        ("INSERT INTO jn VALUES (5, 0) RETURNING k", "6\nINSERT 0 1"),
        ("UPDATE jn SET i = 9 RETURNING k", "7\nUPDATE 1"),
        // a prepared statement's parameter
        (
            "PREPARE jp(int) AS SELECT x FROM JSON_TABLE('{}'::jsonb, '$' COLUMNS (x int PATH '$.a' DEFAULT 1 + $1 ON EMPTY))",
            "PREPARE",
        ),
        ("EXECUTE jp(4)", "5"),
        // a function a view's DEFAULT calls
        (
            "CREATE FUNCTION dfn() RETURNS int LANGUAGE sql AS 'SELECT 3'",
            "CREATE FUNCTION",
        ),
        (
            "CREATE VIEW dfv AS SELECT x FROM JSON_TABLE('{}'::jsonb, '$' COLUMNS (x int PATH '$.a' DEFAULT dfn() ON EMPTY))",
            "CREATE VIEW",
        ),
        (
            "DROP FUNCTION dfn()",
            "ERROR:  2BP01: cannot drop function dfn() because other objects depend on it\nDETAIL:  view dfv depends on function dfn()\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
        ),
        ("SELECT * FROM dfv", "3"),
        ("DROP VIEW dfv", "DROP VIEW"),
        ("DROP FUNCTION dfn()", "DROP FUNCTION"),
        // a sequence moves once for each row that takes the DEFAULT
        ("CREATE SEQUENCE jq", "CREATE SEQUENCE"),
        (
            "SELECT x FROM JSON_TABLE('{}'::jsonb, '$' COLUMNS (x int PATH '$.a' DEFAULT nextval('jq')::int ON EMPTY))",
            "1",
        ),
        (
            "SELECT x FROM JSON_TABLE('[{},{},{\"a\":7}]'::jsonb, '$[*]' COLUMNS (x int PATH '$.a' DEFAULT nextval('jq')::int ON EMPTY))",
            "2\n3\n7",
        ),
        (
            "SELECT x FROM JSON_TABLE('{\"a\":7}'::jsonb, '$' COLUMNS (x int PATH '$.a' DEFAULT nextval('jq')::int ON EMPTY))",
            "7",
        ),
        ("SELECT last_value FROM jq", "3"),
        // a parameter alone is no constant, function or operator
        (
            "PREPARE jb(int) AS SELECT x FROM JSON_TABLE('{}'::jsonb, '$' COLUMNS (x int PATH '$.a' DEFAULT $1 ON EMPTY))",
            "ERROR:  42804: can only specify a constant, non-aggregate function, or operator expression for DEFAULT",
        ),
    ]);
}

/// The clock a DEFAULT reads is the statement's: a function, an operator or a
/// cast's function, as PostgreSQL 18.6 takes them.
#[test]
fn a_default_reads_the_statements_clock() {
    let mut e = Engine::new().with_clock(|| 1_700_000_000_000_000);
    for (call, ty) in [
        ("now()", "timestamptz"),
        ("current_date + 1", "date"),
        ("current_date::timestamp", "timestamp"),
        ("current_timestamp::date", "date"),
        ("current_timestamp::timestamptz(2)", "timestamptz"),
        ("localtimestamp::timestamptz", "timestamptz"),
        ("current_time::time", "time"),
    ] {
        let sql = format!(
            "SELECT x = {call} FROM JSON_TABLE('{{}}'::jsonb, '$' COLUMNS (x {ty} PATH '$.a' DEFAULT {call} ON EMPTY))"
        );
        assert_eq!(answer(&mut e, &sql), "t", "{sql}");
    }
}
