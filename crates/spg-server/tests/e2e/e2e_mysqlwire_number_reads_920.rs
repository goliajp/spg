//! 9.2.0 — a string where MySQL takes a number, as MySQL 9.7 reads it: a
//! TEXT or BLOB column's leading number with no warning, a VARBINARY or
//! BINARY one's characters with warning 1292, in arithmetic, comparisons,
//! truth values, math functions, aggregates and casts. SPG read `z + 0`
//! over a BLOB of `'3y'` as the integer its bytes are (13177), took every
//! BLOB for true, warned of TEXT columns, so a strict UPDATE failed, and
//! refused an IN list of numbers.

use std::net::TcpStream;

use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, exec_ok, query_rows, spawn};

/// The one value of `sql`, then each warning's text after a bar.
fn read(s: &mut TcpStream, sql: &str) -> String {
    let rows = query_rows(s, sql);
    let mut out: Vec<String> = rows
        .into_iter()
        .flatten()
        .map(|v| v.unwrap_or_else(|| "NULL".into()))
        .collect();
    for w in query_rows(s, "show warnings") {
        let text = w[2].clone().unwrap();
        out.push(text.replace("Truncated incorrect ", ""));
    }
    out.join("|")
}

#[test]
fn a_string_column_reads_as_its_leading_number() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "nr");
    exec_ok(
        &mut s,
        "create table b (z blob, w varbinary(5), v binary(3), x text, s varchar(5), j int)",
    );
    exec_ok(
        &mut s,
        "insert into b values ('3y', '4z', '5w', '6a', '1q', 1)",
    );
    for (expr, want) in [
        ("z + 0", "3"),
        ("x + 0", "6"),
        ("w * 1", "4|DOUBLE value: '4z'"),
        ("v - 0", "5|DOUBLE value: '5w\\x00'"),
        ("1 / x", "0.16666666666666666"),
        ("z % 2", "1"),
        ("x div 4", "1"),
        ("-z", "-3"),
        ("-w", "-4|DOUBLE value: '4z'"),
        ("z = 3", "1"),
        ("3 = x", "0"),
        ("x >= 6", "1"),
        ("z > j", "1"),
        ("z <> 4", "1"),
        ("7 <=> x", "0"),
        ("s <=> 1", "1|DOUBLE value: '1q'"),
        ("s in (1, 3)", "1|DOUBLE value: '1q'"),
        ("z in (1, 3)", "1"),
        ("x & 7", "6"),
        ("~x", "18446744073709551609"),
        ("not z", "0"),
        ("x and 1", "1"),
        ("x xor 1", "0"),
        ("z is true", "1"),
        ("(select b.z + 0)", "3"),
        ("case when x then 1 else 0 end", "1"),
        ("if(z, 1, 0)", "1"),
        ("abs(z)", "3"),
        ("mod(x, 4)", "2"),
        ("round(x)", "6"),
        ("cast(z as double)", "3"),
        ("cast(x as double)", "6"),
        ("cast(z as signed)", "3|INTEGER value: '3y'"),
        ("cast(w as decimal(5,2))", "4.00|DECIMAL value: '4z'"),
        ("sum(z)", "3"),
        ("avg(x)", "6"),
        ("sum(w)", "4|DOUBLE value: '4z'"),
        ("sum(x) over ()", "6"),
        ("(select sum(z) from b i where i.z = b.z)", "3"),
        ("exists(select 1 from b i where i.x + 0 = b.z + 3)", "1"),
        ("1 in (select i.x - 5 from b i)", "1"),
        ("x + 0 in (select 6 from b i)", "1"),
        ("(x + 0, 1) in (select i.z + 3, 1 from b i)", "1"),
        ("(x + 0, 1) = (select i.z + 3, 1 from b i)", "1"),
        ("(select q + 0 from (select x q from b) d)", "6"),
        (
            "(select q + 0 from (select concat(x, 'k') q from b) d)",
            "6|DOUBLE value: '6ak'",
        ),
        (
            "(select q + 0 from (select x'337a' q) d)",
            "3|DOUBLE value: '3z'",
        ),
    ] {
        assert_eq!(
            read(&mut s, &format!("select {expr} from b")),
            want,
            "{expr}"
        );
    }
    let cte = "with c as (select x q from b) select q + 0 from c";
    assert_eq!(read(&mut s, cte), "6");
    let joined = "select count(*) from b l join b r on l.x + 0 = r.z + 3 having count(*) + 0";
    assert_eq!(read(&mut s, joined), "1");
    let sorted = "select x from b group by x + 0, x order by x + 0";
    assert_eq!(read(&mut s, sorted), "6a");
    assert_eq!(
        read(&mut s, "select x + 0 from b union all select z + 0 from b"),
        "6|3"
    );
}

#[test]
fn a_blob_is_as_true_as_its_number() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "tr");
    exec_ok(&mut s, "create table b (id int, z blob, x text)");
    exec_ok(
        &mut s,
        "insert into b values (1, 'a', 'a'), (2, '1', '1'), (3, '0', '0'), (4, '0.5', '0.5'), \
         (5, '', ''), (6, null, null)",
    );
    for sql in [
        "select id from b where z",
        "select id from b where x",
        "select id from b where z is true",
    ] {
        assert_eq!(read(&mut s, sql), "2|4", "{sql}");
    }
    let mut ifs = |e: &str| read(&mut s, &format!("select if({e}, 1, 0)"));
    assert_eq!(ifs("'a'"), "0|DOUBLE value: 'a'");
    assert_eq!(ifs("'1'"), "1");
    assert_eq!(ifs("0.0"), "0");
    let mut s = auth_open_mode_with_db(&addr, "tr");
    exec_ok(&mut s, "delete from b where z");
    assert_eq!(read(&mut s, "select id from b order by id"), "1|3|5|6");
    exec_ok(&mut s, "update b set id = 9 where not x");
    assert_eq!(read(&mut s, "select id from b order by id"), "6|9|9|9");
}

#[test]
fn a_write_reads_a_text_column_without_a_warning() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "wr");
    exec_ok(
        &mut s,
        "create table b (id int primary key, x text, n int, s varchar(5))",
    );
    exec_ok(&mut s, "insert into b values (1, '6a', 0, '4')");
    exec_ok(&mut s, "update b set n = x + 0");
    assert_eq!(read(&mut s, "select n from b"), "6");
    exec_ok(
        &mut s,
        "insert into b values (1, '7', 0, '4') on duplicate key update n = x + 1",
    );
    assert_eq!(read(&mut s, "select n from b"), "7");
    exec_ok(&mut s, "create table o (d double)");
    exec_ok(&mut s, "insert into o select sum(s) from b");
    exec_ok(&mut s, "insert into o values ((select avg(s) + 1 from b))");
    exec_ok(&mut s, "create table c as select sum(s) q from b");
    assert_eq!(
        read(&mut s, "select d from o union all select q from c"),
        "4|5|4"
    );
    exec_ok(&mut s, "update o set d = (select sum(s) + 2 from b)");
    assert_eq!(read(&mut s, "select d from o"), "6|6");
    exec_ok(&mut s, "delete from o where d > (select sum(s) from b)");
    assert_eq!(read(&mut s, "select count(*) from o"), "0");
    let plan = query_rows(&mut s, "explain select sum(s) from b");
    assert_ne!(plan.len(), 0);
    // the column of the name is the qualified table's own
    exec_ok(&mut s, "create table a (id int, s int, n varchar(5))");
    exec_ok(&mut s, "insert into a values (1, 10, '7')");
    let both = "select sum(a.s), sum(b.s), sum(a.n), sum(b.n) from a join b on a.id = b.id";
    assert_eq!(read(&mut s, both), "10|4|7|7");
}

#[test]
fn an_enum_or_set_reads_as_its_ordinal() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "en");
    exec_ok(
        &mut s,
        "create table t (id int, e enum('a','b','c'), m set('x','y','z'), x text)",
    );
    exec_ok(
        &mut s,
        "insert into t values (1, 'b', 'x,z', '1k'), (2, 'c', 'y', '1')",
    );
    for (expr, want) in [
        ("sum(e)", "5"),
        ("sum(m)", "7"),
        ("sum(e) over () limit 1", "5"),
        ("e + x where id = 1", "3"),
        ("m & 4 where id = 1", "4"),
        ("-e where id = 1", "-2"),
        ("abs(e) where id = 1", "2"),
        ("e in (2, 9) where id = 1", "1"),
        ("e <=> 2 where id = 1", "1"),
        ("id where e = 2", "1"),
        ("id where e > 2", "2"),
        ("id where e", "1|2"),
        ("cast(m as decimal(5,2)) where id = 1", "5.00"),
        ("cast(e as signed) where id = 2", "3"),
    ] {
        let (item, rest) = expr.split_once(" where ").unwrap_or((expr, "true"));
        let (item, limit) = item.split_once(" limit ").unwrap_or((item, "9"));
        let sql = format!("select {item} from t where {rest} limit {limit}");
        assert_eq!(read(&mut s, &sql), want, "{sql}");
    }
    let join = "from t a join t b on a.id = b.id";
    assert_eq!(
        read(&mut s, &format!("select b.e + 0 {join} order by 1")),
        "2|3"
    );
    assert_eq!(
        read(
            &mut s,
            "select m.m + 0 from t m cross join (select 1) d where m.id = 1"
        ),
        "5"
    );
    assert_eq!(
        read(&mut s, &format!("select b.id {join} where b.e > 2")),
        "2"
    );
    assert_eq!(read(&mut s, &format!("select sum(b.e) {join}")), "5");
}
