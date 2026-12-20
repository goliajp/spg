//! 9.2.0 — CHECKSUM TABLE gives the number MySQL 9.7.4 gives for the same
//! rows: every number below was read from it. What a table needs no such
//! number for is refused.

use crate::e2e_mysqlwire_query::{
    auth_open_mode, err_of, exec_ok, query_rows, query_scalar, spawn,
};
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

/// A table's columns, what is run on it, and its checksum.
type Case = (&'static str, &'static str, u32);

#[rustfmt::skip]
const CASES: &[Case] = &[
    ("(a int)", "insert into t values(1)", 3459908756),
    ("(a int not null)", "insert into t values(1)", 3036305396),
    ("(a int)", "insert into t values(null)", 205926545),
    ("(a int, b int)", "insert into t values(1,2)", 3137317242),
    ("(a int, b int)", "insert into t values(1,null)", 1293562109),
    ("(a int,b int,c int,d int,e int,f int,g int,h int,i int)", "insert into t values(1,2,3,4,5,6,7,8,9),(null,2,3,4,5,6,7,null,null)", 3257107631),
    ("(a tinyint)", "insert into t values(-5)", 3399788187),
    ("(a smallint)", "insert into t values(-5)", 2551705194),
    ("(a mediumint)", "insert into t values(-5)", 1392484264),
    ("(a bigint)", "insert into t values(-5)", 1100758764),
    ("(a bigint unsigned)", "insert into t values(18446744073709551615)", 3319148566),
    ("(a float)", "insert into t values(1.5)", 186292610),
    ("(a double)", "insert into t values(1.1)", 714373583),
    ("(a decimal(10,2))", "insert into t values(123.45),(-123.45)", 1428154511),
    ("(a decimal(20,10))", "insert into t values(1234567890.0123456789)", 3199519480),
    ("(a varchar(10))", "insert into t values('abc')", 2375558744),
    ("(a varchar(10))", "insert into t values('')", 2282172566),
    ("(a char(5))", "insert into t values('abc')", 4056736574),
    ("(a char(5) charset latin1)", "insert into t values('abc')", 3385375490),
    ("(a blob)", "insert into t values(x'00ff')", 1830381637),
    ("(a binary(4))", "insert into t values(x'0102')", 3451834618),
    ("(a varbinary(4))", "insert into t values(x'0102')", 3071203237),
    ("(a date)", "insert into t values('2026-12-17')", 3312054122),
    ("(a datetime)", "insert into t values('2026-12-17 11:12:13')", 1695428438),
    ("(a datetime(6))", "insert into t values('2026-12-17 11:12:13.123456')", 2038572246),
    ("(a datetime(3))", "insert into t values('2026-12-17 11:12:13.123')", 509188809),
    ("(a timestamp)", "insert into t values('2026-12-17 11:12:13')", 3547631706),
    ("(a timestamp(6))", "insert into t values('2026-12-17 11:12:13.123456')", 2736125777),
    ("(a time)", "insert into t values('11:12:13'),('-01:02:03')", 47998921),
    ("(a time(6))", "insert into t values('-11:12:13.123456')", 143630433),
    ("(a year)", "insert into t values(2026)", 1467404596),
    ("(a enum('x','y'))", "insert into t values('y')", 247852067),
    ("(a set('x','y','z'))", "insert into t values('x,z')", 2426501504),
    ("(a json)", r#"insert into t values('{"a": 1, "bc": [1,2]}')"#, 431648752),
    ("(a int, b int as (a+1), c int as (a+2) stored)", "insert into t(a) values(1)", 55124584),
    ("(a bool)", "insert into t values(true)", 2546777497),
    ("(a int)", "", 0),
    ("(a int)", "insert into t values(1),(2)", 2865344526),
    ("(id int primary key auto_increment, n varchar(20), p decimal(5,1), c datetime default '2020-01-02 03:04:05')", "insert into t(n,p) values('foo',1.5),(null,null),('bar',-2.5)", 3968863757),
    ("(a int, b int invisible)", "insert into t(a,b) values(1,2)", 3137317242),
    ("(a vector(2))", "insert into t values('[1,2]')", 4078991033),
    ("(a int default 5)", "insert into t values(null)", 999866531),
    ("(a varchar(5) default 'x')", "insert into t values(null)", 2351109763),
    ("(a varchar(5) default 'x', b int)", "insert into t values(null, null)", 2628034913),
    ("(a char(2) default 'x')", "insert into t values(null)", 4021710042),
    ("(a timestamp null default current_timestamp)", "insert into t values(null)", 205926545),
    ("(a int default (3+4))", "insert into t values(null)", 205926545),
    ("(a date default '2020-01-02')", "insert into t values(null)", 1460931508),
    ("(a decimal(5,1))", "insert into t values(null)", 510968429),
    ("(a datetime, b time, c timestamp null, d datetime(6))", "insert into t values(null,null,null,null)", 1629657230),
    ("(a enum('x','y') default 'y')", "insert into t values(null)", 1022594721),
    ("(a enum('x','y'))", "insert into t values(null)", 3539857293),
    ("(a bit(5))", "insert into t values(null)", 3539857293),
    ("(a int)", "insert into t values(null); alter table t alter a set default 9", 1900969755),
    ("(b int)", "insert into t values(3); alter table t add a int default 4", 3719426523),
    ("(a text)", "insert into t values(null)", 4278190080),
    ("(a json)", "insert into t values(null)", 147395522),
    ("(a varchar(10))", "insert into t values('é')", 264640521),
    ("(a varchar(10) charset latin1)", "insert into t values('é')", 305169424),
    ("(a char(5))", "insert into t values('é')", 1743423427),
    ("(a char(5) charset utf8mb3)", "insert into t values('é')", 895933633),
    ("(a char(5) charset ascii)", "insert into t values('e')", 2139733741),
    ("(a char(5) charset binary)", "insert into t values('e')", 1226593113),
    ("(a varchar(5) charset utf16)", "insert into t values('e')", 2109936159),
    ("(a int, b int as (a+1) stored)", "insert into t(a) values(1)", 3137317242),
    ("(a int, b int as (a+1) virtual, c int)", "insert into t(a,c) values(1,7)", 2351674687),
    ("(a int, b varchar(5) as (a+1) virtual, c int)", "insert into t(a,c) values(1,7)", 2975621895),
    ("(a int, b int as (a+1) virtual not null, c int)", "insert into t(a,c) values(1,7)", 3592971858),
    ("(a int, b int as (a+1) virtual)", "insert into t(a) values(1),(5),(9)", 428176497),
    ("(a set('a','b','c','d','e','f','g','h','i'))", "insert into t values('a,i')", 742471750),
    ("(a set('a','b','c','d','e','f','g','h','i','j','k','l','m','n','o','p','q'))", "insert into t values('a,q')", 596462535),
    ("(a set('a1','b1','c1','d1','e1','f1','g1','h1','i1','a2','b2','c2','d2','e2','f2','g2','h2','i2','a3','b3','c3','d3','e3','f3','g3','h3','i3','a4','b4','c4','d4','e4','f4'))", "insert into t values('a1,f4')", 4121319320),
    ("(a enum('x','y'))", "insert into t values('zz')", 3771436303),
    ("(a time(3))", "insert into t values('-11:12:13.123'),('01:02:03.004')", 1799960321),
    ("(a time(1))", "insert into t values('-11:12:13.1'),('-00:00:00.5')", 1657366684),
    ("(a time(4))", "insert into t values('-11:12:13.1234')", 793815544),
    ("(a time)", "insert into t values('-838:59:59'),('00:00:00')", 3862185849),
    ("(a datetime(1))", "insert into t values('2026-12-17 11:12:13.1')", 2965044349),
    ("(a datetime(5))", "insert into t values('2026-12-17 11:12:13.12345')", 3377642740),
    ("(a timestamp(2))", "insert into t values('2026-12-17 11:12:13.12')", 1356427228),
    ("(a decimal(9,9), b decimal(65,30), c decimal(5), d decimal(3,3))", "insert into t values(-0.123456789,-12345678901234567890123456789012345.1234567890123456789,-12345,0.005)", 2220888072),
    ("(a varchar(5) not null, b int)", "insert into t values('abc',1)", 2165332713),
    ("(a varchar(1),b int,c int,d int,e int,f int,g int,h int)", "insert into t values('a',2,3,4,5,6,7,null)", 2085217613),
    ("(a int,b int,c int,d int,e int,f int,g int)", "insert into t values(1,2,3,4,5,6,7)", 4229475711),
    ("(a float(7,2), b double(7,2), c float)", "insert into t values(1.25,2.5,0.1)", 515377078),
    ("(a double, b float)", "insert into t values(-0.0,-0.0)", 2457802233),
    ("(a year, b year)", "insert into t values(0,1901)", 844341723),
    ("(a binary(4), b binary(3))", "insert into t values('ab',null)", 1773221874),
    ("(a json)", r#"insert into t values('{"b":1.50,"aa":"é\\n","a":[true,null,1e3,-0.0]}')"#, 2135548677),
    ("(a json)", r#"insert into t values('"x"'),('12345678901234567890'),('1.0')"#, 3040891629),
    ("(a longtext, b tinytext, c mediumblob, d tinyblob, e longblob, f mediumtext)", "insert into t values('a','b','c','d','e','f')", 2872957113),
    ("(a int, b varchar(3))", "insert into t values(1,'a'),(1,'a')", 2827878782),
    ("(a varbinary(3), b blob default ('q'))", "insert into t values(null,null)", 4278190080),
    ("(a0 int,a1 int,a2 int,a3 int,a4 int,a5 int,a6 int,a7 int,a8 int,a9 int,a10 int,a11 int,a12 int,a13 int,a14 int)", "insert into t(a0,a5) values(1,6)", 754436042),
    ("(a0 varchar(3),a1 int,a2 int,a3 int,a4 int,a5 int,a6 int,a7 int,a8 int,a9 int,a10 int,a11 int,a12 int,a13 int,a14 int,a15 int)", "insert into t(a0,a5) values('q',6)", 596478101),
    ("(a varchar(1),b int,c int,d int,e int,f int,g int,h int)", "insert into t values(null,null,3,4,5,6,7,null)", 357034128),
    ("(a varchar(5) collate utf8mb4_bin, b char(3) charset latin1 default 'é')", "insert into t values('A',null)", 441960764),
    ("(a int, b varchar(3) as (concat(a,'')), c int as (a+1) stored)", "insert into t(a) values(null)", 2940606693),
    ("(a int, b varchar(8) default (concat('a','b')), c int default (1))", "insert into t values(1,null,null)", 1956056120),
    ("(a int not null default 7, b int)", "insert into t(b) values(null)", 2776830460),
    ("(a double default 1.5, b float default 2.5, c year default 2020, d time default '01:02:03', e set('a','b') default 'b', f binary(3) default 'x', g varbinary(4) default 'yy', h bigint default -1, i datetime(2) default '2020-01-02 03:04:05.12', j boolean default true)", "insert into t values(null,null,null,null,null,null,null,null,null,null)", 1834548213),
    ("(a text default ('abc'), b json default ('{}'), c blob default ('x'))", "insert into t values(null,null,null)", 147395522),
    ("(a json)", r#"insert into t values('{"z":{"bb":1,"a":2},"b":[],"c":{},"d":"\\u00e9\\"/","n":1e100,"f":0.1}')"#, 2565810821),
    ("(a char(3) charset latin1, b varchar(3) charset latin1)", "insert into t values('€','€')", 3872267544),
    ("(a varchar(5), b char(5))", "insert into t values('a  ','a  ')", 449422949),
    ("(a char(0), b binary(0), c varchar(0))", "insert into t values('','','')", 1633981859),
    ("(a json)", r#"insert into t values('[1.10, "a", 2.0e0, 18446744073709551615, -5]')"#, 1771507678),
    ("(a char(3) charset ucs2, b varchar(3) charset ucs2)", "insert into t values('é','é')", 548009180),
    ("(a char(3) charset utf32, b varchar(3) charset utf32)", "insert into t values('a😀','😀')", 261341114),
    ("(a char(3) charset utf16le, b varchar(3) charset utf16le)", "insert into t values('a😀','😀')", 4130826671),
    ("(a char(3) charset utf16, b varchar(3) charset utf16)", "insert into t values('a😀','😀')", 1201064073),
    ("(a char(3) charset utf16 default 'q', b char(2) charset latin1, c varchar(3) charset utf16 default 'z', d enum('a','b') charset utf16)", "insert into t values(null,null,null,null)", 1469640114),
    ("(a enum('m0'), b int)", "insert into t values('m0',4)", 828200853),
    ("(a char(3) charset latin1, b varchar(3) charset latin1)", "insert into t values('€x','Ÿ')", 157904869),
    ("(a time(2) default '-00:00:01.25', b datetime(4), c timestamp(4) null default '2020-01-02 03:04:05.6789')", "insert into t values(null,null,null)", 868116565),
    ("(a decimal(10,0), b decimal(1,1), c decimal(18,9), d decimal(30,0))", "insert into t values(-1234567890,-0.5,-123456789.123456789,-123456789012345678901234567890),(null,null,null,null)", 3467931310),
    ("(a varchar(3) not null, b text not null, c json not null)", "insert into t values('','',cast('null' as json))", 634125391),
    ("(a json)", "insert into t values('[1.2345678901234567e-10,1.2345678901234567e-14,-1.2345678901234567e-15,2251799813685248.5,-4503599627370495.5,0.1234567890123456789,1.2345678901234567e-5,123456789.12345679,-1e-20,4503599627370496.0,0e5]')", 3481236321),
    ("(a json)", "insert into t values('[1.5e-13,1e-14,1.5e-14,1e-15,1.5e-15,1.5e-16,1e-16,1e-17,999999999999999.9,99999999999999.99]')", 1668819622),
    ("(a json)", r#"insert into t values('[1e14,1e15,1e16,123456789012345.5,1.5e-5,1e-10,0.00001234,123456789012345680000,18446744073709551616,-9223372036854775809,-9223372036854775808,1.7976931348623157e308,5e-324,100000000000000000000.5,1E2,0.1e1,-0,-0.0,0.30000000000000004,12345678901234567,1234567890123456.7,9007199254740993.0,1e21,1e-5,1e-4,3.0e-320]'),('{"k\\u0001":"\\b\\f\\n\\r\\t\\"\\\\\\/\\u001f\\u007f\\ud83d\\ude00","":1,"é":2,"zz":3,"a":1,"a":2, "ab":{"b":true,"a":false,"c":null}}'),('"s"'),('null'),('[]'),('{}'),('{ "x" : [ 1 , {} ] }')"#, 189426086),
    ("(a date)", "insert into t values('0000-00-00')", 1430786406),
    ("(a date not null)", "insert into t values('0000-00-00')", 4282505709),
    ("(a datetime)", "insert into t values('0000-00-00 00:00:00')", 2837978102),
    ("(a datetime not null)", "insert into t values('0000-00-00 00:00:00')", 3839933181),
    ("(a datetime(1))", "insert into t values('0000-00-00 00:00:00')", 2255851711),
    ("(a datetime(3))", "insert into t values('0000-00-00 00:00:00')", 2304390144),
    ("(a datetime(6))", "insert into t values('0000-00-00 00:00:00')", 3532371385),
    ("(a timestamp null)", "insert into t values('0000-00-00 00:00:00')", 1988518897),
    ("(a timestamp(3) null)", "insert into t values('0000-00-00 00:00:00')", 2563081319),
    ("(a timestamp(6) null)", "insert into t values('0000-00-00 00:00:00')", 21815026),
    ("(a date default '0000-00-00')", "insert into t values(null)", 4282505709),
    ("(a datetime(4) default '0000-00-00 00:00:00')", "insert into t values(null)", 3414111101),
    ("(a timestamp(4) null default '0000-00-00 00:00:00')", "insert into t values(null)", 257594702),
    ("(a date, b datetime, c timestamp null, d int)", "insert into t values('0000-00-00','0000-00-00','0000-00-00',1),('2026-12-17','2026-12-17 01:02:03','2026-12-17 01:02:03',2),(null,null,null,null)", 45312698),
    ("(a date primary key)", "insert into t values('0000-00-00'),('2026-01-02')", 2963615958),
    ("(a date)", "insert into t values('1000-01-01'),('9999-12-31'),('0001-01-01')", 3519437026),
    ("(a datetime(6))", "insert into t values('1000-01-01 00:00:00.000001'),('9999-12-31 23:59:59.999999'),('0001-01-01')", 1785181601),
    ("(a timestamp(6))", "insert into t values('1970-01-01 00:00:01'),('2038-01-19 03:14:07.999999')", 1319963805),
];

fn checksum(s: &mut std::net::TcpStream, table: &str) -> Option<String> {
    query_rows(s, &format!("CHECKSUM TABLE {table}"))
        .remove(0)
        .remove(1)
}

#[test]
fn a_checksum_is_the_number_mysql_gives() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(&mut s, "SET NAMES utf8mb4");
    exec_ok(&mut s, "SET sql_mode = ''");
    let mut wrong = Vec::new();
    for (columns, run, sum) in CASES {
        exec_ok(&mut s, &format!("CREATE TABLE t {columns}"));
        for sql in run.split("; ").filter(|sql| !sql.is_empty()) {
            exec_ok(&mut s, sql);
        }
        let got = checksum(&mut s, "t");
        if got != Some(sum.to_string()) {
            wrong.push(format!("{columns} {run}: {got:?}, not {sum}"));
        }
        exec_ok(&mut s, "DROP TABLE t");
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_checksum_follows_the_rows_and_not_their_order() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(&mut s, "CREATE TABLE big (a INT, b VARCHAR(10))");
    let rows = |of: &mut dyn Iterator<Item = u32>| {
        of.map(|n| format!("({n},'r{n}')"))
            .collect::<Vec<_>>()
            .join(",")
    };
    let all = rows(&mut (1..=1000));
    exec_ok(&mut s, &format!("INSERT INTO big VALUES {all}"));
    assert_eq!(checksum(&mut s, "big").as_deref(), Some("2839351999"));
    exec_ok(&mut s, "DELETE FROM big WHERE a % 2");
    assert_eq!(checksum(&mut s, "big").as_deref(), Some("3025558942"));
    query_rows(&mut s, "OPTIMIZE TABLE big");
    exec_ok(&mut s, "CREATE TEMPORARY TABLE same (a INT, b VARCHAR(10))");
    let even = rows(&mut (1..=500).rev().map(|n| n * 2));
    exec_ok(&mut s, &format!("INSERT INTO same VALUES {even}"));
    assert_eq!(checksum(&mut s, "same").as_deref(), Some("3025558942"));
}

/// A column made over the PostgreSQL protocol with no precision declared:
/// the numbers are MySQL's for a DATETIME where the second is whole, and for
/// a DATETIME(6) where it is not.
#[test]
fn a_postgresql_time_column_is_read_at_its_own_precision() {
    let dir = unique_dir();
    let (child, addrs) = crate::common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_pgwire()
        .with_mysqlwire()
        .spawn();
    let _guard = crate::common::ChildGuard(child);
    let mut pg = connect(addrs.pgwire.as_ref().unwrap());
    let mut s = auth_open_mode(addrs.mysqlwire.as_ref().unwrap());
    for (ty, value, sum) in [
        ("timestamp", "2026-01-01 00:00:00.1", Some(1_141_430_227)),
        ("timestamp", "2026-01-01 00:00:00.9", Some(670_721_545)),
        ("timestamptz", "2026-01-01 00:00:00.9+00", Some(670_721_545)),
        ("timestamp(2)", "2026-01-01 00:00:00.1", Some(3_196_735_402)),
        ("time", "01:02:03.1", Some(2_746_542_330u32)),
        ("time", "01:02:03.9", Some(3_225_835_808)),
        ("time(2)", "01:02:03.9", Some(485_033_432)),
        ("timestamp", "2026-12-17 11:12:13", Some(1_695_428_438)),
        ("time", "24:00:00", Some(2_386_360_474)),
        // what MySQL's columns do not hold
        ("timestamp", "infinity", None),
        ("timestamp", "-infinity", None),
        ("timestamptz", "infinity", None),
        ("timestamp", "10000-01-01", None),
        ("timestamp", "0002-01-01 BC", None),
        ("date", "infinity", None),
        ("date", "10000-01-01", None),
        ("date", "0002-01-01 BC", None),
    ] {
        ok(&mut pg, &format!("CREATE TABLE p (a {ty})"));
        ok(&mut pg, &format!("INSERT INTO p VALUES ('{value}')"));
        match sum {
            Some(sum) => {
                let got = checksum(&mut s, "p");
                assert_eq!(got, Some(sum.to_string()), "{ty} {value}");
            }
            None => {
                let (_, _, message) = err_of(&mut s, "CHECKSUM TABLE p");
                let want = "column 'a' has no MySQL row format";
                assert!(message.contains(want), "{ty} {value}: {message}");
            }
        }
        ok(&mut pg, "DROP TABLE p");
    }
    // past the last second a MySQL TIMESTAMP holds
    exec_ok(&mut s, "CREATE TABLE m (a TIMESTAMP NULL)");
    for value in ["2038-01-19 03:14:08", "1970-01-01 00:00:00"] {
        ok(&mut pg, "DELETE FROM m");
        ok(&mut pg, &format!("INSERT INTO m VALUES ('{value}')"));
        let (_, _, message) = err_of(&mut s, "CHECKSUM TABLE m");
        let want = "column 'a' has no MySQL row format";
        assert!(message.contains(want), "{value}: {message}");
    }
}

#[test]
fn a_table_mysql_has_no_row_format_for_is_refused() {
    let dir = unique_dir();
    let (child, addrs) = crate::common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_pgwire()
        .with_mysqlwire()
        .spawn();
    let _guard = crate::common::ChildGuard(child);
    let mut pg = connect(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "CREATE TABLE b5 (a bit(5))",
        "INSERT INTO b5 VALUES (B'10101')",
        "CREATE TABLE b8 (a bit(8))",
        "INSERT INTO b8 VALUES (B'10101010')",
        "CREATE TABLE b12 (a bit(12))",
        "INSERT INTO b12 VALUES (B'101010101111')",
        "CREATE TABLE ids (i int, u uuid)",
        "CREATE TABLE wide (n numeric)",
        "CREATE TABLE lists (l int[])",
        "CREATE TABLE keyed (i int)",
        "CREATE INDEX ON keyed ((i + 1))",
        "CREATE TABLE parted (a int) PARTITION BY LIST (a)",
        "CREATE TABLE parted_1 PARTITION OF parted FOR VALUES IN (1)",
        "CREATE TABLE parted_2 PARTITION OF parted FOR VALUES IN (2)",
        "INSERT INTO parted VALUES (1), (2)",
        "CREATE TABLE mixed (a int, b text) PARTITION BY LIST (a)",
        "CREATE TABLE mixed_1 (b text, a int)",
        "ALTER TABLE mixed ATTACH PARTITION mixed_1 FOR VALUES IN (1)",
    ] {
        ok(&mut pg, sql);
    }
    let mut s = auth_open_mode(addrs.mysqlwire.as_ref().unwrap());
    for (table, sum) in [
        ("b5", "2367056356"),
        ("b8", "3603482617"),
        ("b12", "4275793762"),
        ("parted", "2865344526"),
    ] {
        assert_eq!(checksum(&mut s, table).as_deref(), Some(sum), "{table}");
    }
    for (table, what) in [
        ("ids", "column 'u'"),
        ("wide", "column 'n'"),
        ("lists", "column 'l'"),
        ("mixed", "a partition with its columns in another order"),
        ("keyed", "a functional index's hidden column"),
    ] {
        let (_, _, message) = err_of(&mut s, &format!("CHECKSUM TABLE {table}"));
        assert!(
            message.contains(&format!("{what} has no MySQL row format")),
            "{message}"
        );
    }
    assert_eq!(query_scalar(&mut s, "SELECT 1"), "1");
}
