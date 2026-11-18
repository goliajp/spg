//! XMLTABLE over the wire: each column's declared type in the
//! RowDescription, and every refusal with PostgreSQL 18.6's SQLSTATE and
//! the position PostgreSQL points at, or none where it points nowhere.

use crate::e2e_array_type_oids_v7400::column_type_oids;
use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn the_columns_carry_their_declared_types() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    assert_eq!(
        column_type_oids(
            &mut s,
            "select * from xmltable('/r' passing '<r/>' columns o for ordinality, a int, b text, \
             d numeric(6,2), e xml, f bool, g float8, h bigint, i date)"
        ),
        vec![23, 23, 25, 1700, 142, 16, 701, 20, 1082]
    );
    ok(&mut s, "create table docs (id int, d xml)");
    ok(
        &mut s,
        "insert into docs values (1, '<r><x>5</x><x>6</x></r>')",
    );
    assert_eq!(
        one(
            &mut s,
            "select string_agg(t.v::text || ':' || t.o, ',') from docs, \
             xmltable('/r/x' passing d columns v int path '.', o for ordinality) t"
        ),
        "5:1,6:2"
    );
}

#[test]
fn a_refusal_has_postgresql_code_and_position() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    let at = |sql: &str, needle: &str, skip: usize| {
        Some((sql.find(needle).unwrap() + 1 + skip).to_string())
    };
    let cases: Vec<(&str, &str, &str, usize)> = vec![
        (
            "select * from xmltable('/r' passing (1) columns y int)",
            "42804",
            "(1)",
            1,
        ),
        (
            "select * from xmltable('/r' passing '<r' columns y int)",
            "2200N",
            "'<r'",
            0,
        ),
        (
            "select * from xmltable('/r' passing '<r/>' columns a int, a int)",
            "42601",
            ", a int",
            2,
        ),
        (
            "select * from xmltable('/r' passing '<r/>' columns a int default count(*))",
            "42803",
            "count(*)",
            0,
        ),
        (
            "select * from xmltable('/r' passing '<r/>' columns a int default 1 + count(*))",
            "42803",
            "count(*)",
            0,
        ),
        (
            "select * from xmltable('/r' passing '<r/>' columns a int path 'x' path 'y')",
            "42601",
            "path 'y'",
            0,
        ),
        (
            "select * from xmltable('/r' passing '<r/>' columns a int default 1 default 2)",
            "42601",
            "default 2",
            0,
        ),
        (
            "select * from xmltable('/r' passing '<r/>' columns a int null not null)",
            "42601",
            "not null",
            0,
        ),
        (
            "select * from xmltable('/r' passing '<r/>' columns a for ordinality, b for ordinality)",
            "42601",
            "b for",
            0,
        ),
        (
            "select * from xmltable('/r' passing '<r/>' columns a int default 'x')",
            "22P02",
            "'x'",
            0,
        ),
        (
            "select * from xmltable('/r' passing '<r/>' columns a bool default 1)",
            "42804",
            "1)",
            0,
        ),
        (
            "select * from xmltable('/r' passing '<r/>' columns a nosuch)",
            "42704",
            "nosuch",
            0,
        ),
        (
            "select * from xmltable(xmlnamespaces('u' as p, 'v' as p), '/r' passing '<r/>' columns a int)",
            "42601",
            "'v'",
            0,
        ),
        (
            "select * from xmltable(xmlnamespaces(default 'u', default 'v'), '/r' passing '<r/>' columns a int)",
            "42601",
            "default 'v'",
            0,
        ),
    ];
    for (sql, code, needle, skip) in cases {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some(code), "{sql}");
        assert_eq!(field(&e.body, b'P'), at(sql, needle, skip), "{sql}");
    }
    for (sql, code) in [
        (
            "select * from xmltable('/r' passing '<r/>' columns a int) t(b, c)",
            "42P10",
        ),
        (
            "select * from xmltable('/r' passing '<r><x/><x/></r>' columns a int path 'x')",
            "21000",
        ),
        (
            "select * from xmltable('/r' passing '<r/>' columns b int path 'zz' not null)",
            "22004",
        ),
        (
            "select * from xmltable(xmlnamespaces(default 'x'), '/r' passing '<r/>' columns a int)",
            "0A000",
        ),
        (
            "select * from xmltable(null passing '<r/>' columns a int)",
            "22004",
        ),
        (
            "select * from xmltable('/r[' passing '<r/>' columns a int)",
            "10608",
        ),
        (
            "select * from xmltable('/r' passing '<r/>' columns a int path '')",
            "10608",
        ),
        (
            "select * from xmltable('/r' passing xmlparse(content '<a/><b/>') columns a int)",
            "2200M",
        ),
        (
            "select * from xmltable('/r' passing '<r>abcd</r>' columns a varchar(3) path '.')",
            "22001",
        ),
        (
            "select * from xmltable('/r' passing '<r/>' columns a varchar(3) path 'x' default 'abcd')",
            "22001",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some(code), "{sql}");
        assert_eq!(field(&e.body, b'P'), None, "{sql}");
    }
}
