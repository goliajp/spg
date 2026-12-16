//! 9.2.0 — a MySQL trigger whose body sets NEW's columns, `FOR EACH ROW SET
//! NEW.c = …` or a `BEGIN … END` of such SETs, each reading the row as the
//! SETs before it left it. SPG refused every such body with a syntax
//! error. Expected answers are MySQL 9.7.4's.

use spg_engine::{Engine, QueryResult};

fn mysql() -> Engine {
    let mut e = Engine::new().with_clock(|| 1_797_264_903_120_000);
    e.set_mysql_wire_session();
    e
}

fn rows(e: &mut Engine, sql: &str) -> Vec<Vec<String>> {
    match e.execute(sql).unwrap() {
        QueryResult::Rows { rows, .. } => (rows.iter())
            .map(|r| {
                r.values
                    .iter()
                    .map(spg_engine::eval::value_to_text)
                    .collect()
            })
            .collect(),
        other => panic!("{other:?}"),
    }
}

fn refused(e: &mut Engine, sql: &str) -> String {
    let e = e.execute(sql).unwrap_err().to_string();
    String::from(e.trim_start_matches("unsupported: "))
}

#[test]
fn a_trigger_sets_new_columns_in_order() {
    let mut e = mysql();
    e.execute("CREATE TABLE t (id int primary key, a int, b varchar(20), c int)")
        .unwrap();
    e.execute("CREATE TABLE u (id int primary key, a int, b varchar(20), c int)")
        .unwrap();
    for sql in [
        "CREATE TRIGGER t1 BEFORE INSERT ON t FOR EACH ROW SET NEW.b = concat('x', NEW.a)",
        "CREATE TRIGGER t2 BEFORE UPDATE ON t FOR EACH ROW \
         BEGIN SET NEW.c = OLD.a + 100; SET NEW.b = upper(NEW.b); END",
        "CREATE TRIGGER t_after AFTER UPDATE ON t FOR EACH ROW BEGIN END",
        "CREATE TRIGGER t3 BEFORE INSERT ON u FOR EACH ROW SET NEW.a = NEW.id * 2, NEW.c := NEW.a + 1",
        "CREATE TRIGGER u_before BEFORE DELETE ON u FOR EACH ROW BEGIN END",
        "INSERT INTO t (id, a) VALUES (1, 5), (2, 7)",
        "UPDATE t SET b = 'yy', a = 9 WHERE id = 1",
        "INSERT INTO u (id, a) VALUES (3, 1)",
    ] {
        e.execute(sql).unwrap();
    }
    assert_eq!(
        rows(&mut e, "SELECT id, a, b, c FROM t ORDER BY id"),
        [["1", "9", "YY", "105"], ["2", "7", "x7", "NULL"]]
    );
    assert_eq!(rows(&mut e, "SELECT id, a, c FROM u"), [["3", "6", "7"]]);
    // DROP TRIGGER names no table; the trigger stops firing
    e.execute("DROP TRIGGER t3").unwrap();
    e.execute("DROP TRIGGER IF EXISTS t3").unwrap();
    assert_eq!(refused(&mut e, "DROP TRIGGER t3"), "Trigger does not exist");
    e.execute("INSERT INTO u (id, a) VALUES (5, 1)").unwrap();
    e.execute("DELETE FROM u WHERE id = 3").unwrap();
    assert_eq!(rows(&mut e, "SELECT id, a, c FROM u"), [["5", "1", "NULL"]]);
}

#[test]
fn an_upsert_fires_the_update_trigger_and_a_value_is_held_to_its_column() {
    let mut e = mysql();
    e.execute("CREATE TABLE k (id int primary key, n int, s varchar(10))")
        .unwrap();
    e.execute(
        "CREATE TRIGGER x2 BEFORE UPDATE ON k FOR EACH ROW SET NEW.s = concat(OLD.s, '>', NEW.n)",
    )
    .unwrap();
    e.execute("INSERT INTO k VALUES (1, 1, 'a')").unwrap();
    e.execute("INSERT INTO k VALUES (1, 5, 'b') ON DUPLICATE KEY UPDATE n = 7")
        .unwrap();
    e.execute("UPDATE k SET n = n + 1").unwrap();
    assert_eq!(rows(&mut e, "SELECT n, s FROM k"), [["8", "a>7>8"]]);
    e.execute("CREATE TRIGGER x6 BEFORE INSERT ON k FOR EACH ROW SET NEW.s = 'toolongvalue'")
        .unwrap();
    assert_eq!(
        refused(&mut e, "INSERT INTO k (id, n) VALUES (10, 1)"),
        "Data too long for column 's' at row 1"
    );
    e.execute("DROP TRIGGER x6").unwrap();
    e.execute("CREATE TABLE t (id int primary key, a int, b varchar(5))")
        .unwrap();
    e.execute("CREATE TRIGGER x1 BEFORE INSERT ON t FOR EACH ROW SET NEW.a = NEW.b")
        .unwrap();
    // the trigger keeps the strict sql_mode it was made in, and names row 1
    e.execute("SET sql_mode = ''").unwrap();
    assert_eq!(
        refused(&mut e, "INSERT INTO t (id, b) VALUES (1, '1'), (2, 'x')"),
        "Incorrect integer value: 'x' for column 'a' at row 1"
    );
}

#[test]
fn a_body_mysql_refuses_is_refused_in_its_words() {
    let mut e = mysql();
    e.execute("CREATE TABLE t (id int primary key, a int, b varchar(20))")
        .unwrap();
    e.execute("CREATE TRIGGER t1 BEFORE INSERT ON t FOR EACH ROW SET NEW.b = 'x'")
        .unwrap();
    let head = "CREATE TRIGGER e";
    for (rest, error) in [
        (
            "1 AFTER INSERT ON t FOR EACH ROW SET NEW.b = 'z'",
            "Updating of NEW row is not allowed in after trigger",
        ),
        (
            "2 BEFORE UPDATE ON t FOR EACH ROW SET OLD.b = 'z'",
            "Updating of OLD row is not allowed in trigger",
        ),
        (
            "3 BEFORE DELETE ON t FOR EACH ROW SET NEW.b = 'z'",
            "There is no NEW row in on DELETE trigger",
        ),
        (
            "4 BEFORE INSERT ON t FOR EACH ROW SET NEW.zz = 'z'",
            "Unknown column 'zz' in 'NEW'",
        ),
        (
            "5 BEFORE INSERT ON t FOR EACH ROW SET NEW.b = OLD.b",
            "There is no OLD row in on INSERT trigger",
        ),
        (
            "6 BEFORE INSERT ON t FOR EACH ROW SET NEW.b = NEW.zz",
            "Unknown column 'zz' in 'NEW'",
        ),
        (
            "7 AFTER DELETE ON t FOR EACH ROW SET NEW.b = 1",
            "There is no NEW row in on DELETE trigger",
        ),
    ] {
        assert_eq!(refused(&mut e, &format!("{head}{rest}")), error, "{rest}");
    }
    assert_eq!(
        refused(
            &mut e,
            "CREATE TRIGGER T1 BEFORE INSERT ON t FOR EACH ROW SET NEW.a = 1"
        ),
        "Trigger already exists"
    );
    // an AFTER trigger with nothing to set is made
    e.execute("CREATE TRIGGER e9 AFTER UPDATE ON t FOR EACH ROW BEGIN END")
        .unwrap();
}

#[test]
fn show_create_trigger_gives_the_body_as_written() {
    let mut e = mysql();
    e.execute("CREATE TABLE t (id int primary key, a int, b varchar(20))")
        .unwrap();
    e.execute("CREATE TRIGGER e12 BEFORE INSERT ON t FOR EACH ROW SET new.A = 3")
        .unwrap();
    let shown = rows(&mut e, "SHOW CREATE TRIGGER e12");
    assert_eq!(
        shown[0][..3],
        [
            "e12",
            "ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,\
             ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION",
            // the embedded engine's login; a MySQL client's is `root`
            "CREATE DEFINER=`admin`@`%` TRIGGER `e12` BEFORE INSERT ON `t` FOR EACH ROW SET new.A = 3",
        ]
    );
    assert_eq!(
        refused(&mut e, "SHOW CREATE TRIGGER nosuch"),
        "Trigger does not exist"
    );
    // a dropped table takes its triggers with it
    e.execute("DROP TABLE t").unwrap();
    assert_eq!(
        refused(&mut e, "SHOW CREATE TRIGGER e12"),
        "Trigger does not exist"
    );
}

#[test]
fn an_insert_leaves_out_a_column_its_trigger_sets() {
    let mut e = mysql();
    for sql in [
        "CREATE TABLE o (id int primary key auto_increment, s varchar(20) not null, x varchar(80))",
        "CREATE TABLE k (id varchar(36) primary key, v int)",
        "CREATE TRIGGER o1 BEFORE INSERT ON o FOR EACH ROW \
         BEGIN SET NEW.x = concat(ifnull(NEW.s, 'null'), '|', NEW.id); SET NEW.s = 's'; END",
        "CREATE TRIGGER k1 BEFORE INSERT ON k FOR EACH ROW SET NEW.id = concat('k', NEW.v)",
        // an AUTO_INCREMENT column reads 0 until the row is numbered
        "INSERT INTO o (x) VALUES ('q')",
        "INSERT INTO o (id) VALUES (50), (NULL)",
        "INSERT INTO o VALUES (NULL, NULL, NULL)",
        "INSERT INTO k (v) VALUES (1), (2)",
        "INSERT INTO k (id, v) VALUES (NULL, 3)",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    assert_eq!(
        rows(&mut e, "SELECT id, s, x FROM o ORDER BY id"),
        [
            ["1", "s", "null|0"],
            ["50", "s", "null|50"],
            ["51", "s", "null|0"],
            ["52", "s", "null|0"]
        ]
    );
    assert_eq!(
        rows(&mut e, "SELECT id FROM k ORDER BY id"),
        [["k1"], ["k2"], ["k3"]]
    );
    // DEFAULT written out still needs one, and so does a column no trigger sets
    assert_eq!(
        refused(&mut e, "INSERT INTO k (id, v) VALUES (DEFAULT, 4)"),
        "Field 'id' doesn't have a default value"
    );
    e.execute("DROP TRIGGER k1").unwrap();
    assert_eq!(
        refused(&mut e, "INSERT INTO k (v) VALUES (5)"),
        "Field 'id' doesn't have a default value"
    );
}

#[test]
fn a_trigger_reads_tables_variables_and_the_clock_in_the_order_made() {
    let mut e = mysql();
    for sql in [
        "CREATE TABLE z (id int primary key, a int, b int, v varchar(5), u datetime)",
        "SET @v = 5",
        "CREATE TRIGGER z2 BEFORE INSERT ON z FOR EACH ROW SET NEW.a = NEW.a + 1",
        "CREATE TRIGGER z1 BEFORE INSERT ON z FOR EACH ROW \
         SET NEW.a = NEW.a * 10, NEW.b = (SELECT count(*) FROM z), NEW.v = @v, NEW.u = now()",
        "INSERT INTO z (id, a) VALUES (1, 1), (2, 1)",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    assert_eq!(
        rows(
            &mut e,
            "SELECT a, b, v, u > now() - INTERVAL 1 HOUR FROM z ORDER BY id"
        ),
        [["20", "0", "5", "true"], ["20", "1", "5", "true"]]
    );
}

#[test]
fn a_trigger_keeps_the_sql_mode_it_was_made_in() {
    let mut e = mysql();
    for sql in [
        "CREATE TABLE q (id int primary key, s varchar(5))",
        "SET sql_mode = 'ANSI_QUOTES,NO_BACKSLASH_ESCAPES'",
        "CREATE TRIGGER q1 BEFORE INSERT ON q FOR EACH ROW SET NEW.\"s\" = 'a\\nbcdef'",
        "SET sql_mode = DEFAULT",
        "INSERT INTO q (id) VALUES (3)",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    // cut to the column, as that sql_mode is not strict
    assert_eq!(rows(&mut e, "SELECT hex(s) FROM q"), [["615C6E6263"]]);
}

#[test]
fn show_triggers_lists_a_databases_triggers() {
    let mut e = mysql();
    for sql in [
        "CREATE TABLE n1 (id int primary key, v int)",
        "CREATE TABLE n2 (id int primary key, v int)",
        "CREATE TRIGGER a3 AFTER DELETE ON n2 FOR EACH ROW BEGIN END /* tail */",
        "CREATE TRIGGER a2 BEFORE UPDATE ON n1 FOR EACH ROW SET NEW.v = 2",
        "CREATE TRIGGER a1 BEFORE INSERT ON n1 FOR EACH ROW SET NEW.v = 1 ;",
        "CREATE TRIGGER a0 BEFORE INSERT ON n1 FOR EACH ROW SET NEW.v = 0",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    let mut listed = |sql: &str| {
        (rows(&mut e, sql).iter())
            .map(|r| r[..5].join(","))
            .collect::<Vec<_>>()
    };
    let n1 = [
        "a1,INSERT,n1,SET NEW.v = 1,BEFORE",
        "a0,INSERT,n1,SET NEW.v = 0,BEFORE",
        "a2,UPDATE,n1,SET NEW.v = 2,BEFORE",
    ];
    let n2 = "a3,DELETE,n2,BEGIN END /* tail */,AFTER";
    assert_eq!(listed("SHOW TRIGGERS"), [n1[0], n1[1], n1[2], n2]);
    // LIKE is over the table's name
    assert_eq!(listed("SHOW TRIGGERS LIKE 'n1%'"), n1);
    assert_eq!(listed("SHOW TRIGGERS LIKE 'a%'"), [] as [String; 0]);
    assert_eq!(listed("SHOW FULL TRIGGERS WHERE `Event` = 'DELETE'"), [n2]);
}
