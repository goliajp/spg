//! 9.2.0 — the rows a freeze moved into the cold tier are there after the
//! database is opened again: every statement below answers over them what it
//! answered before, which is what PostgreSQL 18.6 answers. A table loaded from
//! a snapshot said it had none, so a scan left them out and an UPDATE by
//! primary key changed nothing; 9.1.0 left them out of scans too.

use std::path::{Path, PathBuf};

use spg_embedded::{Database, QueryResult};

const SETUP: &[&str] = &[
    "CREATE TABLE p (id int PRIMARY KEY, code int, note text)",
    "INSERT INTO p VALUES (1,10,'a'),(2,20,'b'),(3,10,'c'),(4,NULL,'d'),(5,20,'e'),(6,30,'f')",
    "CREATE TABLE c (id int PRIMARY KEY, pid int REFERENCES p (id), tag text)",
    "INSERT INTO c VALUES (1,1,'x'),(2,3,'y'),(3,5,'z')",
    "CREATE TABLE h (id int PRIMARY KEY, code int)",
    "INSERT INTO h VALUES (1,10),(2,30)",
];

/// What PostgreSQL 18.6 answers over the rows of [`SETUP`].
const READS: &[(&str, &str)] = &[
    (
        "SELECT * FROM p ORDER BY id",
        "1|10|a / 2|20|b / 3|10|c / 4|NULL|d / 5|20|e / 6|30|f",
    ),
    ("SELECT count(*) FROM p", "6"),
    (
        "SELECT count(*), sum(code), min(id), max(note), avg(id) FROM p",
        "6|90|1|f|3.5000000000000000",
    ),
    ("SELECT * FROM p WHERE id = 1", "1|10|a"),
    (
        "SELECT * FROM p WHERE id IN (1, 2, 6) ORDER BY id",
        "1|10|a / 2|20|b / 6|30|f",
    ),
    (
        "SELECT * FROM p WHERE id BETWEEN 2 AND 5 ORDER BY id",
        "2|20|b / 3|10|c / 4|NULL|d / 5|20|e",
    ),
    ("SELECT * FROM p WHERE note = 'b'", "2|20|b"),
    ("SELECT id FROM p WHERE code IS NULL", "4"),
    (
        "SELECT id FROM p WHERE code = 10 AND note > 'a' ORDER BY id",
        "3",
    ),
    ("SELECT id FROM p ORDER BY note DESC LIMIT 3", "6 / 5 / 4"),
    (
        "SELECT id FROM p ORDER BY id DESC LIMIT 3 OFFSET 1",
        "5 / 4 / 3",
    ),
    (
        "SELECT DISTINCT code FROM p ORDER BY code",
        "10 / 20 / 30 / NULL",
    ),
    (
        "SELECT code, count(*) FROM p GROUP BY code ORDER BY code",
        "10|2 / 20|2 / 30|1 / NULL|1",
    ),
    (
        "SELECT id, row_number() OVER (ORDER BY note DESC) FROM p ORDER BY id",
        "1|6 / 2|5 / 3|4 / 4|3 / 5|2 / 6|1",
    ),
    (
        "SELECT p.id, c.tag FROM p LEFT JOIN c ON c.pid = p.id ORDER BY p.id",
        "1|x / 2|NULL / 3|y / 4|NULL / 5|z / 6|NULL",
    ),
    (
        "SELECT h.id, p.id FROM h JOIN p ON p.code = h.code ORDER BY 1, 2",
        "1|1 / 1|3 / 2|6",
    ),
    (
        "SELECT h.id FROM h WHERE EXISTS (SELECT 1 FROM p WHERE p.code = h.code) ORDER BY 1",
        "1 / 2",
    ),
    (
        "SELECT h.id, (SELECT count(*) FROM p WHERE p.code = h.code) FROM h ORDER BY 1",
        "1|2 / 2|1",
    ),
    (
        "SELECT h.id, (SELECT note FROM p WHERE p.id = h.id) FROM h ORDER BY 1",
        "1|a / 2|b",
    ),
    (
        "SELECT id FROM p UNION SELECT id + 100 FROM c ORDER BY 1",
        "1 / 2 / 3 / 4 / 5 / 6 / 101 / 102 / 103",
    ),
    ("SELECT string_agg(note, '' ORDER BY id) FROM p", "abcdef"),
    ("SELECT count(*) FROM p WHERE id >= 1", "6"),
    (
        "SELECT a.id, b.id FROM p a JOIN p b ON a.code = b.code AND a.id < b.id ORDER BY 1, 2",
        "1|3 / 2|5",
    ),
    (
        "SELECT p.id, h.id FROM p FULL JOIN h ON p.id = h.id ORDER BY 1, 2",
        "1|1 / 2|2 / 3|NULL / 4|NULL / 5|NULL / 6|NULL",
    ),
];

/// The same for statements that write.
const WRITES: &[(&str, &str)] = &[
    (
        "INSERT INTO p VALUES (1, 1, 'dup')",
        "ERROR duplicate key value violates unique constraint \"p_pkey\"",
    ),
    (
        "INSERT INTO p VALUES (1, 1, 'dup') ON CONFLICT DO NOTHING",
        "ok 0",
    ),
    (
        "INSERT INTO p VALUES (1, 1, 'dup'), (7, 7, 'g') ON CONFLICT (id) DO NOTHING ;; SELECT * FROM p ORDER BY id",
        "ok 1 ;; 1|10|a / 2|20|b / 3|10|c / 4|NULL|d / 5|20|e / 6|30|f / 7|7|g",
    ),
    (
        "INSERT INTO p VALUES (1, 11, 'up') ON CONFLICT (id) DO UPDATE SET code = excluded.code ;; SELECT * FROM p ORDER BY id",
        "ok 1 ;; 1|11|a / 2|20|b / 3|10|c / 4|NULL|d / 5|20|e / 6|30|f",
    ),
    (
        "INSERT INTO p SELECT id + 10, code, note FROM p ;; SELECT count(*), sum(id) FROM p",
        "ok 6 ;; 12|102",
    ),
    (
        "UPDATE p SET note = 'A' WHERE id = 1 ;; SELECT * FROM p ORDER BY id",
        "ok 1 ;; 1|10|A / 2|20|b / 3|10|c / 4|NULL|d / 5|20|e / 6|30|f",
    ),
    (
        "UPDATE p SET note = 'A' WHERE id IN (1, 2, 6) ;; SELECT * FROM p ORDER BY id",
        "ok 3 ;; 1|10|A / 2|20|A / 3|10|c / 4|NULL|d / 5|20|e / 6|30|A",
    ),
    (
        "UPDATE p SET code = 0 WHERE id < 4 ;; SELECT * FROM p ORDER BY id",
        "ok 3 ;; 1|0|a / 2|0|b / 3|0|c / 4|NULL|d / 5|20|e / 6|30|f",
    ),
    (
        "UPDATE p SET note = 'X' WHERE code = 10 ;; SELECT * FROM p ORDER BY id",
        "ok 2 ;; 1|10|X / 2|20|b / 3|10|X / 4|NULL|d / 5|20|e / 6|30|f",
    ),
    (
        "UPDATE p SET note = 'X' ;; SELECT * FROM p ORDER BY id",
        "ok 6 ;; 1|10|X / 2|20|X / 3|10|X / 4|NULL|X / 5|20|X / 6|30|X",
    ),
    (
        "UPDATE p SET note = 'A' WHERE id = 1 RETURNING * ;; SELECT count(*) FROM p",
        "1|10|A ;; 6",
    ),
    (
        "UPDATE p SET note = h.id::text FROM h WHERE h.id = p.id ;; SELECT * FROM p ORDER BY id",
        "ok 2 ;; 1|10|1 / 2|20|2 / 3|10|c / 4|NULL|d / 5|20|e / 6|30|f",
    ),
    (
        "UPDATE p SET id = 100 WHERE id = 2 ;; SELECT * FROM p ORDER BY id",
        "ok 1 ;; 1|10|a / 3|10|c / 4|NULL|d / 5|20|e / 6|30|f / 100|20|b",
    ),
    (
        "UPDATE p SET id = 2 WHERE id = 6",
        "ERROR duplicate key value violates unique constraint \"p_pkey\"",
    ),
    (
        "BEGIN ;; UPDATE p SET note = 'A' WHERE id = 1 ;; DELETE FROM p WHERE id = 4 ;; COMMIT ;; SELECT * FROM p ORDER BY id",
        "ok ;; ok 1 ;; ok 1 ;; ok ;; 1|10|A / 2|20|b / 3|10|c / 5|20|e / 6|30|f",
    ),
    (
        "BEGIN ;; UPDATE p SET note = 'A' WHERE id = 1 ;; SAVEPOINT s ;; DELETE FROM p WHERE id = 4 ;; UPDATE p SET note = 'Z' WHERE code = 10 ;; ROLLBACK TO s ;; COMMIT ;; SELECT * FROM p ORDER BY id",
        "ok ;; ok 1 ;; ok ;; ok 1 ;; ok 2 ;; ok ;; ok ;; 1|10|A / 2|20|b / 3|10|c / 4|NULL|d / 5|20|e / 6|30|f",
    ),
    (
        "DELETE FROM p WHERE id = 2 ;; SELECT * FROM p ORDER BY id",
        "ok 1 ;; 1|10|a / 3|10|c / 4|NULL|d / 5|20|e / 6|30|f",
    ),
    ("DELETE FROM p WHERE id = 2 RETURNING id, note", "2|b"),
    (
        "DELETE FROM p WHERE code IS NULL ;; SELECT * FROM p ORDER BY id",
        "ok 1 ;; 1|10|a / 2|20|b / 3|10|c / 5|20|e / 6|30|f",
    ),
    (
        "DELETE FROM p WHERE note = 'f' OR note = 'b' ;; SELECT * FROM p ORDER BY id",
        "ok 2 ;; 1|10|a / 3|10|c / 4|NULL|d / 5|20|e",
    ),
    (
        "DELETE FROM p USING h WHERE h.id = p.id AND h.id = 2 ;; SELECT * FROM p ORDER BY id",
        "ok 1 ;; 1|10|a / 3|10|c / 4|NULL|d / 5|20|e / 6|30|f",
    ),
    ("DELETE FROM c ;; SELECT count(*) FROM c", "ok 3 ;; 0"),
    (
        "DELETE FROM p WHERE id = 1",
        "ERROR update or delete on table \"p\" violates foreign key constraint \"c_pid_fkey\" on table \"c\"",
    ),
    (
        "DELETE FROM p WHERE code = 10",
        "ERROR update or delete on table \"p\" violates foreign key constraint \"c_pid_fkey\" on table \"c\"",
    ),
    (
        "UPDATE p SET id = 50 WHERE id = 3",
        "ERROR update or delete on table \"p\" violates foreign key constraint \"c_pid_fkey\" on table \"c\"",
    ),
    (
        "INSERT INTO c VALUES (4, 2, 'w') ;; SELECT * FROM c ORDER BY id",
        "ok 1 ;; 1|1|x / 2|3|y / 3|5|z / 4|2|w",
    ),
    (
        "INSERT INTO c VALUES (4, 99, 'w')",
        "ERROR insert or update on table \"c\" violates foreign key constraint \"c_pid_fkey\"",
    ),
    (
        "UPDATE c SET pid = 4 WHERE id = 3 ;; SELECT * FROM c ORDER BY id",
        "ok 1 ;; 1|1|x / 2|3|y / 3|4|z",
    ),
    (
        "UPDATE p SET note = 'A' WHERE id = 1 ;; UPDATE p SET note = 'AA' WHERE id = 1 ;; DELETE FROM c WHERE id = 1 ;; DELETE FROM p WHERE id = 1 ;; SELECT * FROM p ORDER BY id",
        "ok 1 ;; ok 1 ;; ok 1 ;; ok 1 ;; 2|20|b / 3|10|c / 4|NULL|d / 5|20|e / 6|30|f",
    ),
    (
        "DELETE FROM p WHERE id = 4 ;; INSERT INTO p VALUES (4, 4, 'new') ;; SELECT * FROM p ORDER BY id",
        "ok 1 ;; ok 1 ;; 1|10|a / 2|20|b / 3|10|c / 4|4|new / 5|20|e / 6|30|f",
    ),
    (
        "ALTER TABLE h ADD FOREIGN KEY (id) REFERENCES p (id) ;; DELETE FROM h WHERE id = 1 ;; SELECT count(*) FROM h",
        "ok ;; ok 1 ;; 1",
    ),
    (
        "CREATE TABLE lg (t text) ;; CREATE FUNCTION f() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO lg VALUES (TG_OP || OLD.id); RETURN OLD; END $$ ;; CREATE TRIGGER tg AFTER DELETE ON c FOR EACH ROW EXECUTE FUNCTION f() ;; DELETE FROM c WHERE id = 1 ;; DELETE FROM c WHERE tag = 'y' ;; SELECT * FROM lg",
        "ok ;; ok ;; ok ;; ok 1 ;; ok 1 ;; DELETE1 / DELETE2",
    ),
    (
        "DELETE FROM p WHERE id NOT IN (SELECT pid FROM c) ;; SELECT * FROM p ORDER BY id",
        "ok 3 ;; 1|10|a / 3|10|c / 5|20|e",
    ),
    (
        "DELETE FROM c WHERE ctid NOT IN (SELECT min(ctid) FROM c GROUP BY pid)",
        "ok 0",
    ),
    (
        "CREATE INDEX p_code ON p (code) ;; UPDATE p SET note = 'U' WHERE code = 10 ;; SELECT * FROM p ORDER BY id",
        "ok ;; ok 2 ;; 1|10|U / 2|20|b / 3|10|U / 4|NULL|d / 5|20|e / 6|30|f",
    ),
    (
        "CREATE INDEX c_tag ON c (tag) ;; DELETE FROM c WHERE tag = 'y' ;; SELECT * FROM c ORDER BY id",
        "ok ;; ok 1 ;; 1|1|x / 3|5|z",
    ),
];

/// And for DDL, TRUNCATE, cursors and blocks.
const OTHERS: &[(&str, &str)] = &[
    (
        "CREATE TABLE q AS SELECT * FROM p ;; SELECT * FROM q ORDER BY id",
        "ok ;; 1|10|a / 2|20|b / 3|10|c / 4|NULL|d / 5|20|e / 6|30|f",
    ),
    (
        "CREATE INDEX p_up ON p (upper(note)) ;; SELECT id FROM p WHERE upper(note) = 'B'",
        "ok ;; 2",
    ),
    (
        "ALTER TABLE p RENAME COLUMN note TO n ;; SELECT n FROM p ORDER BY id",
        "ok ;; a / b / c / d / e / f",
    ),
    (
        "ALTER TABLE p RENAME TO pp ;; SELECT id FROM pp ORDER BY id",
        "ok ;; 1 / 2 / 3 / 4 / 5 / 6",
    ),
    (
        "ALTER TABLE c ADD FOREIGN KEY (id) REFERENCES h (id)",
        "ERROR insert or update on table \"c\" violates foreign key constraint \"c_id_fkey\"",
    ),
    (
        "TRUNCATE c ;; SELECT count(*) FROM c ;; INSERT INTO c VALUES (1, 1, 'n') ;; SELECT * FROM c",
        "ok ;; 0 ;; ok 1 ;; 1|1|n",
    ),
    (
        "TRUNCATE p, c ;; SELECT * FROM p ;; INSERT INTO p VALUES (1, 1, 'n') ;; SELECT * FROM p",
        "ok ;;  ;; ok 1 ;; 1|1|n",
    ),
    (
        "TRUNCATE p",
        "ERROR cannot truncate a table referenced in a foreign key constraint",
    ),
    (
        "DROP TABLE c ;; DELETE FROM p WHERE id = 1 ;; SELECT id FROM p ORDER BY id",
        "ok ;; ok 1 ;; 2 / 3 / 4 / 5 / 6",
    ),
    (
        "BEGIN ;; DECLARE k CURSOR FOR SELECT id, note FROM p WHERE code = 10 ;; FETCH 1 FROM k ;; FETCH 5 FROM k ;; COMMIT",
        "ok ;; ok ;; 1|a ;; 3|c ;; ok",
    ),
    (
        "BEGIN ;; DECLARE k SCROLL CURSOR FOR SELECT id FROM p ORDER BY id ;; FETCH LAST FROM k ;; FETCH FIRST FROM k ;; COMMIT",
        "ok ;; ok ;; 6 ;; 1 ;; ok",
    ),
    (
        "DO $$ BEGIN UPDATE p SET note = 'D' WHERE id = 1; DELETE FROM p WHERE note = 'd'; END $$ ;; SELECT * FROM p ORDER BY id",
        "ok ;; 1|10|D / 2|20|b / 3|10|c / 5|20|e / 6|30|f",
    ),
    ("SELECT id, note FROM p WHERE note = 'a' FOR UPDATE", "1|a"),
    (
        "CREATE MATERIALIZED VIEW mv AS SELECT id, note FROM p ;; SELECT count(*) FROM mv",
        "ok ;; 6",
    ),
    (
        "SELECT code, array_agg(id ORDER BY id) FROM p GROUP BY code HAVING count(*) > 1 ORDER BY code",
        "10|{1,3} / 20|{2,5}",
    ),
];

/// A copy of `from`, as a process that was killed leaves it.
fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_name().to_string_lossy().ends_with(".lock") {
            continue;
        }
        if entry.path().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
        }
    }
}

fn open(dir: &Path) -> Database {
    Database::open_path(dir.join("d.spgdb")).unwrap()
}

/// [`SETUP`] in `dir`, with rows 1 to 4 of `p` and 1 and 2 of `c` frozen
/// and a checkpoint taken.
fn frozen(dir: &Path) -> Database {
    let mut db = open(dir);
    for sql in SETUP {
        db.execute(sql).unwrap();
    }
    for (table, index) in [("p", "p_pkey"), ("p", "p_pkey"), ("c", "c_pkey")] {
        db.freeze_oldest_to_cold(table, index, 2).unwrap();
    }
    db.checkpoint().unwrap();
    db
}

fn run(db: &mut Database, sql: &str) -> String {
    let counted = ["INSERT", "UPDATE", "DELETE"]
        .iter()
        .any(|w| sql.starts_with(w));
    match db.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => {
            let cell = |v: &spg_storage::Value<'_>| {
                if v.is_null() {
                    "NULL".to_owned()
                } else {
                    spg_engine::eval::value_to_text(v)
                }
            };
            let row = |r: &spg_storage::Row<'_>| {
                let cells: Vec<_> = r.values.iter().map(cell).collect();
                cells.join("|")
            };
            rows.iter().map(row).collect::<Vec<_>>().join(" / ")
        }
        Ok(QueryResult::CommandOk { affected, .. }) if counted => format!("ok {affected}"),
        Ok(_) => "ok".into(),
        Err(e) => format!("ERROR {e}"),
    }
}

fn state(db: &mut Database) -> [String; 3] {
    ["p", "c", "h"].map(|t| run(db, &format!("SELECT * FROM {t} ORDER BY 1")))
}

/// The answers to `case` that are not PostgreSQL's.
fn wrong(db: &mut Database, (statements, want): (&str, &str), when: &str) -> Vec<String> {
    let each = statements.split(" ;; ").zip(want.split(" ;; "));
    each.filter_map(|(sql, want)| {
        let got = run(db, sql);
        let same = match want.strip_prefix("ERROR ") {
            Some(message) => got.starts_with("ERROR ") && got.contains(message),
            None => got == want,
        };
        (!same).then(|| format!("{when}: {sql}\n  got  {got}\n  want {want}"))
    })
    .collect()
}

/// Runs each case on a table frozen in this process and on one opened again,
/// and reads what each left once more from its log and from its snapshot.
fn check(cases: &[(&str, &str)], reads_log: bool) {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().join("base");
    std::fs::create_dir_all(&base).unwrap();
    drop(frozen(&base));
    let mut failed = Vec::new();
    for (n, case) in cases.iter().enumerate() {
        let dir = |what: &str| -> PathBuf {
            let dir = root.path().join(format!("{n}-{what}"));
            std::fs::create_dir_all(&dir).unwrap();
            dir
        };
        let live = dir("live");
        failed.extend(wrong(&mut frozen(&live), *case, "before"));
        let again = dir("again");
        copy_tree(&base, &again);
        let mut db = open(&again);
        failed.extend(wrong(&mut db, *case, "reopened"));
        let left = state(&mut db);
        let killed = dir("killed");
        copy_tree(&again, &killed);
        drop(db);
        if reads_log && state(&mut open(&killed)) != left {
            failed.push(format!("read from the log after: {}", case.0));
        }
        if state(&mut open(&again)) != left {
            failed.push(format!("read from the snapshot after: {}", case.0));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

#[test]
fn reads_find_the_frozen_rows_after_a_reopen() {
    check(READS, true);
}

#[test]
fn writes_reach_the_frozen_rows_after_a_reopen() {
    check(WRITES, true);
}

/// TRUNCATE is not in the embedded log, for any table.
#[test]
fn other_statements_reach_the_frozen_rows_after_a_reopen() {
    let (truncates, rest): (Vec<_>, Vec<_>) =
        (OTHERS.iter().copied()).partition(|(sql, _)| sql.starts_with("TRUNCATE"));
    check(&truncates, false);
    check(&rest, true);
}

/// The order without ORDER BY is the heap's: frozen rows come last. A cursor
/// over such a table reads them, and no longer knows the row it is on.
#[test]
fn an_unordered_cursor_reads_the_frozen_rows() {
    let root = tempfile::tempdir().unwrap();
    drop(frozen(root.path()));
    let mut db = open(root.path());
    for sql in ["BEGIN", "DECLARE k CURSOR FOR SELECT id, note FROM p"] {
        assert_eq!(run(&mut db, sql), "ok");
    }
    let all = "5|e / 6|f / 1|a / 2|b / 3|c / 4|d";
    assert_eq!(run(&mut db, "SELECT id, note FROM p"), all);
    assert_eq!(run(&mut db, "FETCH ALL FROM k"), all);
    let refused = run(&mut db, "UPDATE p SET note = 'K' WHERE CURRENT OF k");
    assert!(refused.starts_with("ERROR "), "{refused}");
}

/// What a table knows of its cold rows comes with it into a transaction's
/// copy and out of a rolled back one.
#[test]
fn a_transaction_after_a_reopen_reads_and_gives_back_the_frozen_rows() {
    let root = tempfile::tempdir().unwrap();
    drop(frozen(root.path()));
    let mut db = open(root.path());
    let before = state(&mut db);
    for write in ["DELETE FROM c", "TRUNCATE c", "UPDATE p SET note = 'z'"] {
        assert_eq!(run(&mut db, "BEGIN"), "ok");
        assert_eq!(state(&mut db), before);
        assert!(run(&mut db, write).starts_with("ok"), "{write}");
        assert_ne!(state(&mut db), before);
        assert_eq!(run(&mut db, "ROLLBACK"), "ok");
        assert_eq!(state(&mut db), before, "{write}");
    }
}
