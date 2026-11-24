//! 9.2.0 — the source row of `UPDATE … FROM` and `DELETE … USING` is read
//! when its target row is matched. RETURNING read it again after the
//! write: a changed join key found none, a self-join another row. Expected
//! values are PostgreSQL 18.6's, the rows in SPG's order.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

fn check(e: &mut Engine, cases: &[(&str, &str)]) {
    for (sql, want) in cases {
        assert_eq!(run(e, sql), *want, "{sql}");
    }
}

fn tables() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE k (a int, b text)",
        "INSERT INTO k VALUES (1,'x'), (2,'y')",
        "CREATE TABLE s (x int, y text)",
        "INSERT INTO s VALUES (1,'s1'), (2,'s2')",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    e
}

#[test]
fn returning_reads_the_row_that_matched() {
    let cases = [
        (
            "UPDATE k SET a = a + 100 FROM s WHERE k.a = s.x RETURNING *",
            "101|x|1|s1\n102|y|2|s2",
        ),
        (
            "UPDATE k SET a = a - 100, b = s.y FROM s WHERE k.a - 100 = s.x \
             RETURNING k.a, s.x, s.y, old.a",
            "1|1|s1|101\n2|2|s2|102",
        ),
        (
            "UPDATE k SET b = o.b || '!' FROM k o WHERE o.a = k.a + 1 RETURNING k.*, o.*",
            "1|s2!|2|s2",
        ),
        (
            "DELETE FROM k USING k o WHERE o.a = k.a - 1 RETURNING *",
            "2|s2|1|s2!",
        ),
        (
            "DELETE FROM s USING k WHERE s.x = k.a RETURNING s, k",
            "(1,s1)|(1,s2!)",
        ),
    ];
    check(&mut tables(), &cases);
}

#[test]
fn a_source_column_is_read_anywhere_in_an_expression() {
    let cases = [
        (
            "UPDATE k SET b = (SELECT max(z) FROM (VALUES ('q'), (s.y)) v(z)) FROM s \
             WHERE k.a = s.x AND s.x = 1 RETURNING CASE WHEN s.y IS NULL THEN 'l' ELSE 'k' END, \
             y IN ('s1'), ARRAY[s.y], y BETWEEN 'a' AND 'z', EXISTS (SELECT 1 WHERE s.y = 's1'), b",
            "k|t|{s1}|t|t|s1",
        ),
        (
            "UPDATE k SET b = v FROM unnest(ARRAY[1,2], ARRAY['a','b']) u(uid, v) \
             WHERE a = uid RETURNING *, v || uid",
            "2|b|2|b|b2\n1|a|1|a|a1",
        ),
        (
            "UPDATE k SET b = 'g' || g FROM generate_series(1, 2) g WHERE a = g RETURNING b, g",
            "g2|2\ng1|1",
        ),
        (
            "DELETE FROM k USING unnest(ARRAY[2]) u(x) WHERE a = x RETURNING x, k",
            "2|(2,g2)",
        ),
        // a nested scope's own name is its own
        (
            "UPDATE k SET b = 'n' FROM s WHERE k.a = s.x RETURNING (SELECT x FROM (VALUES (9, k.a)) s(x, o) WHERE o > 0), \
             (SELECT s.x FROM (VALUES (8, k.a)) s(x, o) WHERE o > 0)",
            "9|8",
        ),
        (
            "UPDATE k SET a = a + 1, b = s.y FROM s WHERE k.a = s.x AND s.x IN (SELECT 1) \
             AND s.y = (SELECT min(y) FROM s z WHERE z.x = s.x) RETURNING a, s.x, b",
            "2|1|s1",
        ),
    ];
    check(&mut tables(), &cases);
}

#[test]
fn set_reads_system_columns_and_a_joined_row_by_them() {
    let cases = [
        ("UPDATE k SET b = k.ctid::text", ""),
        ("SELECT * FROM k ORDER BY a", "1|(0,1)\n2|(0,2)"),
        (
            "UPDATE k SET b = 'g' || s.y FROM s WHERE k.ctid IS NOT NULL AND k.a = s.x RETURNING *",
            "1|gs1|1|s1\n2|gs2|2|s2",
        ),
        (
            "DELETE FROM k USING s WHERE k.a = s.x AND k.xmin IS NOT NULL AND s.x = 2 \
             RETURNING *, k.ctid IS NULL",
            "2|gs2|2|s2|f",
        ),
        // the row alone, beside columns the table does not have
        ("UPDATE k SET b = 'r' RETURNING k, old.b", "(1,r)|gs1"),
        (
            "INSERT INTO k VALUES (5, 'i') RETURNING k, ctid IS NULL, to_jsonb(k)",
            "(5,i)|f|{\"a\": 5, \"b\": \"i\"}",
        ),
    ];
    check(&mut tables(), &cases);
}

#[test]
fn a_partitioned_table_is_joined_by_its_own_name() {
    let mut e = tables();
    let cases = [
        (
            "CREATE TABLE p (k int, v text, w numeric(6,2)) PARTITION BY LIST (k)",
            "",
        ),
        ("CREATE TABLE p1 PARTITION OF p FOR VALUES IN (1)", ""),
        ("CREATE TABLE p2 PARTITION OF p FOR VALUES IN (2)", ""),
        ("INSERT INTO p VALUES (1,'a',1), (2,'b',2)", ""),
        (
            "UPDATE p SET v = p.v || s.y FROM s WHERE p.k = s.x RETURNING p.*, s.y",
            "1|as1|1.00|s1\n2|bs2|2.00|s2",
        ),
        // the key changes: each row moves, and what it joined is read first
        (
            "UPDATE p SET k = 3 - k, v = y, w = x FROM s WHERE k = x \
             RETURNING k, v, w, y, s.*, old.*, p.w + 1, p",
            "2|s1|1.00|s1|1|s1|1|as1|1.00|2.00|(2,s1,1.00)\n1|s2|2.00|s2|2|s2|2|bs2|2.00|3.00|(1,s2,2.00)",
        ),
        (
            "UPDATE p a SET k = 3 - a.k FROM s WHERE a.k = s.x \
             RETURNING a.k, s.y, a.tableoid::regclass",
            "2|s1|p2\n1|s2|p1",
        ),
        (
            "UPDATE p SET k = 9 FROM s WHERE p.k = s.x AND x = 7 RETURNING *",
            "",
        ),
        (
            "UPDATE p SET k = 9 FROM s WHERE p.k = s.x",
            "ERROR:  23514: no partition of relation \"p\" found for row\n\
             DETAIL:  Partition key of the failing row contains (k) = (9).",
        ),
        ("SELECT k, v FROM p ORDER BY k", "1|s1\n2|s2"),
        (
            "DELETE FROM p USING s WHERE p.k = s.x AND s.x = 1 RETURNING p.v, s.y",
            "s1|s1",
        ),
    ];
    check(&mut e, &cases);
}
