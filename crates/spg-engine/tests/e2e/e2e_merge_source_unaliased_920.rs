//! 9.2.0 — a MERGE names its two relations by their own names: a source or
//! a target in another schema than `public`, and a temporary one, was
//! `missing FROM-clause entry` unless it had an alias, and so was a column
//! written with its schema. A view as the source was no relation, and one
//! name for both was let through. Expected values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

const STEPS: &[(&str, &str)] = &[
    ("CREATE SCHEMA sx", ""),
    ("CREATE TABLE sx.w1 (id int, v int)", ""),
    ("CREATE TABLE sx.w2 (id int, v int)", ""),
    ("INSERT INTO sx.w1 VALUES (1, 5)", ""),
    ("INSERT INTO sx.w2 VALUES (1, 7), (2, 8)", ""),
    ("CREATE VIEW sx.vw AS SELECT id, v * 2 AS v FROM sx.w2", ""),
    (
        "MERGE INTO sx.w1 USING sx.w2 ON w1.id = w2.id WHEN MATCHED THEN UPDATE SET v = w2.v \
         RETURNING w1.*, w2.v",
        "1|7|7",
    ),
    (
        "MERGE INTO sx.w1 USING sx.w2 ON sx.w1.id = sx.w2.id AND EXISTS (SELECT 1 FROM sx.w2 z \
         WHERE z.id = sx.w2.id) WHEN MATCHED THEN UPDATE SET v = sx.w2.v + 1 RETURNING sx.w1.v",
        "8",
    ),
    (
        "MERGE INTO sx.w1 USING sx.vw ON w1.id = vw.id WHEN MATCHED THEN UPDATE SET v = vw.v \
         WHEN NOT MATCHED THEN INSERT VALUES (vw.id, vw.v) RETURNING w1.*",
        "1|14\n2|16",
    ),
    (
        "MERGE INTO sx.vw USING sx.w1 ON vw.id = w1.id AND w1.id = 1 \
         WHEN MATCHED THEN DELETE RETURNING vw.id, w1.v",
        "1|14",
    ),
    ("SET search_path = sx", ""),
    (
        "WITH q AS (MERGE INTO w1 USING w2 ON w1.id = w2.id WHEN NOT MATCHED BY SOURCE THEN \
         DELETE WHEN MATCHED THEN UPDATE SET v = 0 RETURNING merge_action(), w1.id, w2.v) \
         SELECT * FROM q ORDER BY id",
        "DELETE|1|\nUPDATE|2|8",
    ),
    (
        "WITH vw AS (SELECT 2 AS id, 9 AS v) MERGE INTO w1 USING vw ON w1.id = vw.id \
         WHEN MATCHED THEN UPDATE SET v = vw.v RETURNING w1.v",
        "9",
    ),
    ("CREATE TEMP TABLE tt (id int, v int)", ""),
    ("INSERT INTO tt VALUES (2, 3)", ""),
    (
        "MERGE INTO tt USING w1 ON tt.id = w1.id WHEN MATCHED THEN UPDATE SET v = w1.v \
         RETURNING tt.*, w1.v",
        "2|9|9",
    ),
    (
        "MERGE INTO w1 USING tt ON tt.id = w1.id WHEN MATCHED THEN UPDATE SET v = tt.v + 1 \
         RETURNING old.v, new.v, tt.v",
        "9|10|9",
    ),
    (
        "MERGE INTO w1 USING sx.w1 ON true WHEN MATCHED THEN DELETE",
        "ERROR:  42712: name \"w1\" specified more than once\nDETAIL:  The name is used both as MERGE target \
         table and data source.",
    ),
    (
        "MERGE INTO w1 a USING w2 a ON true WHEN MATCHED THEN DELETE",
        "ERROR:  42712: name \"a\" specified more than once\nDETAIL:  The name is used both as MERGE target \
         table and data source.",
    ),
    (
        "MERGE INTO w1 a USING w2 b ON w1.id = b.id WHEN MATCHED THEN DELETE",
        "ERROR:  42P01: invalid reference to FROM-clause entry for table \"w1\"\nHINT:  Perhaps you meant to \
         reference the table alias \"a\".",
    ),
    ("SELECT id, v FROM w1", "2|10"),
    (
        "MERGE INTO w1 USING vw ON w1.id = vw.id WHEN MATCHED THEN UPDATE SET v = vw.v + 1 \
         RETURNING w1.v",
        "17",
    ),
    (
        "DO $$ BEGIN MERGE INTO sx.w1 USING sx.w2 ON sx.w1.id = sx.w2.id WHEN MATCHED THEN \
         UPDATE SET v = sx.w2.v + 2; END $$",
        "",
    ),
    ("SELECT id, v FROM w1", "2|10"),
    (
        "CREATE FUNCTION fv() RETURNS void LANGUAGE sql AS $$ MERGE INTO w1 USING vw \
         ON w1.id = vw.id WHEN MATCHED THEN UPDATE SET v = vw.v + 3 $$",
        "",
    ),
    ("SELECT fv()", ""),
    ("SELECT id, v FROM w1", "2|19"),
    ("CREATE TEMP VIEW tv AS SELECT 2 AS id, 43 AS v", ""),
    (
        "MERGE INTO w1 USING tv ON w1.id = tv.id WHEN MATCHED THEN UPDATE SET v = tv.v \
         RETURNING w1.v",
        "43",
    ),
    (
        "DO $$ BEGIN MERGE INTO w1 USING tv ON w1.id = tv.id WHEN MATCHED THEN \
         UPDATE SET v = tv.v + 1; END $$",
        "",
    ),
    ("SELECT id, v FROM w1", "2|44"),
    ("DROP VIEW tv", ""),
    // a temporary view before a table of its name
    ("CREATE TABLE sx.o (id int, v int)", ""),
    ("INSERT INTO sx.o VALUES (2, 444)", ""),
    ("CREATE TEMP VIEW o AS SELECT 2 AS id, 555 AS v", ""),
    (
        "MERGE INTO w1 USING o ON w1.id = o.id WHEN MATCHED THEN UPDATE SET v = o.v \
         RETURNING w1.v, o.v",
        "555|555",
    ),
    (
        "DO $$ BEGIN MERGE INTO w1 USING o ON w1.id = o.id WHEN MATCHED THEN \
         UPDATE SET v = o.v + 1; END $$",
        "",
    ),
    ("SELECT id, v FROM w1", "2|556"),
    (
        "MERGE INTO w1 USING sx.o ON w1.id = o.id WHEN MATCHED THEN UPDATE SET v = o.v \
         RETURNING w1.v",
        "444",
    ),
    ("DROP VIEW o", ""),
    ("DROP TABLE o", ""),
    // a session's temporary tables outlive its move to the other database
    ("DROP TABLE tt", ""),
    ("SET search_path = public", ""),
];

#[test]
fn a_merge_names_its_relations_by_their_own_names() {
    let mut e = Engine::new();
    e.execute("CREATE DATABASE made").unwrap();
    for db in ["postgres", "made"] {
        e.execute(&format!("SET spg.database = '{db}'")).unwrap();
        for (sql, want) in STEPS {
            assert_eq!(run(&mut e, sql), *want, "{db}: {sql}");
        }
    }
}

#[test]
fn a_merge_reads_all_partitions_of_its_source() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE dst (id int, v int)",
        "CREATE TABLE src (id int, v int) PARTITION BY RANGE (id)",
        "CREATE TABLE src_low PARTITION OF src FOR VALUES FROM (0) TO (10)",
        "CREATE TABLE src_high (v int, id int)",
        "ALTER TABLE src ATTACH PARTITION src_high FOR VALUES FROM (10) TO (20)",
        "INSERT INTO dst VALUES (1, 0)",
        "INSERT INTO src_low VALUES (1, 10)",
        "INSERT INTO src_high VALUES (110, 11)",
        "CREATE ROLE merge_writer",
        "GRANT SELECT ON src, src_low, src_high TO merge_writer",
        "GRANT SELECT, UPDATE, INSERT ON dst TO merge_writer",
        "SET ROLE merge_writer",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    assert_eq!(
        run(
            &mut e,
            "WITH changed AS (MERGE INTO dst AS d USING src AS s ON d.id = s.id \
             WHEN MATCHED THEN UPDATE SET v = s.v \
             WHEN NOT MATCHED THEN INSERT (id, v) VALUES (s.id, s.v) \
             RETURNING s.id, d.v) SELECT * FROM changed ORDER BY id"
        ),
        "1|10\n11|110"
    );
    assert_eq!(run(&mut e, "SELECT * FROM dst ORDER BY id"), "1|10\n11|110");
}

#[test]
fn a_merge_reads_parent_columns_from_every_inheritance_descendant() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE dst (id int, v text)",
        "CREATE TABLE src (id int, v text)",
        "CREATE TABLE child (v text, id int, extra int) INHERITS (src)",
        "CREATE TABLE grand (another int) INHERITS (child)",
        "INSERT INTO src VALUES (1, 'parent')",
        "INSERT INTO child (id, v) VALUES (2, 'child')",
        "INSERT INTO grand (id, v) VALUES (3, 'grand')",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    assert_eq!(
        run(
            &mut e,
            "WITH changed AS (MERGE INTO dst d USING src s ON d.id = s.id \
             WHEN NOT MATCHED THEN INSERT VALUES (s.id, s.v) RETURNING s.*) \
             SELECT * FROM changed ORDER BY id"
        ),
        "1|parent\n2|child\n3|grand"
    );
}

#[test]
fn a_merge_only_reads_the_named_parent() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE dst (id int)",
        "CREATE TABLE src (id int)",
        "CREATE TABLE child () INHERITS (src)",
        "INSERT INTO src VALUES (1)",
        "INSERT INTO child VALUES (2)",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    assert_eq!(
        run(
            &mut e,
            "MERGE INTO dst d USING ONLY src s ON d.id = s.id \
              WHEN NOT MATCHED THEN INSERT VALUES (s.id) RETURNING d.id"
        ),
        "1"
    );
}

#[test]
fn a_merge_reads_system_catalog_rows() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE dst (n text)").unwrap();
    assert_eq!(
        run(
            &mut e,
            "MERGE INTO dst USING pg_catalog.pg_namespace \
              ON dst.n = pg_namespace.nspname::text \
              WHEN NOT MATCHED AND pg_namespace.nspname = 'pg_catalog' \
              THEN INSERT VALUES (pg_namespace.nspname::text) RETURNING dst.n"
        ),
        "pg_catalog"
    );
}

#[test]
fn a_merge_reads_function_rows_and_their_column_aliases() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE dst (id int)").unwrap();
    e.execute(
        "CREATE FUNCTION merge_ids() RETURNS SETOF int LANGUAGE sql          AS $$ SELECT generate_series(2, 3) $$",
    )
    .unwrap();
    assert_eq!(
        run(
            &mut e,
            "WITH changed AS (MERGE INTO dst USING generate_series(1, 2) AS g(i) \
              ON dst.id = g.i WHEN NOT MATCHED THEN INSERT VALUES (g.i) RETURNING dst.id) \
              SELECT * FROM changed ORDER BY id"
        ),
        "1\n2"
    );
    assert_eq!(
        run(
            &mut e,
            "MERGE INTO dst USING public.merge_ids() \
              ON dst.id = merge_ids.merge_ids \
              WHEN NOT MATCHED THEN INSERT VALUES (merge_ids.merge_ids) RETURNING dst.id"
        ),
        "3"
    );
}

#[test]
fn explain_merge_plans_the_join_without_writing() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE dst (id int, v int)",
        "CREATE TABLE src (id int, v int)",
        "CREATE TABLE child () INHERITS (src)",
        "INSERT INTO dst VALUES (1, 0)",
        "INSERT INTO src VALUES (1, 10)",
        "INSERT INTO child VALUES (2, 20)",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }

    let sql = "EXPLAIN (COSTS OFF) MERGE INTO dst d USING src s ON d.id = s.id \
                WHEN MATCHED THEN UPDATE SET v = s.v \
                WHEN NOT MATCHED THEN INSERT VALUES (s.id, s.v)";
    let out = run(&mut e, sql);
    assert_eq!(out.lines().next(), Some("Merge on dst d"), "{out}");
    assert!(
        out.contains("Nested Loop Left") && out.contains("Append"),
        "{out}"
    );
    for table in ["dst", "src", "child"] {
        assert!(out.contains(&format!("Seq Scan on {table}")), "{out}");
    }
    let json_sql = sql.replace("COSTS OFF", "COSTS OFF, FORMAT JSON");
    let json = run(&mut e, &json_sql);
    for key in [
        r#""Node Type": "ModifyTable""#,
        r#""Operation": "Merge""#,
        r#""Relation Name": "dst""#,
        r#""Alias": "d""#,
        r#""Node Type": "Nested Loop""#,
        r#""Join Filter":"#,
        r#""Join Type": "Left""#,
        r#""Alias": "s_1""#,
        r#""Alias": "s_2""#,
    ] {
        assert!(json.contains(key), "{json}");
    }
    assert_eq!(
        json.matches(r#""Parent Relationship": "Member""#).count(),
        2
    );
    assert_eq!(run(&mut e, "SELECT * FROM dst"), "1|0");
}

#[test]
fn a_merge_applies_the_sources_read_policy_to_inherited_rows() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE dst (id int)",
        "CREATE TABLE src (id int)",
        "CREATE TABLE child () INHERITS (src)",
        "INSERT INTO src VALUES (1)",
        "INSERT INTO child VALUES (2)",
        "CREATE FUNCTION source_is_visible(id int) RETURNS bool LANGUAGE plpgsql AS $$
         BEGIN RAISE NOTICE 'source policy %', id; RETURN true; END $$",
        "CREATE ROLE merge_writer",
        "GRANT SELECT ON src, child TO merge_writer",
        "GRANT SELECT, INSERT ON dst TO merge_writer",
        "ALTER TABLE src ENABLE ROW LEVEL SECURITY",
        "CREATE POLICY source_visibility ON src FOR SELECT USING (source_is_visible(id))",
        "SET ROLE merge_writer",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    assert_eq!(
        run(
            &mut e,
            "WITH changed AS (MERGE INTO dst d USING src s ON d.id = s.id \
             WHEN NOT MATCHED THEN INSERT VALUES (s.id) RETURNING d.id) \
             SELECT * FROM changed ORDER BY id"
        ),
        "1\n2"
    );
    let mut notices: Vec<_> = e
        .take_notices()
        .into_iter()
        .filter(|notice| notice.message.starts_with("source policy "))
        .map(|notice| notice.message)
        .collect();
    notices.sort();
    assert_eq!(notices, ["source policy 1", "source policy 2"]);
}

#[test]
fn explain_analyze_counts_only_merge_actions_that_wrote_rows() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE d (id int, v int)",
        "CREATE TABLE s (id int, v int)",
        "INSERT INTO d VALUES (1,10),(2,20),(3,30),(8,80),(9,90)",
        "INSERT INTO s VALUES (1,11),(2,22),(3,33),(4,44),(5,55)",
        "CREATE FUNCTION skip_merge_row() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN RETURN NULL; END $$",
        "CREATE TRIGGER skip_merge_row BEFORE UPDATE ON d
         FOR EACH ROW WHEN (old.id = 3) EXECUTE FUNCTION skip_merge_row()",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    let merge = "MERGE INTO d USING s ON d.id=s.id
        WHEN MATCHED AND s.id=1 THEN UPDATE SET v=s.v
        WHEN MATCHED AND s.id=2 THEN DELETE
        WHEN MATCHED THEN UPDATE SET v=s.v
        WHEN NOT MATCHED AND s.id=4 THEN INSERT VALUES (s.id,s.v)
        WHEN NOT MATCHED BY SOURCE AND d.id=8 THEN DELETE";

    e.execute("BEGIN").unwrap();
    let text = run(
        &mut e,
        &format!("EXPLAIN (ANALYZE, COSTS OFF, TIMING OFF, SUMMARY OFF) {merge}"),
    );
    assert!(
        text.contains("Tuples: inserted=1 updated=1 deleted=2 skipped=3"),
        "{text}"
    );
    e.execute("ROLLBACK").unwrap();

    e.execute("BEGIN").unwrap();
    assert_eq!(
        run(
            &mut e,
            &format!("WITH changed AS ({merge} RETURNING d.id) SELECT id FROM changed ORDER BY id"),
        ),
        "1\n2\n4\n8"
    );
    e.execute("ROLLBACK").unwrap();

    let json = run(
        &mut e,
        &format!("EXPLAIN (ANALYZE, COSTS OFF, TIMING OFF, FORMAT JSON) {merge} RETURNING d.*"),
    );
    for value in [
        r#""Actual Rows": 4.00"#,
        r#""Tuples Inserted": 1"#,
        r#""Tuples Updated": 1"#,
        r#""Tuples Deleted": 2"#,
        r#""Tuples Skipped": 3"#,
        r#""Actual Rows": 7.00"#,
    ] {
        assert!(json.contains(value), "{json}");
    }
    assert_eq!(
        run(&mut e, "SELECT * FROM d ORDER BY id"),
        "1|11\n3|30\n4|44\n9|90"
    );
}

#[test]
fn merge_analyze_counts_matches_for_do_nothing() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE d (id int)",
        "CREATE TABLE s (id int)",
        "INSERT INTO d VALUES (1), (9)",
        "INSERT INTO s VALUES (1), (4), (5)",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    let plan = run(
        &mut e,
        "EXPLAIN (ANALYZE, COSTS OFF, TIMING OFF, SUMMARY OFF) MERGE INTO d USING s ON d.id=s.id
         WHEN MATCHED THEN DO NOTHING WHEN NOT MATCHED THEN DO NOTHING",
    );
    assert!(plan.contains("Tuples: skipped=1"), "{plan}");
    assert!(
        plan.contains("Nested Loop (actual rows=1.00 loops=1)"),
        "{plan}"
    );
}

#[test]
fn merge_analyze_reports_rows_read_from_each_inherited_source() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE dst (id int)",
        "CREATE TABLE src (id int)",
        "CREATE TABLE child () INHERITS (src)",
        "CREATE TABLE grand () INHERITS (child)",
        "INSERT INTO dst VALUES (1)",
        "INSERT INTO src VALUES (1)",
        "INSERT INTO child VALUES (2), (3)",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    let plan = run(
        &mut e,
        "EXPLAIN (ANALYZE, COSTS OFF, TIMING OFF, SUMMARY OFF)
         MERGE INTO dst d USING src s ON d.id = s.id
         WHEN NOT MATCHED THEN INSERT VALUES (s.id)",
    );
    for node in [
        "Nested Loop Left (actual rows=3.00 loops=1)",
        "Append (actual rows=3.00 loops=1)",
        "Seq Scan on src s_1 (actual rows=1.00 loops=1)",
        "Seq Scan on child s_2 (actual rows=2.00 loops=1)",
        "Seq Scan on grand s_3 (actual rows=0.00 loops=1)",
        "Seq Scan on dst d (actual rows=1.00 loops=1)",
    ] {
        assert!(plan.contains(node), "{plan}");
    }
}

#[test]
fn merge_matched_conditions_apply_to_each_target_row() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE dst (id int, v int)",
        "CREATE TABLE src (id int, v int)",
        "INSERT INTO dst VALUES (1,10),(1,20),(1,30),(2,40)",
        "INSERT INTO src VALUES (1,11)",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    let returning = run(
        &mut e,
        "MERGE INTO dst d USING src s ON d.id=s.id
         WHEN MATCHED AND d.v=10 THEN UPDATE SET v=s.v
         WHEN MATCHED AND d.v=20 THEN DELETE
         RETURNING d.v",
    );
    assert_eq!(returning, "11\n20");
    assert_eq!(
        run(&mut e, "SELECT * FROM dst ORDER BY id, v"),
        "1|11\n1|30\n2|40"
    );
}
