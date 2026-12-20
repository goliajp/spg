//! 9.2.0 — an UPDATE that fails outside strict mode once it has assigned:
//! no row changes, and SHOW WARNINGS does not list what the assignments
//! warned of. MySQL 9.7.4 lists that up to the row that failed, and then the
//! error; how many rows that is stands beside each statement. The errors are
//! MySQL's, but for the view check's.

use std::net::TcpStream;
use std::process::Child;
use std::time::Duration;

use crate::e2e_mysql_found_rows_920::execute;
use crate::e2e_mysql_nonstrict_update_null_920::{read_ok, rows, warned};
use crate::e2e_mysqlwire_query::{auth_open_mode, exec_ok, read_packet, send_query, spawn};
use crate::e2e_table_locks_920::{connect, ok};

fn null(col: &str) -> String {
    warned(&[col]).remove(0)
}

/// `sql` fails with `code` and `message`, sent as text and prepared, and
/// SHOW WARNINGS lists `listed`.
fn fails(s: &mut TcpStream, sql: &str, listed: &[String], code: u16, message: &str) {
    for prepared in [false, true] {
        if prepared {
            execute(s, sql);
        } else {
            send_query(s, sql);
        }
        let (_, p) = read_packet(s);
        assert_eq!(p[0], 0xff, "{sql}");
        assert_eq!(u16::from_le_bytes([p[1], p[2]]), code, "{sql}");
        assert_eq!(String::from_utf8_lossy(&p[9..]), message, "{sql}");
        assert_eq!(rows(s, "SHOW WARNINGS"), listed, "{sql} {prepared}");
        let errors = usize::from(!listed.is_empty());
        let counts = rows(s, "SELECT @@warning_count, @@error_count");
        assert_eq!(counts, [format!("{}|{errors}", listed.len())], "{sql}");
    }
}

#[test]
fn a_failed_update_lists_no_assignment_warnings() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    for sql in [
        "CREATE TABLE un (id INT PRIMARY KEY, n INT NOT NULL UNIQUE, nd INT NOT NULL)",
        "INSERT INTO un VALUES (1, 1, 1), (2, 2, 2), (3, 3, 3)",
        "CREATE TABLE ck (id INT PRIMARY KEY, n INT NOT NULL, m INT, CHECK (m < 3 OR n <> 0))",
        "INSERT INTO ck VALUES (1, 1, 1), (2, 2, 2), (3, 3, 3), (4, 4, 4)",
        "CREATE TABLE p (id INT PRIMARY KEY)",
        "INSERT INTO p VALUES (1), (2)",
        "CREATE TABLE ch (id INT PRIMARY KEY, p INT NOT NULL, FOREIGN KEY (p) REFERENCES p (id))",
        "INSERT INTO ch VALUES (1, 1), (2, 2)",
        "CREATE TABLE pn (a INT NOT NULL UNIQUE, b INT NOT NULL)",
        "INSERT INTO pn VALUES (1, 1), (2, 2), (3, 3)",
        "CREATE TABLE cn (a INT, FOREIGN KEY (a) REFERENCES pn (a))",
        "INSERT INTO cn VALUES (2)",
        "CREATE TABLE cw (id INT PRIMARY KEY, n INT NOT NULL, s VARCHAR(9), \
         CHECK (n <> 0 OR s + 0 < 3))",
        "INSERT INTO cw VALUES (1, 1, '9')",
        "CREATE TABLE vt (id INT PRIMARY KEY, n INT NOT NULL, m INT)",
        "INSERT INTO vt VALUES (1, 1, 1), (2, 2, 2), (3, 3, 3)",
        "CREATE VIEW vc AS SELECT * FROM vt WHERE m < 3 WITH CHECK OPTION",
        "SET sql_mode = ''",
    ] {
        exec_ok(&mut s, sql);
    }
    let dup = |v: u8| format!("Duplicate entry '{v}' for key 'un.n'");
    let set = "UPDATE un SET n = NULL";
    // MySQL: two rows
    fails(&mut s, set, &[], 1062, &dup(0));
    let set = "UPDATE un SET nd = NULL, n = IF(id = 1, 3, n)";
    // one
    fails(&mut s, set, &[], 1062, &dup(3));
    let set = "UPDATE un SET nd = NULL, n = IF(id = 3, 1, n)";
    // three
    fails(&mut s, set, &[], 1062, &dup(1));
    let set = "UPDATE un SET nd = IF(id = 1, NULL, '7x'), n = IF(id = 2, 1, n) ORDER BY id DESC";
    // two, of 1265
    fails(&mut s, set, &[], 1062, &dup(1));
    let broken = "Check constraint 'ck_chk_1' is violated.";
    let set = "UPDATE ck SET n = NULL";
    // three, then one
    fails(&mut s, set, &[], 3819, broken);
    fails(&mut s, &format!("{set} WHERE id = 4"), &[], 3819, broken);
    let orphan = "Cannot add or update a child row: a foreign key constraint fails \
                  (`spg`.`ch`, CONSTRAINT `ch_ibfk_1` FOREIGN KEY (`p`) REFERENCES `p` (`id`))";
    // one
    fails(&mut s, "UPDATE ch SET p = NULL", &[], 1452, orphan);
    let parent = "Cannot delete or update a parent row: a foreign key constraint fails \
                  (`spg`.`cn`, CONSTRAINT `cn_ibfk_1` FOREIGN KEY (`a`) REFERENCES `pn` (`a`))";
    let set = "UPDATE pn SET b = NULL, a = a + 10";
    // two
    fails(&mut s, set, &[], 1451, parent);
    // what the check itself warned of is listed; MySQL has the 1048 before it
    let set = "UPDATE cw SET n = NULL, s = '9x'";
    let odd = "Warning|1292|Truncated incorrect DOUBLE value: '9x'".to_string();
    let broken = "Check constraint 'cw_chk_1' is violated.";
    let error = format!("Error|3819|{broken}");
    fails(&mut s, set, &[odd, error], 3819, broken);
    // a view's check, and a subquery that fails while the second item is
    // read; MySQL lists one 1048 or two
    for (by, id) in [(1, 2), (2, 1)] {
        let refused = format!(
            "new row violates check option for view \"vc\" \
             DETAIL: Failing row contains ({id}, 0, 3)."
        );
        let set = format!("UPDATE vc SET n = NULL, m = m + {by}");
        fails(&mut s, &set, &[], 1064, &refused);
    }
    let set = "UPDATE un SET n = NULL, nd = (SELECT id FROM ck WHERE ck.id >= un.id)";
    let many = "Subquery returns more than 1 row";
    fails(&mut s, set, &[], 1242, many);
    for (table, was) in [
        ("ck", "1|1|1 2|2|2 3|3|3 4|4|4"),
        ("ch", "1|1 2|2"),
        ("pn", "1|1 2|2 3|3"),
        ("cw", "1|1|9"),
        ("vt", "1|1|1 2|2|2 3|3|3"),
    ] {
        let all = rows(&mut s, &format!("SELECT * FROM {table} ORDER BY 1"));
        assert_eq!(all.join(" "), was, "{table}");
    }
    let all = rows(&mut s, "SELECT * FROM un ORDER BY id");
    assert_eq!(all, ["1|1|1", "2|2|2", "3|3|3"]);
    // a statement that does not parse lists nothing of the one before it
    send_query(&mut s, "UPDATE un SET SET");
    assert_eq!(read_packet(&mut s).1[0], 0xff);
    exec_ok(&mut s, "UPDATE un SET nd = NULL WHERE id = 1");
    assert_eq!(rows(&mut s, "SHOW WARNINGS"), [null("nd")]);
}

#[test]
fn a_row_failing_behind_a_trigger_lists_none_either() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    for sql in [
        "CREATE TABLE un (id INT PRIMARY KEY, n INT NOT NULL UNIQUE, nd INT NOT NULL, \
         s VARCHAR(9) NOT NULL)",
        "INSERT INTO un VALUES (1, 1, 1, 'a'), (2, 2, 2, 'b'), (3, 3, 3, 'c')",
        "SET sql_mode = ''",
        "CREATE TRIGGER ub BEFORE UPDATE ON un FOR EACH ROW BEGIN END",
    ] {
        exec_ok(&mut s, sql);
    }
    // MySQL: 1265 and 1048 of two rows
    for order in ["", " ORDER BY id DESC"] {
        let set = format!("UPDATE un SET nd = '7x', n = NULL{order}");
        let dup = "Duplicate entry '0' for key 'un.n'";
        fails(&mut s, &set, &[], 1062, dup);
    }
    exec_ok(&mut s, "DROP TRIGGER ub");
    exec_ok(
        &mut s,
        "CREATE TRIGGER ub BEFORE UPDATE ON un FOR EACH ROW SET NEW.s = IF(NEW.id = 2, NULL, 'k')",
    );
    let set = "UPDATE un SET nd = '7x', n = NULL";
    let refused = "Column 's' cannot be null";
    fails(&mut s, set, &[], 1048, refused);
    let all = rows(&mut s, "SELECT * FROM un ORDER BY id");
    assert_eq!(all, ["1|1|1|a", "2|2|2|b", "3|3|3|c"]);
}

/// Under READ COMMITTED the run after a wait takes the rows its first run
/// matched: one that matches only now is neither changed nor warned of. The
/// counts must agree; how many rows they are is not asked here.
#[test]
fn a_row_the_wait_brought_in_is_not_warned_of() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    for sql in [
        "CREATE TABLE t (id INT PRIMARY KEY, n INT NOT NULL, u INT)",
        "INSERT INTO t VALUES (1, 17, 1), (2, 18, 1), (3, 19, 9)",
        "SET SESSION TRANSACTION ISOLATION LEVEL READ COMMITTED",
        "SET sql_mode = ''",
    ] {
        exec_ok(&mut s, sql);
    }
    let mut other = auth_open_mode(&addr);
    exec_ok(&mut other, "BEGIN");
    exec_ok(&mut other, "UPDATE t SET n = 5 WHERE id = 2");
    exec_ok(&mut other, "UPDATE t SET u = 1 WHERE id = 3");
    send_query(&mut s, "UPDATE t SET n = NULL WHERE u = 1");
    s.set_read_timeout(Some(Duration::from_millis(500)))
        .unwrap();
    assert!(s.peek(&mut [0u8; 1]).is_err(), "the row is locked");
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    exec_ok(&mut other, "COMMIT");
    let (changed, warnings, matched) = read_ok(&mut s);
    assert_eq!((changed, u64::from(warnings)), (matched, matched));
    let zeros = rows(&mut s, "SELECT COUNT(*) FROM t WHERE n = 0");
    assert_eq!(zeros, [matched.to_string()]);
}

/// Both wires of one server, the MySQL one outside strict mode.
fn both() -> (Child, TcpStream, TcpStream) {
    let dir = crate::e2e_table_locks_920::unique_dir();
    let (child, addrs) = crate::common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .with_mysqlwire()
        .spawn();
    let mut my = auth_open_mode(&addrs.mysqlwire.unwrap());
    exec_ok(&mut my, "SET sql_mode = ''");
    (child, connect(&addrs.pgwire.unwrap()), my)
}

/// Past the checks and the row locks the warnings are the statement's
/// already: a row, or the statement, that fails there takes them back.
#[test]
fn a_failure_behind_the_write_takes_the_warnings_back() {
    let (child, mut pg, mut my) = both();
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "CREATE FUNCTION no() RETURNS trigger LANGUAGE plpgsql AS \
         $$ BEGIN IF NEW.id = 2 THEN RAISE EXCEPTION 'not this row'; END IF; RETURN NEW; END $$",
        "CREATE FUNCTION never() RETURNS trigger LANGUAGE plpgsql AS \
         $$ BEGIN RAISE EXCEPTION 'not at all'; END $$",
        "CREATE FUNCTION fine() RETURNS trigger LANGUAGE plpgsql AS \
         $$ BEGIN IF NEW.id = 9 THEN RAISE EXCEPTION 'no nine'; END IF; RETURN NEW; END $$",
        "CREATE TABLE tr (id int PRIMARY KEY, n int NOT NULL)",
        "CREATE TABLE ts (id int PRIMARY KEY, n int NOT NULL)",
        "CREATE TABLE tf (id int PRIMARY KEY, n int NOT NULL)",
        "CREATE TRIGGER a AFTER UPDATE ON tr FOR EACH ROW EXECUTE FUNCTION no()",
        "CREATE TRIGGER a AFTER UPDATE ON ts FOR EACH STATEMENT EXECUTE FUNCTION never()",
        "CREATE TRIGGER a AFTER UPDATE ON tf FOR EACH ROW EXECUTE FUNCTION fine()",
        "CREATE TABLE pk (id int NOT NULL, n int NOT NULL) PARTITION BY RANGE (id)",
        "CREATE TABLE pk0 PARTITION OF pk FOR VALUES FROM (0) TO (10)",
        "CREATE TABLE pk1 PARTITION OF pk FOR VALUES FROM (10) TO (100)",
        "INSERT INTO tr VALUES (1, 1), (2, 2), (3, 3)",
        "INSERT INTO ts VALUES (1, 1), (2, 2), (3, 3)",
        "INSERT INTO tf VALUES (1, 1), (2, 2), (3, 3)",
        "INSERT INTO pk VALUES (5, 1), (50, 2)",
    ] {
        ok(&mut pg, sql);
    }
    let mut listed = Vec::new();
    for (sql, table, was) in [
        ("UPDATE tr SET n = NULL", "tr", "1|1 2|2 3|3"),
        ("UPDATE ts SET n = NULL", "ts", "1|1 2|2 3|3"),
        (
            "UPDATE pk SET n = NULL, id = IF(id = 5, 200, id)",
            "pk",
            "5|1 50|2",
        ),
    ] {
        send_query(&mut my, sql);
        assert_eq!(read_packet(&mut my).1[0], 0xff, "{sql}");
        listed.push(rows(&mut my, "SHOW WARNINGS").len());
        let left = rows(&mut my, &format!("SELECT * FROM {table} ORDER BY id"));
        assert_eq!(left.join(" "), was, "{sql}");
    }
    assert_eq!(listed, [0; 3]);
    // a change inside another statement's WITH, which MySQL cannot write,
    // keeps them: the statement that failed is the SELECT
    send_query(
        &mut my,
        "WITH u AS (UPDATE tr SET n = NULL RETURNING id) SELECT * FROM u",
    );
    assert_eq!(read_packet(&mut my).1[0], 0xff);
    let listed = rows(&mut my, "SHOW WARNINGS");
    assert_eq!(listed[..3], vec![null("n"); 3]);
    assert!(
        listed.len() == 4 && listed[3].starts_with("Error|"),
        "{listed:?}"
    );
    // statements that succeed, with and without a trigger, in a transaction too
    for around in [["BEGIN", "ROLLBACK"], ["SET @x = 1", "SET @x = NULL"]] {
        exec_ok(&mut my, around[0]);
        for sql in ["UPDATE tf SET n = NULL", "UPDATE pk SET n = NULL"] {
            exec_ok(&mut my, sql);
            let each = if sql.contains("tf") { 3 } else { 2 };
            assert_eq!(
                rows(&mut my, "SHOW WARNINGS"),
                vec![null("n"); each],
                "{sql}"
            );
        }
        exec_ok(&mut my, around[1]);
    }
}

/// The row goes back through INSERT when its partition key changes; what
/// the UPDATE warned of is all that is listed.
#[test]
fn an_enum_in_a_moved_row_is_warned_of_once() {
    let (child, mut pg, mut my) = both();
    let _guard = crate::common::ChildGuard(child);
    exec_ok(&mut my, "CREATE TABLE src (e ENUM('a', 'b') NOT NULL)");
    for sql in [
        "CREATE TABLE pe (id int NOT NULL, e text NOT NULL) PARTITION BY RANGE (id)",
        "CREATE TABLE pe0 PARTITION OF pe FOR VALUES FROM (0) TO (10)",
        "CREATE TABLE pe1 PARTITION OF pe FOR VALUES FROM (10) TO (100)",
        "INSERT INTO pe VALUES (5, 'b')",
    ] {
        ok(&mut pg, sql);
    }
    exec_ok(&mut my, "ALTER TABLE pe MODIFY e ENUM('a', 'b') NOT NULL");
    exec_ok(&mut my, "UPDATE pe SET id = 50, e = NULL");
    assert_eq!(rows(&mut my, "SHOW WARNINGS"), [null("e")]);
    assert_eq!(rows(&mut my, "SELECT id, e FROM pe"), ["50|"]);
}
