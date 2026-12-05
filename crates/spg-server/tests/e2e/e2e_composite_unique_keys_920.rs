//! 9.2.0 — a UNIQUE / PRIMARY KEY over a composite column compared the
//! stored JSON text, so `(1.0,a)` and `(1.00,a)` were two keys where
//! PostgreSQL 18.6's record `=` makes one: the second insert succeeded,
//! ON CONFLICT missed the row, and a unique index built over both rows
//! was accepted. Arrays of a composite type, stored as each record's
//! text, did the same. Expected values are PostgreSQL 18.6's.

use crate::common;
use crate::e2e_table_locks_920::{connect, q, unique_dir};

const DUP: &str = "23505 duplicate key value violates unique constraint";

/// `(statement, answer)`: rows joined by `,`, or `ERR <code message>#<detail>`.
const STEPS: [(&str, &str); 40] = [
    ("create type cnum as (n numeric, t text)", ""),
    ("create type cp as (x int, y text)", ""),
    ("create type nest as (c cnum, k int)", ""),
    ("create table uc(r cnum unique)", ""),
    ("insert into uc values (row(1.0,'a'))", ""),
    (
        "insert into uc values (row(1.00,'a'))",
        "ERR \"uc_r_key\"#Key (r)=((1.00,a)) already exists.",
    ),
    ("insert into uc values (row(1,'b'))", ""),
    (
        "insert into uc values (row(2,'a')), (row(2.0,'a'))",
        "ERR \"uc_r_key\"#Key (r)=((2.0,a)) already exists.",
    ),
    ("insert into uc values (row(null,'a'))", ""),
    (
        "insert into uc values (row(null,'a'))",
        "ERR \"uc_r_key\"#Key (r)=((,a)) already exists.",
    ),
    ("insert into uc values (null), (null)", ""),
    (
        "update uc set r = row(1.0,'a') where r = row(1,'b')::cnum",
        "ERR \"uc_r_key\"#Key (r)=((1.0,a)) already exists.",
    ),
    (
        "insert into uc values (row(1.0000,'a')) on conflict do nothing",
        "",
    ),
    (
        "insert into uc values (row(1.0000,'a')) on conflict (r) do update set r = row(9,'u')",
        "",
    ),
    (
        "insert into uc values (row(7.0,'q')), (row(7.00,'q')) on conflict do nothing",
        "",
    ),
    (
        "select r from uc order by 1",
        "(1,b),(7.0,q),(9,u),(,a),NULL,NULL",
    ),
    ("create table pk(r cnum primary key, v int)", ""),
    ("insert into pk values (row(5.0,'p'), 1)", ""),
    (
        "insert into pk values (row(5,'p'), 2)",
        "ERR \"pk_pkey\"#Key (r)=((5,p)) already exists.",
    ),
    (
        "insert into pk values (row(5,'p'), 3) on conflict (r) do update set v = excluded.v",
        "",
    ),
    ("select * from pk", "(5.0,p)|3"),
    ("create table nc(r nest unique)", ""),
    ("insert into nc values (row(row(1.0,'a')::cnum, 1))", ""),
    (
        "insert into nc values (row(row(1.00,'a')::cnum, 1))",
        "ERR \"nc_r_key\"#Key (r)=((\"(1.00,a)\",1)) already exists.",
    ),
    ("create table ar(id int, a cnum[] unique)", ""),
    ("insert into ar values (1, array[row(1.0,'a')::cnum])", ""),
    (
        "insert into ar values (2, array[row(1.00,'a')::cnum])",
        "ERR \"ar_a_key\"#Key (a)=({\"(1.00,a)\"}) already exists.",
    ),
    (
        "insert into ar values (3, array[row(1.00,'a')::cnum]) \
         on conflict (a) do update set id = excluded.id",
        "",
    ),
    ("select * from ar", "3|{\"(1.0,a)\"}"),
    ("create table mc(id int, r cnum, unique(id, r))", ""),
    ("insert into mc values (1, row(1.0,'a'))", ""),
    (
        "insert into mc values (1, row(1.00,'a'))",
        "ERR \"mc_id_r_key\"#Key (id, r)=(1, (1.00,a)) already exists.",
    ),
    ("create table uq2(id int, r cnum)", ""),
    ("create unique index uq2_r on uq2(r)", ""),
    ("insert into uq2 values (1, row(1.0,'a'))", ""),
    (
        "insert into uq2 values (2, row(1.00,'a'))",
        "ERR \"uq2_r\"#Key (r)=((1.00,a)) already exists.",
    ),
    (
        "insert into uq2 values (2, row(1.00,'a')) on conflict (r) do update set id = 9",
        "",
    ),
    ("select * from uq2", "9|(1.0,a)"),
    ("create table cpu(r cp unique)", ""),
    ("insert into cpu values (row(1,'a')), (row(1,'A'))", ""),
];

/// A unique index or constraint added over rows already holding equal
/// records is refused.
const LATE: [(&str, &str); 6] = [
    ("create table late(id int, r cnum)", ""),
    (
        "insert into late values (1, row(1.0,'a')), (2, row(1.00,'a'))",
        "",
    ),
    (
        "create unique index late_r on late(r)",
        "could not create unique index \"late_r\"#Key (r)=((1.0,a)) is duplicated.",
    ),
    (
        "alter table late add constraint late_u unique (r)",
        "could not create unique index \"late_u\"#Key (r)=((1.0,a)) is duplicated.",
    ),
    ("create table late2(id int, a cnum[])", ""),
    (
        "insert into late2 values (1, array[row(1.0,'a')::cnum]), (2, array[row(1.00,'a')::cnum])",
        "",
    ),
];

fn answer(s: &mut std::net::TcpStream, sql: &str) -> String {
    match crate::e2e_table_locks_920::q_full(s, sql) {
        Ok(rows) => rows.join(","),
        Err((code, detail)) => format!("ERR {code}#{detail}"),
    }
}

#[test]
fn equal_records_are_one_unique_key() {
    let dir = unique_dir();
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .spawn();
    let _guard = common::ChildGuard(child);
    let mut s = connect(&addrs.pgwire.expect("pgwire"));
    for (sql, want) in STEPS {
        let want = want.replace("ERR \"", &format!("ERR {DUP} \""));
        assert_eq!(answer(&mut s, sql), want, "{sql}");
    }
    for (sql, want) in LATE {
        let got = answer(&mut s, sql);
        if want.is_empty() {
            assert_eq!(got, "", "{sql}");
        } else {
            let (msg, detail) = want.split_once('#').unwrap();
            assert!(
                got.starts_with("ERR 23505 ") && got.contains(msg),
                "{sql}: {got}"
            );
            assert!(got.ends_with(&format!("#{detail}")), "{sql}: {got}");
        }
    }
    let late2 = answer(&mut s, "create unique index late2_a on late2(a)");
    assert!(
        late2.starts_with("ERR 23505 ")
            && late2.ends_with("#Key (a)=({\"(1.0,a)\"}) is duplicated."),
        "{late2}"
    );
    assert_eq!(q(&mut s, "select count(*) from late").unwrap(), ["2"]);
}
