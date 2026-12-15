//! The columns a MySQL CREATE TABLE … SELECT makes when its SELECT reads
//! derived tables, joins of them and views, by `*` and by name, as MySQL
//! 9.7.4 makes them. A column a derived table passes on keeps its type and,
//! when MySQL merges the derived table, trades its default for its type's
//! zero; a computed one is typed as it is written outside; and one an outer
//! join pads may be NULL.

use std::net::TcpStream;

use crate::e2e_mysqlwire_column_meta_920::defs;
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, exec_ok, query_rows, spawn};

const FIXTURE: &[&str] = &[
    "CREATE TABLE t (v varchar(9), l varchar(20) CHARACTER SET latin1, tt tinytext, tx text, vb varbinary(9), b4 binary(4), n int, nu int unsigned)",
    "INSERT INTO t VALUES ('abc', 'abc', 'abc', 'abc', 'abc', 'b', 12, 12)",
    "CREATE TABLE tn (k int, d int NOT NULL DEFAULT 7)",
    "INSERT INTO tn VALUES (12, 5)",
    "CREATE TABLE tz (k int)",
    "INSERT INTO tz VALUES (12)",
    "CREATE TABLE tnn (nvb varbinary(9) NOT NULL)",
    "INSERT INTO tnn VALUES ('abc')",
    "CREATE TABLE ty (id int NOT NULL AUTO_INCREMENT PRIMARY KEY, vn varchar(7) NOT NULL DEFAULT 'zz', big bigint NOT NULL DEFAULT 4, e enum('a','b') NOT NULL DEFAULT 'b', b42 binary(4) NOT NULL DEFAULT 'q', t2 time NOT NULL DEFAULT '01:02:03', y2 year NOT NULL DEFAULT 2001, ub bigint unsigned NOT NULL)",
    "INSERT INTO ty VALUES (1, 'vv', 4, 'a', 'q', '01:02:03', 2001, 9)",
    "CREATE VIEW vw (q, p, b4) AS SELECT b4, tt, regexp_substr(b4,'b') FROM t",
];

/// The SELECT, each column SHOW CREATE TABLE writes, and the hex of the
/// first row's values joined by `|`.
const SHAPES: &[(&str, &[&str], Option<&str>)] = &[
    (
        "SELECT * FROM (SELECT regexp_substr(b4,'b') a, regexp_substr(v,'b') b, v FROM t) d",
        &[
            "`a` varbinary(4) DEFAULT NULL",
            "`b` varchar(9) DEFAULT NULL",
            "`v` varchar(9) DEFAULT NULL",
        ],
        Some("62|62|616263"),
    ),
    (
        "SELECT d.*, tx FROM (SELECT regexp_substr(tx,'b') a FROM t) d, t",
        &["`a` mediumtext", "`tx` text"],
        Some("62|616263"),
    ),
    (
        "SELECT * FROM (SELECT * FROM t) d",
        &[
            "`v` varchar(9) DEFAULT NULL",
            "`l` varchar(20) CHARACTER SET latin1 DEFAULT NULL",
            "`tt` tinytext",
            "`tx` text",
            "`vb` varbinary(9) DEFAULT NULL",
            "`b4` binary(4) DEFAULT NULL",
            "`n` int DEFAULT NULL",
            "`nu` int unsigned DEFAULT NULL",
        ],
        Some("616263|616263|616263|616263|616263|62000000|C|C"),
    ),
    (
        "SELECT *, regexp_substr(v,'b') r FROM (SELECT v, n FROM t) d",
        &[
            "`v` varchar(9) DEFAULT NULL",
            "`n` int DEFAULT NULL",
            "`r` varchar(9) DEFAULT NULL",
        ],
        Some("616263|C|62"),
    ),
    (
        "SELECT * FROM (SELECT regexp_substr(v,'b') a FROM t) d JOIN tn ON tn.k = 12",
        &[
            "`a` varchar(9) DEFAULT NULL",
            "`k` int DEFAULT NULL",
            "`d` int NOT NULL DEFAULT '7'",
        ],
        Some("62|C|5"),
    ),
    (
        "SELECT * FROM (SELECT * FROM (SELECT regexp_substr(b4,'b') a, v FROM t) d1) d2",
        &[
            "`a` varbinary(4) DEFAULT NULL",
            "`v` varchar(9) DEFAULT NULL",
        ],
        Some("62|616263"),
    ),
    (
        "SELECT * FROM (SELECT n+1 x, concat(v,'x') y, v FROM t) d",
        &[
            "`x` bigint DEFAULT NULL",
            "`y` varchar(10) DEFAULT NULL",
            "`v` varchar(9) DEFAULT NULL",
        ],
        Some("D|61626378|616263"),
    ),
    (
        "SELECT * FROM (SELECT 1 a, 'abc' b, 1.5 c, NULL e) d",
        &[
            "`a` int NOT NULL DEFAULT '0'",
            "`b` varchar(3) NOT NULL DEFAULT ''",
            "`c` decimal(2,1) NOT NULL DEFAULT '0.0'",
            "`e` varbinary(0) DEFAULT NULL",
        ],
        Some("1|616263|2"),
    ),
    (
        "SELECT * FROM (SELECT count(*) c, max(v) m FROM t) d",
        &[
            "`c` bigint NOT NULL DEFAULT '0'",
            "`m` varchar(9) DEFAULT NULL",
        ],
        Some("1|616263"),
    ),
    (
        "SELECT * FROM tn JOIN (SELECT regexp_substr(v,'b') r, n AS k FROM t) d USING (k)",
        &[
            "`k` int DEFAULT NULL",
            "`d` int NOT NULL DEFAULT '7'",
            "`r` varchar(9) DEFAULT NULL",
        ],
        Some("C|5|62"),
    ),
    (
        "SELECT * FROM (SELECT b4, regexp_substr(b4,'b') a FROM t) d NATURAL JOIN (SELECT b4, tt FROM t) e",
        &[
            "`b4` binary(4) DEFAULT NULL",
            "`a` varbinary(4) DEFAULT NULL",
            "`tt` tinytext",
        ],
        Some("62000000|62|616263"),
    ),
    (
        "SELECT * FROM (SELECT v, b4 FROM t) d JOIN (SELECT v, tt FROM t) e USING (v) JOIN (SELECT v, regexp_substr(v,'b') r FROM t) f USING (v)",
        &[
            "`v` varchar(9) DEFAULT NULL",
            "`b4` binary(4) DEFAULT NULL",
            "`tt` tinytext",
            "`r` varchar(9) DEFAULT NULL",
        ],
        Some("616263|62000000|616263|62"),
    ),
    (
        "SELECT * FROM (SELECT regexp_substr(l,'b') a, regexp_replace(v,b4,'X') b FROM t) d",
        &[
            "`a` varchar(20) CHARACTER SET latin1 DEFAULT NULL",
            "`b` longblob",
        ],
        Some("62|616263"),
    ),
    (
        "SELECT * FROM (SELECT vb, regexp_substr(vb, X'62') a FROM t) AS d (p, q)",
        &[
            "`p` varbinary(9) DEFAULT NULL",
            "`q` varbinary(9) DEFAULT NULL",
        ],
        Some("616263|62"),
    ),
    (
        "SELECT p, q FROM (SELECT vb, regexp_substr(vb, X'62') a FROM t) AS d (p, q)",
        &[
            "`p` varbinary(9) DEFAULT NULL",
            "`q` varbinary(9) DEFAULT NULL",
        ],
        Some("616263|62"),
    ),
    (
        "SELECT tt, nu, b4 FROM (SELECT tt, nu, b4 FROM t) d",
        &[
            "`tt` tinytext",
            "`nu` int unsigned DEFAULT NULL",
            "`b4` binary(4) DEFAULT NULL",
        ],
        Some("616263|C|62000000"),
    ),
    (
        "SELECT regexp_substr(q,'b') r, concat(v,'x') c FROM (SELECT v, b4 q FROM t) d",
        &[
            "`r` varbinary(4) DEFAULT NULL",
            "`c` varchar(10) DEFAULT NULL",
        ],
        Some("62|61626378"),
    ),
    (
        "SELECT * FROM vw",
        &[
            "`q` binary(4) DEFAULT NULL",
            "`p` tinytext",
            "`b4` varbinary(4) DEFAULT NULL",
        ],
        Some("62000000|616263|62"),
    ),
    (
        "SELECT * FROM (SELECT * FROM vw) d",
        &[
            "`q` binary(4) DEFAULT NULL",
            "`p` tinytext",
            "`b4` varbinary(4) DEFAULT NULL",
        ],
        Some("62000000|616263|62"),
    ),
    (
        "SELECT * FROM tz LEFT JOIN (SELECT regexp_replace(nvb,X'62',X'58') r, 1 o, 'abc' s FROM tnn) d ON 0",
        &[
            "`k` int DEFAULT NULL",
            "`r` longblob",
            "`o` int DEFAULT NULL",
            "`s` varchar(3) DEFAULT NULL",
        ],
        Some("C"),
    ),
    (
        "SELECT * FROM (SELECT regexp_replace(nvb,X'62',X'58') r, nvb FROM tnn) d",
        &["`r` longblob NOT NULL", "`nvb` varbinary(9) NOT NULL"],
        Some("615863|616263"),
    ),
    (
        "SELECT * FROM (tn JOIN (SELECT regexp_substr(b4,'b') a, n FROM t) d ON tn.k = d.n)",
        &[
            "`k` int DEFAULT NULL",
            "`d` int NOT NULL DEFAULT '7'",
            "`a` varbinary(4) DEFAULT NULL",
            "`n` int DEFAULT NULL",
        ],
        Some("C|5|62|C"),
    ),
    (
        "SELECT * FROM (SELECT b.* FROM tn a, (SELECT n AS k, b4 FROM t) b) d",
        &["`k` int DEFAULT NULL", "`b4` binary(4) DEFAULT NULL"],
        Some("C|62000000"),
    ),
    (
        "SELECT * FROM (SELECT * FROM ty) d",
        &[
            "`id` int NOT NULL DEFAULT '0'",
            "`vn` varchar(7) NOT NULL DEFAULT ''",
            "`big` bigint NOT NULL DEFAULT '0'",
            "`e` enum('a','b') NOT NULL DEFAULT 'a'",
            "`b42` binary(4) NOT NULL DEFAULT '\\0\\0\\0\\0'",
            "`t2` time NOT NULL DEFAULT '00:00:00'",
            "`y2` year NOT NULL DEFAULT '0000'",
            "`ub` bigint unsigned NOT NULL",
        ],
        None,
    ),
    (
        "SELECT * FROM (SELECT vn, big, e, id FROM ty LIMIT 1) d",
        &[
            "`vn` varchar(7) NOT NULL DEFAULT 'zz'",
            "`big` bigint NOT NULL DEFAULT '4'",
            "`e` enum('a','b') NOT NULL DEFAULT 'b'",
            "`id` int NOT NULL DEFAULT '0'",
        ],
        Some("7676|4|61|1"),
    ),
    (
        "SELECT * FROM (SELECT vn, big, e, count(*) OVER () c FROM ty) d",
        &[
            "`vn` varchar(7) NOT NULL DEFAULT 'zz'",
            "`big` bigint NOT NULL DEFAULT '4'",
            "`e` enum('a','b') NOT NULL DEFAULT 'b'",
            "`c` bigint NOT NULL DEFAULT '0'",
        ],
        Some("7676|4|61|1"),
    ),
    (
        "SELECT * FROM (SELECT * FROM (SELECT vn, big, e FROM ty LIMIT 1) i) d",
        &[
            "`vn` varchar(7) NOT NULL DEFAULT ''",
            "`big` bigint NOT NULL DEFAULT '0'",
            "`e` enum('a','b') NOT NULL DEFAULT 'a'",
        ],
        Some("7676|4|61"),
    ),
    (
        "SELECT * FROM tz LEFT JOIN (SELECT vn, id FROM ty) d ON 0",
        &[
            "`k` int DEFAULT NULL",
            "`vn` varchar(7) DEFAULT NULL",
            "`id` int DEFAULT NULL",
        ],
        Some("C"),
    ),
    (
        "SELECT concat(vn, b42) b FROM (SELECT * FROM ty) d",
        &["`b` varbinary(32) DEFAULT NULL"],
        Some("767671000000"),
    ),
];

pub(crate) fn open(db: &str) -> (crate::common::ChildGuard, TcpStream) {
    let (guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, db);
    exec_ok(&mut s, "SET NAMES utf8mb4 COLLATE utf8mb4_0900_ai_ci");
    for sql in FIXTURE {
        exec_ok(&mut s, sql);
    }
    (guard, s)
}

/// Each column of `table` as SHOW CREATE TABLE writes it.
pub(crate) fn written(s: &mut TcpStream, table: &str) -> Vec<String> {
    let rows = query_rows(s, &format!("SHOW CREATE TABLE {table}"));
    let body = rows[0][1].clone().unwrap();
    (body.lines())
        .map(|l| l.trim().trim_end_matches(','))
        .filter(|l| l.starts_with('`'))
        .map(String::from)
        .collect()
}

#[test]
fn a_table_made_from_derived_tables_has_mysql_s_columns() {
    let (_guard, mut s) = open("ctas_derived");
    let mut wrong = Vec::new();
    for (i, (sql, columns, hex)) in SHAPES.iter().enumerate() {
        exec_ok(&mut s, &format!("CREATE TABLE x{i} AS {sql}"));
        let made = written(&mut s, &format!("x{i}"));
        if made != *columns {
            wrong.push(format!("{sql}\n  made {made:?}\n  not  {columns:?}"));
            continue;
        }
        let Some(hex) = hex else { continue };
        let names: Vec<String> = (columns.iter())
            .map(|c| format!("hex({})", &c[..=c[1..].find('`').unwrap() + 1]))
            .collect();
        let sql = format!("SELECT concat_ws('|', {}) FROM x{i}", names.join(", "));
        let held = query_rows(&mut s, &sql)[0][0].clone();
        if held.as_deref() != Some(*hex) {
            wrong.push(format!("{sql}\n  holds {held:?}, not {hex}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The columns a grouping with ROLLUP sorts by are not the query's.
#[test]
fn a_rollup_in_a_derived_table_gives_a_star_its_own_columns() {
    let (_guard, mut s) = open("ctas_rollup");
    exec_ok(
        &mut s,
        "CREATE TABLE r AS SELECT * FROM \
         (SELECT vn, count(*) c FROM ty GROUP BY vn WITH ROLLUP) d",
    );
    let one = || Some("1".into());
    assert_eq!(
        query_rows(&mut s, "SELECT * FROM r"),
        [[Some("vv".into()), one()], [None, one()]]
    );
}

/// A name of a derived table's or a view's column list is of the column at
/// its place, not of one the body names so.
#[test]
fn a_column_list_names_a_derived_table_s_computed_columns() {
    let (_guard, mut s) = open("ctas_names");
    for sql in [
        "CREATE TABLE a AS SELECT a, b4 FROM (SELECT b4, regexp_substr(v,'b') FROM t) AS d (a, b4)",
        "CREATE VIEW wa (a, b4) AS SELECT b4, regexp_substr(v,'b') FROM t",
        "CREATE TABLE b AS SELECT a, b4 FROM wa",
    ] {
        exec_ok(&mut s, sql);
    }
    for table in ["a", "b"] {
        assert_eq!(
            written(&mut s, table),
            ["`a` binary(4) DEFAULT NULL", "`b4` varchar(9) DEFAULT NULL"],
            "{table}"
        );
    }
}

/// The `*` of an outer join USING over a parenthesised join, and one over a
/// WITH query inside a derived table: the item beside it types its own
/// column, and no other.
#[test]
fn an_item_beside_any_star_types_its_own_column() {
    let (_guard, mut s) = open("ctas_star_item");
    for (table, from) in [
        ("a", "tz LEFT JOIN (tn JOIN t ON tn.k = t.n) USING (k)"),
        (
            "b",
            "(SELECT * FROM (WITH c AS (SELECT v, n FROM t) SELECT * FROM c) e) d",
        ),
    ] {
        exec_ok(
            &mut s,
            &format!("CREATE TABLE {table} AS SELECT *, concat(v, 'x') r FROM {from}"),
        );
        let columns = written(&mut s, table);
        assert!(
            columns.contains(&"`n` int DEFAULT NULL".into()),
            "{columns:?}"
        );
        assert_eq!(columns.last().unwrap(), "`r` varchar(10) DEFAULT NULL");
    }
}

/// A regexp result read by `*` through a column list, or through a
/// parenthesised join an outer join pads, is sent as it is when written
/// outside: the length, type and decimals MySQL 9.7.4 sends.
#[test]
fn a_star_sends_a_regexp_result_under_its_name() {
    let (_guard, mut s) = open("ctas_wire");
    for (sql, at, want) in [
        (
            "SELECT * FROM (SELECT vb, regexp_substr(vb, X'62') FROM t) AS d (p, q)",
            1,
            ("q", 9),
        ),
        (
            "SELECT * FROM tz LEFT JOIN (tn JOIN (SELECT regexp_substr(b4,'b') a, n FROM t) d \
             ON tn.k = d.n) ON tz.k = d.n",
            3,
            ("a", 4),
        ),
    ] {
        let (name, _, length, code, _, decimals) = defs(&mut s, sql).remove(at);
        assert_eq!(
            (name.as_str(), length, code, decimals),
            (want.0, want.1, 253, 31),
            "{sql}"
        );
    }
}

/// A UNION is as wide as its widest branch, not as its first, and a WITH
/// query inside a derived table is read before a stored table of its name.
#[test]
fn a_union_and_a_with_query_hold_their_own_values() {
    let (_guard, mut s) = open("ctas_union");
    for (table, from, value) in [
        (
            "a",
            "(SELECT v d FROM t WHERE n = 0 UNION ALL SELECT 'abcdefghijklmnop') x",
            "abcdefghijklmnop",
        ),
        (
            "b",
            "(WITH tn AS (SELECT 'abcdefgh' d) SELECT d FROM tn) x",
            "abcdefgh",
        ),
    ] {
        exec_ok(
            &mut s,
            &format!("CREATE TABLE {table} AS SELECT * FROM {from}"),
        );
        let held = query_rows(&mut s, &format!("SELECT d FROM {table}"));
        assert_eq!(held, [[Some(value.to_string())]], "{from}");
    }
}
