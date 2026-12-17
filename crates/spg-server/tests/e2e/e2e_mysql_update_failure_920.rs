//! 9.2.0 — SHOW WARNINGS after an UPDATE that fails outside strict mode
//! once it has assigned: MySQL takes the rows one by one and lists what they
//! warned of up to the one that failed, then the error. SPG listed nothing.
//! Expected answers are MySQL 9.7.4's.

use std::net::TcpStream;
use std::time::Duration;

use crate::e2e_mysql_found_rows_920::execute;
use crate::e2e_mysql_nonstrict_update_null_920::{read_ok, rows, warned};
use crate::e2e_mysqlwire_query::{auth_open_mode, exec_ok, read_packet, send_query, spawn};

fn null(col: &str) -> String {
    warned(&[col]).remove(0)
}

fn cut(col: &str, row: usize) -> String {
    format!("Warning|1265|Data truncated for column '{col}' at row {row}")
}

/// `sql` fails, sent as text and prepared, and SHOW WARNINGS lists `before`
/// and then the error.
fn fails(s: &mut TcpStream, sql: &str, before: &[String], code: u16, message: &str) {
    for prepared in [false, true] {
        if prepared {
            execute(s, sql);
        } else {
            send_query(s, sql);
        }
        let (_, p) = read_packet(s);
        assert_eq!(p[0], 0xff, "{sql}");
        assert_eq!(u16::from_le_bytes([p[1], p[2]]), code, "{sql}");
        let listed = rows(s, "SHOW WARNINGS");
        let mut all = before.to_vec();
        all.push(format!("Error|{code}|{message}"));
        assert_eq!(listed, all, "{sql} prepared {prepared}");
        let errors = rows(s, "SELECT @@warning_count, @@error_count");
        assert_eq!(errors, [format!("{}|1", all.len())]);
    }
}

#[test]
fn the_rows_up_to_the_one_that_failed_are_warned_of() {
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
    let (n, nd) = (|| null("n"), || null("nd"));
    let set = "UPDATE un SET n = NULL";
    fails(&mut s, set, &[n(), n()], 1062, &dup(0));
    let set = "UPDATE un SET nd = NULL, n = IF(id = 1, 3, n)";
    fails(&mut s, set, &[nd()], 1062, &dup(3));
    let set = "UPDATE un SET nd = NULL, n = IF(id = 3, 1, n)";
    fails(&mut s, set, &[nd(), nd(), nd()], 1062, &dup(1));
    // the rows are numbered, and fail, in ORDER BY's order
    let set = "UPDATE un SET nd = IF(id = 1, NULL, '7x'), n = IF(id = 2, 1, n) ORDER BY id DESC";
    let last = [cut("nd", 1), cut("nd", 2)];
    fails(&mut s, set, &last, 1062, &dup(1));
    let broken = "Check constraint 'ck_chk_1' is violated.";
    let set = "UPDATE ck SET n = NULL";
    fails(&mut s, set, &[n(), n(), n()], 3819, broken);
    fails(&mut s, &format!("{set} WHERE id = 4"), &[n()], 3819, broken);
    let orphan = "Cannot add or update a child row: a foreign key constraint fails \
                  (`spg`.`ch`, CONSTRAINT `ch_ibfk_1` FOREIGN KEY (`p`) REFERENCES `p` (`id`))";
    fails(&mut s, "UPDATE ch SET p = NULL", &[null("p")], 1452, orphan);
    let parent = "Cannot delete or update a parent row: a foreign key constraint fails \
                  (`spg`.`cn`, CONSTRAINT `cn_ibfk_1` FOREIGN KEY (`a`) REFERENCES `pn` (`a`))";
    let set = "UPDATE pn SET b = NULL, a = a + 10";
    fails(&mut s, set, &[null("b"), null("b")], 1451, parent);
    // what the check itself warned of comes after the assignments'
    let set = "UPDATE cw SET n = NULL, s = '9x'";
    let odd = "Warning|1292|Truncated incorrect DOUBLE value: '9x'".to_string();
    let broken = "Check constraint 'cw_chk_1' is violated.";
    fails(&mut s, set, &[n(), odd], 3819, broken);
    for (by, taken) in [(1, 2), (2, 1)] {
        send_query(&mut s, &format!("UPDATE vc SET n = NULL, m = m + {by}"));
        assert_eq!(read_packet(&mut s).1[0], 0xff);
        let listed = rows(&mut s, "SHOW WARNINGS");
        assert_eq!(listed[..listed.len() - 1], vec![n(); taken], "m + {by}");
    }
    // a subquery that fails while the second item is read
    let many = "Subquery returns more than 1 row";
    let set = "UPDATE un SET n = NULL, nd = (SELECT id FROM ck WHERE ck.id >= un.id)";
    send_query(&mut s, set);
    assert_eq!(read_packet(&mut s).1[0], 0xff);
    let listed = rows(&mut s, "SHOW WARNINGS");
    assert_eq!(listed, [n(), format!("Error|1242|{many}")]);
    let all = rows(&mut s, "SELECT * FROM un ORDER BY id");
    assert_eq!(all, ["1|1|1", "2|2|2", "3|3|3"]);
    // a statement that does not parse lists nothing of the one before it
    send_query(&mut s, "UPDATE un SET SET");
    assert_eq!(read_packet(&mut s).1[0], 0xff);
    exec_ok(&mut s, "UPDATE un SET nd = NULL WHERE id = 1");
    assert_eq!(rows(&mut s, "SHOW WARNINGS"), [nd()]);
}

#[test]
fn a_trigger_settles_one_row_before_the_next() {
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
    let two = [cut("nd", 1), null("n"), cut("nd", 2), null("n")];
    for order in ["", " ORDER BY id DESC"] {
        let set = format!("UPDATE un SET nd = '7x', n = NULL{order}");
        let dup = "Duplicate entry '0' for key 'un.n'";
        fails(&mut s, &set, &two, 1062, dup);
    }
    exec_ok(&mut s, "DROP TRIGGER ub");
    exec_ok(
        &mut s,
        "CREATE TRIGGER ub BEFORE UPDATE ON un FOR EACH ROW SET NEW.s = IF(NEW.id = 2, NULL, 'k')",
    );
    let set = "UPDATE un SET nd = '7x', n = NULL";
    let refused = "Column 's' cannot be null";
    fails(&mut s, set, &two, 1048, refused);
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
