//! 9.2.0 — what a MySQL trigger's body may name, and what it runs under.
//! A column NEW or OLD lacks, or OLD in an INSERT trigger, is refused as
//! the trigger is made wherever the body names it; SPG found it only
//! outside CASE, IS NULL, CAST, LIKE, IN and subqueries. The body runs
//! under the sql_mode, character set and collation the trigger was made
//! under, whatever the statement that fires it, its `IGNORE` included, is
//! under. Clauses of PostgreSQL's CREATE TRIGGER are no part of MySQL's,
//! and a foreign key's action fires no trigger there. Expected answers are
//! MySQL 9.7.4's.

use spg_engine::{Engine, QueryResult};

fn mysql(setup: &[&str]) -> Engine {
    let mut e = Engine::new().with_clock(|| 1_797_264_903_120_000);
    e.set_mysql_wire_session();
    run(&mut e, setup);
    e
}

fn run(e: &mut Engine, sqls: &[&str]) {
    for sql in sqls {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
}

fn rows(e: &mut Engine, sql: &str) -> Vec<Vec<String>> {
    match e.execute(sql).unwrap() {
        QueryResult::Rows { rows, .. } => (rows.iter())
            .map(|r| (r.values.iter().map(spg_engine::eval::value_to_text)).collect())
            .collect(),
        other => panic!("{other:?}"),
    }
}

fn refused(e: &mut Engine, sql: &str) -> String {
    let err = match e.execute(sql) {
        Ok(_) => panic!("{sql}: accepted"),
        Err(err) => err.to_string(),
    };
    let kinds = ["unsupported: ", "eval: "];
    let words = kinds.iter().find_map(|k| err.strip_prefix(k));
    String::from(words.unwrap_or(&err))
}

const T: &str = "CREATE TABLE t (id int primary key, n int, s varchar(40))";

#[test]
fn a_column_neither_row_has_is_refused_wherever_the_body_names_it() {
    let mut e = mysql(&[T, "CREATE TABLE o (zz int, q int)"]);
    for body in [
        "case when R is null then 'n' end",
        "case R when 1 then 2 end",
        "case 1 when R then 2 end",
        "case when true then 1 else R end",
        "R is null",
        "cast(R as char)",
        "R like 'a%'",
        "R in (1, 2)",
        "1 in (2, R)",
        "R between 1 and 2",
        "not R",
        "-R",
        "if(R is null, 1, 2)",
        "concat('a', R)",
        "R regexp 'a'",
        "extract(year from R)",
        "(select R)",
        "(select count(*) from o where q = R)",
        "exists (select 1 from o where q = R)",
        "R in (select q from o)",
        "(select q from o order by R limit 1)",
    ] {
        for (row, error) in [
            ("OLD.n", "There is no OLD row in on INSERT trigger"),
            ("OLD.zz", "There is no OLD row in on INSERT trigger"),
            ("NEW.zz", "Unknown column 'zz' in 'NEW'"),
        ] {
            let value = body.replace('R', row);
            let sql =
                format!("CREATE TRIGGER x BEFORE INSERT ON t FOR EACH ROW SET NEW.s = {value}");
            assert_eq!(refused(&mut e, &sql), error, "{sql}");
        }
    }
    // a subquery's own columns are its own
    run(
        &mut e,
        &[
            "INSERT INTO o VALUES (7, 1)",
            "CREATE TRIGGER x BEFORE INSERT ON t FOR EACH ROW \
             SET NEW.s = (select max(zz) from o where q = NEW.id)",
            "INSERT INTO t (id) VALUES (1)",
        ],
    );
    assert_eq!(rows(&mut e, "SELECT s FROM t"), [["7"]]);
}

#[test]
fn a_body_runs_under_the_triggers_sql_mode() {
    let mut e = mysql(&[
        T,
        "CREATE TRIGGER x BEFORE INSERT ON t FOR EACH ROW SET NEW.n = 1/0",
        "SET sql_mode = ''",
    ]);
    for sql in [
        "INSERT INTO t (id) VALUES (1)",
        "INSERT INTO t (id, n) SELECT 3, 4",
        "INSERT IGNORE INTO t (id) VALUES (1)",
        "REPLACE INTO t (id) VALUES (1)",
    ] {
        assert_eq!(refused(&mut e, sql), "Division by 0", "{sql}");
    }
    run(
        &mut e,
        &[
            "DROP TRIGGER x",
            "CREATE TRIGGER x BEFORE INSERT ON t FOR EACH ROW \
             SET NEW.n = 'abc' + 1, NEW.n = if(NEW.n = 1, 1/0, 5), \
             NEW.s = concat(@@sql_mode, repeat('x', 50))",
            "SET sql_mode = DEFAULT",
            "INSERT INTO t (id) VALUES (10)",
        ],
    );
    assert_eq!(e.mysql_statement_warning_count(), 0);
    assert_eq!(
        rows(&mut e, "SELECT n, s = repeat('x', 40) FROM t"),
        [["NULL", "true"]]
    );
    // the statement's own expressions stay under its own
    assert_eq!(
        refused(&mut e, "INSERT INTO t (id, n) VALUES (11, 1/0)"),
        "Division by 0"
    );
    run(
        &mut e,
        &[
            "DROP TRIGGER x",
            "SET sql_mode = 'STRICT_ALL_TABLES'",
            "CREATE TRIGGER x BEFORE INSERT ON t FOR EACH ROW SET NEW.n = 1/0",
            "SET sql_mode = DEFAULT",
            // strict, but not for a division by zero
            "INSERT INTO t (id) VALUES (11)",
            "DROP TRIGGER x",
            "CREATE TRIGGER x BEFORE UPDATE ON t FOR EACH ROW SET NEW.n = 'abc'",
        ],
    );
    assert_eq!(
        refused(&mut e, "UPDATE IGNORE t SET s = 'y'"),
        "Incorrect integer value: 'abc' for column 'n' at row 1"
    );
}

#[test]
fn two_triggers_of_one_table_keep_their_own_settings() {
    let mut e = mysql(&[
        T,
        "SET sql_mode = 'ANSI_QUOTES', collation_connection = 'utf8mb4_bin'",
        "CREATE TRIGGER a BEFORE INSERT ON t FOR EACH ROW SET NEW.s = concat(@@sql_mode, 'a' = 'A')",
        "SET sql_mode = '', collation_connection = 'utf8mb4_0900_ai_ci'",
        "CREATE TRIGGER b BEFORE INSERT ON t FOR EACH ROW \
         SET NEW.s = concat(NEW.s, '|', @@sql_mode, 'a' = 'A', (SELECT count(*) FROM t))",
        "SET sql_mode = 'STRICT_ALL_TABLES'",
        "INSERT INTO t (id) VALUES (1), (2)",
    ]);
    assert_eq!(
        rows(&mut e, "SELECT s FROM t ORDER BY id"),
        [["ANSI_QUOTES0|10"], ["ANSI_QUOTES0|11"]]
    );
}

#[test]
fn clauses_mysql_lacks_are_a_syntax_error_at_the_clause() {
    let mut e = mysql(&[T]);
    let row = "FOR EACH ROW SET NEW.n = 1";
    for (sql, near) in [
        (
            format!("CREATE TRIGGER x INSTEAD OF INSERT ON t {row}"),
            "INSTEAD OF",
        ),
        (
            format!("CREATE TRIGGER x BEFORE UPDATE OF n ON t {row}"),
            "OF n ON",
        ),
        (
            format!("CREATE OR REPLACE TRIGGER x BEFORE INSERT ON t {row}"),
            "TRIGGER x",
        ),
        (
            format!("CREATE TRIGGER x BEFORE INSERT ON t REFERENCING NEW TABLE AS a {row}"),
            "REFERENCING",
        ),
        (
            format!("CREATE TRIGGER x BEFORE INSERT OR UPDATE ON t {row}"),
            "OR UPDATE",
        ),
        (
            "CREATE TRIGGER x BEFORE INSERT ON t FOR EACH STATEMENT SET NEW.n = 1".into(),
            "STATEMENT",
        ),
        (
            "CREATE TRIGGER x BEFORE INSERT ON t FOR ROW SET NEW.n = 1".into(),
            "ROW SET",
        ),
        (
            "CREATE TRIGGER x BEFORE INSERT ON t SET NEW.n = 1".into(),
            "SET NEW",
        ),
        (
            "CREATE TRIGGER x BEFORE INSERT ON t FOR EACH ROW WHEN (NEW.n > 1) SET NEW.n = 1"
                .into(),
            "WHEN (",
        ),
        (
            format!("CREATE CONSTRAINT TRIGGER x BEFORE INSERT ON t {row}"),
            "CONSTRAINT",
        ),
        (
            format!("CREATE TRIGGER x BEFORE TRUNCATE ON t {row}"),
            "TRUNCATE",
        ),
        (
            format!("CREATE TRIGGER x AFTER INSERT ON t DEFERRABLE {row}"),
            "DEFERRABLE",
        ),
    ] {
        let Err(spg_engine::EngineError::Parse(err)) = e.execute(&sql) else {
            panic!("{sql}: no syntax error");
        };
        let dialect = e.sql_dialect();
        let at = spg_sql::parser::syntax_error_position(&sql, dialect, err.token_pos).unwrap();
        let at = &sql[at - 1..];
        assert!(at.starts_with(near), "{sql}: at {at}");
    }
}

#[test]
fn a_body_is_kept_with_its_comments() {
    let mut e = mysql(&[T]);
    for (written, kept) in [
        (
            "SET NEW.s = '# -- /* x' # tail",
            "SET NEW.s = '# -- /* x' # tail",
        ),
        ("SET NEW.n = 1 -- tail", "SET NEW.n = 1 -- tail"),
        (
            "SET NEW.n = 1 /* a */ /* b */",
            "SET NEW.n = 1 /* a */ /* b */",
        ),
        (
            "SET NEW.s = 'a' 'b' /* t */ ;",
            "SET NEW.s = 'a' 'b' /* t */",
        ),
        (
            "BEGIN /* in */ SET NEW.s = 'q'; -- c\n END",
            "BEGIN /* in */ SET NEW.s = 'q'; -- c\n END",
        ),
    ] {
        let head = "CREATE TRIGGER x BEFORE INSERT ON t FOR EACH ROW ";
        run(&mut e, &[&format!("{head}{written}")]);
        assert_eq!(rows(&mut e, "SHOW TRIGGERS")[0][3], kept);
        run(&mut e, &["DROP TRIGGER x"]);
    }
    // what mysqldump writes
    run(
        &mut e,
        &["/*!50003 CREATE*/ /*!50017 DEFINER=`admin`@`%`*/ \
           /*!50003 TRIGGER d BEFORE INSERT ON t FOR EACH ROW SET NEW.s = 'dump' */"],
    );
    assert_eq!(
        rows(&mut e, "SHOW CREATE TRIGGER d")[0][2],
        "CREATE DEFINER=`admin`@`%` TRIGGER `d` BEFORE INSERT ON `t` \
         FOR EACH ROW SET NEW.s = 'dump'"
    );
    // each `#` was read as a comment that might end the body, and the text before it read again
    let long = "#".repeat(12_000);
    let began = std::time::Instant::now();
    run(
        &mut e,
        &[&format!(
            "CREATE TRIGGER l BEFORE INSERT ON t FOR EACH ROW SET NEW.s = '{long}'"
        )],
    );
    assert!(began.elapsed().as_secs() < 5, "{:?}", began.elapsed());
}

#[test]
fn a_foreign_keys_action_fires_no_trigger() {
    let mut e = mysql(&[
        "CREATE TABLE p (id int primary key, v int)",
        "CREATE TABLE c (id int primary key, pid int, n varchar(20), \
         foreign key (pid) references p (id) on delete set null on update cascade)",
        "CREATE TRIGGER x BEFORE UPDATE ON c FOR EACH ROW SET NEW.n = 'fired'",
        "INSERT INTO p VALUES (1, 1), (2, 2), (3, 3)",
        "INSERT INTO c VALUES (1, 1, 'a'), (2, 2, 'b'), (3, 3, 'c')",
        "DELETE FROM p WHERE id = 1",
        "UPDATE p SET id = 20 WHERE id = 2",
        "UPDATE c SET pid = NULL WHERE id = 3",
    ]);
    assert_eq!(
        rows(&mut e, "SELECT * FROM c ORDER BY id"),
        [["1", "NULL", "a"], ["2", "20", "b"], ["3", "NULL", "fired"]]
    );
}

#[test]
fn a_body_reads_the_firing_sessions_counters() {
    let mut e = mysql(&[
        "CREATE TABLE a (id int primary key auto_increment, v int)",
        "CREATE TABLE c (id int primary key, parent int, rc int)",
        "CREATE TRIGGER x BEFORE INSERT ON c FOR EACH ROW \
         SET NEW.parent = last_insert_id(), NEW.rc = row_count()",
        "INSERT INTO a (v) VALUES (1), (2), (3)",
        "INSERT INTO c (id) VALUES (1)",
    ]);
    assert_eq!(rows(&mut e, "SELECT parent, rc FROM c"), [["1", "3"]]);
}
