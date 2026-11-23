//! 9.2.0 — an index over a function that reads the indexed table itself.
//! PostgreSQL 18.6 builds it and keys each row by the table as that write
//! found it, so the index then answers what the function no longer does.
//! SPG refused it with `relation … does not exist` where rows were there,
//! and on an empty table built it, after which every INSERT failed the
//! same way. It is refused now, at CREATE INDEX, saying why; a function
//! reading another table is indexed as before.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn an_index_over_a_function_reading_its_own_table_is_refused() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE t (a int)",
        "CREATE TABLE o (b int)",
        "INSERT INTO o VALUES (1), (2)",
        "CREATE FUNCTION cq(x int) RETURNS bigint LANGUAGE sql IMMUTABLE \
         AS 'SELECT count(*) FROM public.t'",
        "CREATE FUNCTION cb(x int) RETURNS bigint LANGUAGE sql IMMUTABLE \
         AS 'SELECT count(*) FROM t'",
        "CREATE FUNCTION ci(x int) RETURNS bigint LANGUAGE sql IMMUTABLE AS 'SELECT cb(x) + 1'",
        "CREATE FUNCTION co(x int) RETURNS bigint LANGUAGE sql IMMUTABLE \
         AS 'SELECT count(*) FROM public.o'",
    ] {
        e.execute(sql).unwrap();
    }
    for f in ["cq", "cb", "ci"] {
        let got = run(&mut e, &format!("CREATE INDEX ON t ({f}(a))"));
        assert_eq!(
            got,
            format!(
                "ERROR:  0A000: cannot index \"t\" on {}(), which reads the table being indexed",
                if f == "ci" { "cb" } else { f }
            ),
            "{f}"
        );
    }
    for (sql, want) in [
        ("INSERT INTO t VALUES (1), (2)", ""),
        ("CREATE INDEX t_co ON t (co(a))", ""),
        (
            "SELECT string_agg(a::text, ',' ORDER BY a) FROM t WHERE co(a) = 2",
            "1,2",
        ),
        (
            "CREATE INDEX ON t (a) WHERE cq(a) > 0",
            "ERROR:  0A000: cannot index \"t\" on cq(), which reads the table being indexed",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
