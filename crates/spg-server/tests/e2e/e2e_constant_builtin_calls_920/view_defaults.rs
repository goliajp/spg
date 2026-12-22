//! PostgreSQL 18.6 refuses `ALTER VIEW … SET DEFAULT cash_words(7)` itself;
//! a view column default made now is checked like a client's own call
//! wherever a statement takes it, on each kind of view a write reaches.

use crate::e2e_copy_903::rows;
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{at, refused};
use crate::e2e_table_locks_920::{ok, unique_dir};

const SETUP: &[&str] = &[
    "CREATE TABLE vt (a int PRIMARY KEY, w text)",
    "INSERT INTO vt VALUES (0, 'x')",
    "CREATE VIEW uv AS SELECT a, w FROM vt",
    "CREATE VIEW tv AS SELECT a, w FROM vt",
    "CREATE FUNCTION tvf() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
     IF TG_OP = 'INSERT' THEN INSERT INTO vt VALUES (NEW.a, NEW.w); \
     ELSE UPDATE vt SET w = NEW.w WHERE a = OLD.a; END IF; RETURN NEW; END $$",
    "CREATE TRIGGER tvt INSTEAD OF INSERT OR UPDATE ON tv FOR EACH ROW EXECUTE FUNCTION tvf()",
    "CREATE VIEW rv AS SELECT a, w FROM vt",
    "CREATE RULE rvi AS ON INSERT TO rv DO INSTEAD INSERT INTO vt VALUES (NEW.a, NEW.w)",
    "CREATE RULE rvu AS ON UPDATE TO rv DO INSTEAD UPDATE vt SET w = NEW.w WHERE a = OLD.a",
];

const GONE: (&str, &str) = ("42883", "function cash_words(integer) does not exist");

/// Each way a statement takes a view's defaults, `{v}` for the view.
const TAKES: &[&str] = &[
    "INSERT INTO {v}(a) VALUES (1)",
    "INSERT INTO {v} VALUES (1, DEFAULT)",
    "INSERT INTO {v}(a) SELECT 1",
    "UPDATE {v} SET w = DEFAULT",
    "INSERT INTO {v} VALUES (0, 'y') ON CONFLICT (a) DO UPDATE SET w = DEFAULT",
    "MERGE INTO {v} USING (SELECT 0 AS a) s ON {v}.a = s.a WHEN MATCHED THEN UPDATE SET w = DEFAULT",
    "MERGE INTO {v} USING (SELECT 5 AS a) s ON {v}.a = s.a \
     WHEN NOT MATCHED THEN INSERT (a) VALUES (s.a)",
];

#[test]
fn a_view_column_default_made_now_is_refused_where_it_is_taken() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in SETUP {
        ok(&mut s, sql);
    }
    for view in ["uv", "tv", "rv"] {
        let set = format!("ALTER VIEW {view} ALTER COLUMN w SET DEFAULT cash_words(7)");
        ok(&mut s, &set);
        for take in TAKES {
            let sql = take.replace("{v}", view);
            let (code, message, position) = refused(&mut s, &sql);
            assert_eq!((code.as_str(), message.as_str()), GONE, "{sql}");
            // never into text the client did not write
            if let Some(p) = position {
                assert_eq!(p, at(&sql, "DEFAULT"), "{sql}");
            }
        }
    }
    // a MERGE's own call, as PostgreSQL 18.6 points at it
    for sql in [
        "MERGE INTO vt USING (SELECT 0 AS a) s ON vt.a = s.a WHEN MATCHED THEN UPDATE SET w = cash_words(7)",
        "MERGE INTO vt USING (SELECT 5 AS a) s ON vt.a = s.a \
         WHEN NOT MATCHED THEN INSERT (a, w) VALUES (s.a, cash_words(7))",
    ] {
        let (code, message, position) = refused(&mut s, sql);
        assert_eq!((code.as_str(), message.as_str()), GONE, "{sql}");
        assert_eq!(position, Some(at(sql, "cash_words")), "{sql}");
    }
    assert_eq!(rows(&mut s, "SELECT a, w FROM vt"), "0|x\n");
}
