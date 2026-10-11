//! 9.2.0 — a trigger's WHEN is checked at CREATE TRIGGER, before its
//! function. It was stored unchecked: `WHEN (NEW.nosuchcol > 0)` made a
//! trigger, and every INSERT into the table after it failed. Expected
//! values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_triggers_when_reads_only_its_events_row() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE dne_t (a int)");
    ok(
        &mut s,
        "CREATE FUNCTION tf() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END $$",
    );
    let row = "BEFORE INSERT ON dne_t FOR EACH ROW";
    for (sql, code, msg, at) in [
        (
            format!("CREATE TRIGGER t1 {row} WHEN (NEW.nosuchcol > 0) EXECUTE FUNCTION tf()"),
            "42703",
            "column new.nosuchcol does not exist",
            "NEW.",
        ),
        (
            format!("CREATE TRIGGER t2 {row} WHEN (NEW.nosuchcol > 0) EXECUTE FUNCTION nosuchfn()"),
            "42703",
            "column new.nosuchcol does not exist",
            "NEW.",
        ),
        (
            format!("CREATE TRIGGER t3 {row} WHEN (nosuchcol > 0) EXECUTE FUNCTION tf()"),
            "42703",
            "column \"nosuchcol\" does not exist",
            "nosuchcol",
        ),
        (
            format!("CREATE TRIGGER t4 {row} WHEN (OLD.a > 0) EXECUTE FUNCTION tf()"),
            "42P17",
            "INSERT trigger's WHEN condition cannot reference OLD values",
            "OLD.",
        ),
        (
            "CREATE TRIGGER t5 BEFORE DELETE ON dne_t FOR EACH ROW WHEN (NEW.a > 0) \
             EXECUTE FUNCTION tf()"
                .into(),
            "42P17",
            "DELETE trigger's WHEN condition cannot reference NEW values",
            "NEW.",
        ),
        (
            "CREATE TRIGGER t6 AFTER INSERT ON dne_t FOR EACH STATEMENT WHEN (NEW.a > 0) \
             EXECUTE FUNCTION tf()"
                .into(),
            "42P17",
            "statement trigger's WHEN condition cannot reference column values",
            "NEW.",
        ),
        (
            format!("CREATE TRIGGER t7 {row} WHEN (x.a > 0) EXECUTE FUNCTION tf()"),
            "42P01",
            "missing FROM-clause entry for table \"x\"",
            "x.a",
        ),
    ] {
        let msgs = query(&mut s, &sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(&sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some(code), "{sql}");
        assert_eq!(field(&e.body, b'M').as_deref(), Some(msg), "{sql}");
        let want = (sql.find(at).unwrap() + 1).to_string();
        assert_eq!(field(&e.body, b'P'), Some(want), "{sql}");
    }
    ok(
        &mut s,
        &format!("CREATE TRIGGER t8 {row} WHEN (NEW.a > 0) EXECUTE FUNCTION tf()"),
    );
    ok(
        &mut s,
        "CREATE TRIGGER t9 BEFORE UPDATE ON dne_t FOR EACH ROW WHEN (OLD.a <> NEW.a) \
         EXECUTE FUNCTION tf()",
    );
    ok(&mut s, "INSERT INTO dne_t VALUES (1)");
    assert_eq!(one(&mut s, "SELECT count(*) FROM dne_t"), "1");
    child.kill().unwrap();
    child.wait().unwrap();
}
