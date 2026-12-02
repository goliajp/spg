//! 9.2.0 — a binary string (a BLOB or VARBINARY column, `x'62'`, `CHAR(98)`,
//! `BINARY s`) in MySQL 9.7's string functions, casts, comparisons and
//! columns. SPG put `\x62` into what it joined, so a wrong value was
//! stored; read bytes past ASCII as Latin-1, so `é` became two characters;
//! and answered a text for `BINARY s`.

use std::net::TcpStream;

use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, err_of, exec_ok, query_rows, spawn};

fn line(rows: Vec<Vec<Option<String>>>) -> String {
    rows.into_iter()
        .map(|r| {
            r.into_iter()
                .map(|v| v.unwrap_or_else(|| "NULL".into()))
                .collect::<Vec<_>>()
                .join(",")
        })
        .collect::<Vec<_>>()
        .join("|")
}

/// Each expression over table `b` beside MySQL's answer, warnings after it.
fn check(s: &mut TcpStream, cases: &[(&str, &str)]) {
    for (expr, want) in cases {
        let mut got = line(query_rows(s, &format!("select {expr} from b")));
        for w in query_rows(s, "show warnings") {
            got = format!("{got} !{}", w[2].clone().unwrap());
        }
        assert_eq!(&got, want, "{expr}");
    }
}

fn open(addr: &str, db: &str) -> TcpStream {
    let mut s = auth_open_mode_with_db(addr, db);
    exec_ok(
        &mut s,
        "create table b (s varchar(9), w varbinary(9), z blob, d varbinary(20), n varbinary(5))",
    );
    exec_ok(
        &mut s,
        "insert into b values ('aé', x'6162', x'61FF', '2020-03-04 05:06:07', '12')",
    );
    s
}

#[test]
fn string_functions_work_on_bytes() {
    let (_guard, addr) = spawn();
    let mut s = open(&addr, "bf");
    check(
        &mut s,
        &[
            ("hex(concat(w, s, 1))", "616261C3A931"),
            ("hex(concat_ws('-', z, 'b'))", "61FF2D62"),
            ("hex(left(z, 1)), hex(right(z, 1))", "61,FF"),
            ("hex(substr(z, 2)), hex(reverse(z))", "FF,FF61"),
            (
                "hex(replace(w, 'b', x'FF')), hex(repeat(z, 2))",
                "61FF,61FF61FF",
            ),
            (
                "hex(lpad('a', 3, char(0))), hex(insert('abc', 2, 1, char(0)))",
                "000061,610063",
            ),
            ("char_length(x'C3A9'), char_length('é')", "2,1"),
            (
                "instr(w, 'B'), instr(w, 'b'), strcmp(binary 'a', 'A')",
                "0,2,1",
            ),
            ("upper(w), lower(binary 'AB'), upper('ab')", "ab,AB,AB"),
            (
                "hex(char(77, 121)), hex(char(256)), hex(char(null, 65))",
                "4D79,0100,41",
            ),
            (
                "hex(char('77x')), hex(char(66.5e0)), hex(char(66.5)), hex(char(x'C3A9')), hex(char(true))",
                "4D,42,43,C3A9,01 !Truncated incorrect INTEGER value: '77x'",
            ),
            ("hex(char(date'2020-01-01'))", "01343AA5"),
            (
                "char(77 using utf8mb4), hex(char(50089, 65 using utf8mb4))",
                "M,C3A941",
            ),
            (
                "char(200 using utf8mb4)",
                "NULL !Invalid utf8mb4 character string: 'C8'",
            ),
            (
                "concat(w, cast('2020-01-01 00:00:00' as datetime))",
                "ab2020-01-01 00:00:00",
            ),
            ("concat(w, now()) like '%+%'", "0"),
        ],
    );
    assert_eq!(
        err_of(&mut s, "select char(77 using nosuch)"),
        (
            1115,
            "42000".into(),
            "Unknown character set: 'nosuch'".into()
        )
    );
}

#[test]
fn a_binary_string_is_cast_by_its_utf8_characters() {
    let (_guard, addr) = spawn();
    let mut s = open(&addr, "bc");
    check(
        &mut s,
        &[
            (
                "cast(x'C3A9' as char), convert(x'C3A9' using utf8mb4)",
                "é,é",
            ),
            (
                "cast(x'41C842434445' as char)",
                "NULL !Invalid utf8mb4 character string: 'C84243'",
            ),
            (
                "hex(cast('ab' as binary(4))), hex(cast(12 as binary))",
                "61620000,3132",
            ),
            (
                "cast('abc' as binary(2))",
                "ab !Truncated incorrect BINARY(2) value: 'abc'",
            ),
            (
                "cast('é日x' as char(2)), cast(123 as char(2)), cast('ab' as char(2))",
                "é日,12,ab !Truncated incorrect CHAR(5) value: 'é日x' \
                 !Truncated incorrect CHAR(2) value: '123'",
            ),
            (
                "cast(null as char(1)), cast(null as binary(1))",
                "NULL,NULL",
            ),
            (
                "cast(d as date), year(cast(d as date)), date_format(d, '%Y')",
                "2020-03-04,2020,2020",
            ),
            (
                "d = timestamp'2020-03-04 05:06:07', timestamp'2020-03-04 05:06:07' = d",
                "1,1",
            ),
            (
                "char(49, 50) + 1, unhex('3132') + 1, (binary '12') + 1",
                "13,13,13",
            ),
            ("n + 0", "12"),
        ],
    );
    check(
        &mut s,
        &[
            ("concat(x'31', '2') * 2, x'31' + 0, x'31' = 49", "24,49,1"),
            ("sum(unhex('35'))", "5"),
            ("w + 0", "0 !Truncated incorrect DOUBLE value: 'ab'"),
            (
                "unhex('31C8') + 0",
                "1 !Truncated incorrect DOUBLE value: '1\\xC8'",
            ),
        ],
    );
    exec_ok(&mut s, "create table c (s varchar(9))");
    assert_eq!(
        err_of(&mut s, "insert into c values (cast('abc' as char(2)))"),
        (
            1292,
            "22007".into(),
            "Truncated incorrect CHAR(2) value: 'abc'".into()
        )
    );
}

#[test]
fn a_binary_string_beside_text_compares_bytes() {
    let (_guard, addr) = spawn();
    let mut s = open(&addr, "bl");
    check(
        &mut s,
        &[
            (
                "w like 'a%', w like 'A%', 'AB' like w, 'ab' like w",
                "1,0,0,1",
            ),
            (
                "w not like 'A%', 'é' like binary '__', binary 'é' like '_'",
                "1,1,0",
            ),
            (
                "w rlike binary 'a', w rlike binary 'A', null rlike w",
                "1,0,NULL",
            ),
            ("coalesce(w, s), if(1, w, s), greatest(w, 'aa')", "ab,ab,ab"),
            (
                "hex(case when 1 then z else s end), hex(ifnull(null, z))",
                "61FF,61FF",
            ),
        ],
    );
    for (sql, a, b) in [
        ("select w rlike 'a' from b", "binary", "utf8mb4_0900_ai_ci"),
        ("select 'a' rlike w from b", "utf8mb4_0900_ai_ci", "binary"),
    ] {
        let want = format!(
            "Character set '{a}' cannot be used in conjunction with '{b}' in call to regexp_like."
        );
        assert_eq!(err_of(&mut s, sql), (3995, "HY000".into(), want));
    }
    let union = "select hex(v) from (select z v from b union all select s from b \
                 union all select 1) u order by 1";
    assert_eq!(line(query_rows(&mut s, union)), "31|61C3A9|61FF");
    let union = "select hex(v) from (select s v from b union all select z from b) u order by 1";
    assert_eq!(line(query_rows(&mut s, union)), "61C3A9|61FF");
}

#[test]
fn a_character_column_takes_only_utf8() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "bu");
    exec_ok(&mut s, "create table t (id int, s varchar(9), x text)");
    for (sql, shown) in [
        (
            "insert into t (s) values (x'61C86263')",
            "\\xC8bc' for column 's",
        ),
        (
            "insert into t (s) values (x'61C8620A00E9414243')",
            "\\xC8b\\x0A\\x00\\xE9A...' for column 's",
        ),
        (
            "insert into t (x) values (x'E282')",
            "\\xE2\\x82' for column 'x",
        ),
    ] {
        let want = format!("Incorrect string value: '{shown}' at row 1");
        assert_eq!(err_of(&mut s, sql), (1366, "HY000".into(), want), "{sql}");
    }
    exec_ok(
        &mut s,
        "insert into t values (1, x'C3A9', concat('a', x'C3A9'))",
    );
    exec_ok(&mut s, "insert ignore into t values (2, x'61C862', 'q')");
    assert_eq!(
        line(query_rows(&mut s, "show warnings")),
        "Warning,1366,Incorrect string value: '\\xC8b' for column 's' at row 1"
    );
    assert_eq!(
        err_of(&mut s, "update t set s = x'FF' where id = 1").0,
        1366
    );
    let all = "select id, hex(s), hex(x) from t order by id";
    assert_eq!(line(query_rows(&mut s, all)), "1,C3A9,61C3A9|2,61,71");
    exec_ok(
        &mut s,
        "create table k as select binary 'ab' b, cast('c' as binary(2)) c",
    );
    assert_eq!(
        line(query_rows(&mut s, "select hex(b), hex(c) from k")),
        "6162,6300"
    );
}
