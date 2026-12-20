//! 9.2.0 — a record holding a MySQL zero date reaches no PostgreSQL client:
//! stored as text or JSON it would come back as plain text that no later
//! read refuses, and a result column that mixes records with text or
//! numbers was judged by its type or its first value.

use crate::e2e_error_position_900::query;
use crate::e2e_mysql_zero_dates_pg_920::{outcome, server};
use crate::e2e_mysqlwire_query::{exec_ok, query_rows};
use crate::e2e_table_locks_920::{ok, q, unique_dir};

fn refused(e: &str, sql: &str) {
    assert!(e.starts_with("22008 MySQL zero date"), "{sql}: {e}");
}

/// `sql` and what it answered, unless that was the refusal.
fn unrefused(pg: &mut std::net::TcpStream, sql: &str) -> Option<String> {
    match q(pg, sql) {
        Err(e) if e.starts_with("22008 MySQL zero date") => None,
        other => Some(format!("{sql}: {other:?}")),
    }
}

/// Every statement is refused and leaves its target as it was.
#[test]
fn a_record_is_not_stored_as_text_or_json() {
    let dir = unique_dir();
    let (_guard, _my, mut pg) = server(&dir);
    ok(&mut pg, "CREATE TABLE keep (r z)");
    ok(&mut pg, "CREATE TABLE notes (txt text)");
    ok(&mut pg, "INSERT INTO keep SELECT z FROM z WHERE id = 1");
    let mut wrong = Vec::new();
    for sql in [
        "INSERT INTO keep SELECT z FROM z WHERE id = 2",
        "INSERT INTO notes(txt) SELECT z FROM z WHERE id = 2 RETURNING txt",
        "UPDATE keep SET r = z FROM z WHERE z.id = 2",
        "CREATE TABLE k AS SELECT z FROM z",
        "CREATE MATERIALIZED VIEW m AS SELECT z FROM z",
    ] {
        wrong.extend(unrefused(&mut pg, sql));
    }
    let left = "SELECT (SELECT string_agg((r).id::text, ' ') FROM keep), \
                (SELECT count(*) FROM notes), \
                (SELECT count(*) FROM pg_class WHERE relname IN ('k', 'm'))";
    assert_eq!(
        (wrong, ok(&mut pg, left)),
        (vec![], vec!["1|0|0".to_string()])
    );
    // a row without one is stored
    ok(&mut pg, "CREATE TABLE k AS SELECT z FROM z WHERE id = 1");
    assert_eq!(ok(&mut pg, "SELECT count(*) FROM k"), ["1"]);
}

#[test]
fn a_trigger_stores_no_record_as_text() {
    let dir = unique_dir();
    let (_guard, mut my, mut pg) = server(&dir);
    ok(&mut pg, "CREATE TABLE notes (txt text)");
    ok(
        &mut pg,
        "CREATE FUNCTION told() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
         NEW.txt := (SELECT z FROM z WHERE id = 2); RETURN NEW; END $$",
    );
    ok(
        &mut pg,
        "CREATE TRIGGER told BEFORE INSERT ON notes FOR EACH ROW EXECUTE FUNCTION told()",
    );
    let sql = "INSERT INTO notes VALUES ('x')";
    refused(&q(&mut pg, sql).expect_err(sql), sql);
    assert_eq!(ok(&mut pg, "SELECT count(*) FROM notes"), ["0"]);
    // a column the zero date reaches only as its text
    exec_ok(&mut my, "CREATE TABLE db (id int, d date, b blob)");
    exec_ok(&mut my, "INSERT INTO db VALUES (1, '0000-00-00', NULL)");
    ok(
        &mut pg,
        "CREATE FUNCTION as_bytes() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
         NEW.b := NEW.d; RETURN NEW; END $$",
    );
    ok(
        &mut pg,
        "CREATE TRIGGER as_bytes BEFORE UPDATE ON db FOR EACH ROW EXECUTE FUNCTION as_bytes()",
    );
    let sql = "UPDATE db SET id = 2";
    refused(&q(&mut pg, sql).expect_err(sql), sql);
    let rows = query_rows(&mut my, "SELECT id, b FROM db");
    assert_eq!(rows, [[Some("1".into()), None]]);
    // a date column takes the zero date itself, which nothing reads here
    exec_ok(&mut my, "CREATE TABLE dd (id int, d date)");
    exec_ok(&mut my, "INSERT INTO dd VALUES (1, '0000-00-00')");
    ok(
        &mut pg,
        "CREATE FUNCTION kept() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
         NEW.d := OLD.d; RETURN NEW; END $$",
    );
    ok(
        &mut pg,
        "CREATE TRIGGER kept BEFORE UPDATE ON dd FOR EACH ROW EXECUTE FUNCTION kept()",
    );
    ok(&mut pg, "UPDATE dd SET id = 2");
    let rows = query_rows(&mut my, "SELECT id, d FROM dd");
    assert_eq!(rows, [[Some("2".into()), Some("0000-00-00".into())]]);
}

const MIXED: [&str; 2] = [
    "CASE WHEN id = 2 THEN z ELSE 'none' END",
    "CASE WHEN id = 2 THEN z ELSE 1 END",
];

/// Every statement is refused; the UPDATE takes its write back.
#[test]
fn every_value_of_a_mixed_column_is_judged() {
    let dir = unique_dir();
    let (_guard, _my, mut pg) = server(&dir);
    let mut copies = Vec::new();
    for item in MIXED {
        copies.push(format!("COPY (SELECT {item} FROM z ORDER BY id) TO STDOUT"));
        copies.push(format!(
            "COPY (SELECT c FROM (SELECT {item} AS c FROM z ORDER BY id) s) TO STDOUT"
        ));
    }
    // text and a bare record do not unite: the record comes in a text CASE
    copies.push(
        "COPY (SELECT 'a'::text AS c UNION ALL \
         SELECT CASE WHEN id = 2 THEN z ELSE 'none' END FROM z) TO STDOUT"
            .to_string(),
    );
    let mut wrong = Vec::new();
    for sql in &copies {
        let msgs = query(&mut pg, sql);
        let (rows, e, done) = outcome(&msgs);
        let sent = msgs.iter().any(|m| m.ty == b'H');
        if done
            || sent
            || !e
                .as_deref()
                .unwrap_or("")
                .starts_with("22008 MySQL zero date")
        {
            wrong.push(format!(
                "{sql}: {rows} rows, {e:?}, done {done}, sent {sent}"
            ));
        }
    }
    for item in MIXED {
        let item = item.replace("= 2", "= 12");
        let sql = format!("UPDATE z SET id = id + 10 RETURNING {item}");
        wrong.extend(unrefused(&mut pg, &sql));
    }
    let ids = ok(&mut pg, "SELECT id FROM z ORDER BY id");
    assert_eq!(
        (wrong, ids),
        (
            Vec::<String>::new(),
            vec!["1", "2", "3"].into_iter().map(String::from).collect()
        )
    );
}
