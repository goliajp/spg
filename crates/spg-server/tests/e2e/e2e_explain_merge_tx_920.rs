use crate::common::ChildGuard;
use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const MERGE: &str = "MERGE INTO dst d USING src s ON d.id = s.id
    WHEN MATCHED THEN UPDATE SET v = d.v + s.v
    WHEN NOT MATCHED THEN INSERT VALUES (s.id, s.v)";
const CONTENTS: &str = "SELECT string_agg(id || ':' || v, ',' ORDER BY id) FROM dst";

#[test]
fn merge_analyze_obeys_transaction_boundaries_and_replays_once() {
    let dir = unique_dir();
    let (child, mut session) = start(&dir);
    let child = ChildGuard(child);
    for sql in [
        "CREATE TABLE dst (id int PRIMARY KEY, v int CHECK (v >= 0))",
        "CREATE TABLE src (id int, v int)",
        "INSERT INTO dst VALUES (1, 7)",
        "INSERT INTO src VALUES (1, 3), (2, 5)",
        "CREATE TABLE changes (id int)",
        "CREATE FUNCTION log_update() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN INSERT INTO changes VALUES (new.id); RETURN new; END $$",
        "CREATE TRIGGER log_update AFTER UPDATE ON dst
         FOR EACH ROW EXECUTE FUNCTION log_update()",
    ] {
        ok(&mut session, sql);
    }
    let no_analyze = format!("EXPLAIN (ANALYZE FALSE, COSTS OFF) {MERGE}");
    let analyze = format!("EXPLAIN (ANALYZE TRUE, COSTS OFF, TIMING OFF, FORMAT JSON) {MERGE}");
    let plan = one(&mut session, &no_analyze);
    assert!(plan.contains("Merge on dst d"), "{plan}");
    assert_eq!(one(&mut session, CONTENTS), "1:7");

    ok(&mut session, "BEGIN");
    let plan = one(&mut session, &analyze);
    assert!(plan.contains(r#""Operation": "Merge""#), "{plan}");
    assert!(plan.contains(r#""Actual Rows": 0"#), "{plan}");
    assert_eq!(one(&mut session, CONTENTS), "1:10,2:5");
    ok(&mut session, "ROLLBACK");
    assert_eq!(one(&mut session, CONTENTS), "1:7");

    ok(&mut session, "UPDATE src SET v = -5 WHERE id = 2");
    let failure = err(&mut session, &analyze);
    assert!(failure.contains("23514"), "{failure}");
    assert_eq!(one(&mut session, CONTENTS), "1:7");

    ok(&mut session, "UPDATE src SET v = 5 WHERE id = 2");
    ok(&mut session, &analyze);
    assert_eq!(one(&mut session, CONTENTS), "1:10,2:5");

    ok(&mut session, "BEGIN");
    ok(&mut session, &analyze);
    ok(&mut session, "COMMIT");
    drop(session);

    drop(child);
    let (child, mut session) = start(&dir);
    let child = ChildGuard(child);
    assert_eq!(one(&mut session, CONTENTS), "1:13,2:10");
    assert_eq!(
        one(
            &mut session,
            "SELECT string_agg(id::text, ',' ORDER BY id) FROM changes"
        ),
        "1,1,2"
    );
    drop(session);
    drop(child);
    std::fs::remove_dir_all(dir).unwrap();
}
