use crate::e2e_mysql_session_replay_920::{
    MYSQL, SESSION, Scratch, TEXT, TX, TX_PARTS, crash_reads_the_same, open, records, run,
};

fn replay_update(sql_mode: &str, update: &str, transaction: bool) {
    let s = Scratch::new("mysql-wal-lexing");
    let path = s.db();
    let mut db = open(&path);
    run(
        &mut db,
        &[
            r#"CREATE TABLE k (a int, "col`;suffix" text)"#,
            "INSERT INTO k VALUES (1, 'one'), (2, 'two')",
            sql_mode,
        ],
    );
    if transaction {
        run(&mut db, &["BEGIN"]);
    }
    run(&mut db, &[update, "UPDATE k SET a = 3 WHERE a = 2"]);
    if transaction {
        run(&mut db, &["COMMIT"]);
    }
    let log = records(&path);
    let (tag, gap) = if transaction { (TX, 1) } else { (TEXT, 2) };
    assert!(log.windows(gap + 1).any(|records| {
        records[0].0 == SESSION
            && records[gap].0 == tag
            && records[gap].1.starts_with(update.as_bytes())
    }));
    crash_reads_the_same(
        db,
        &path,
        &["SELECT a, `col``;suffix` FROM k ORDER BY a"],
        &["1|changed\n3|two"],
    );
}

const BACKTICKS: &str = "UPDATE k SET `col``;suffix` = 'changed' WHERE a = 1";
const HASH: &str =
    "UPDATE k # an inline comment; not a separator\nSET \"col`;suffix\" = 'changed' WHERE a = 1";
const NO_ESCAPES: &str = "SET sql_mode = 'ANSI_QUOTES,NO_BACKSLASH_ESCAPES'";

#[test]
fn backtick_identifier_in_autocommit_sql() {
    replay_update(MYSQL, BACKTICKS, false);
}

#[test]
fn backtick_identifier_in_transaction_sql() {
    replay_update(MYSQL, BACKTICKS, true);
}

#[test]
fn hash_comment_in_autocommit_sql_without_backslash_escapes() {
    replay_update(NO_ESCAPES, HASH, false);
}

#[test]
fn hash_comment_in_transaction_sql_without_backslash_escapes() {
    replay_update(NO_ESCAPES, HASH, true);
}

fn trailing_line_comment(comment: &str, mixed: bool) {
    let s = Scratch::new("wal-comment-boundary");
    let path = s.db();
    let mut db = open(&path);
    run(&mut db, &["CREATE TABLE k (a int)", MYSQL, "BEGIN"]);
    run(
        &mut db,
        &[
            &format!("INSERT INTO k VALUES (1) {comment} trailing comment"),
            "INSERT INTO k VALUES (2)",
        ],
    );
    if mixed {
        let prepared = db.prepare("INSERT INTO k VALUES ($1)").unwrap();
        db.execute_prepared(&prepared, &[spg_embedded::Value::Int(3)])
            .unwrap();
    }
    run(&mut db, &["COMMIT"]);
    let log = records(&path);
    let tag = if mixed { TX_PARTS } else { TX };
    let rows = if mixed { "1\n2\n3" } else { "1\n2" };
    crash_reads_the_same(db, &path, &["SELECT a FROM k ORDER BY a"], &[rows]);
    let separator = b"trailing comment\n;\n";
    assert!(log.iter().any(|(kind, sql)| {
        *kind == tag && sql.windows(separator.len()).any(|bytes| bytes == separator)
    }));
}

#[test]
fn a_hash_comment_at_end_of_statement_keeps_the_transaction_separator() {
    trailing_line_comment("#", false);
}

#[test]
fn a_dash_comment_at_end_of_statement_keeps_the_transaction_part_separator() {
    trailing_line_comment("--", true);
}
