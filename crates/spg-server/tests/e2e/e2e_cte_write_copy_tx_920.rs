//! A data-modifying WITH query in a transaction that keeps its own copy of
//! the database (a server logging no WAL): its rows stay the transaction's
//! when another connection commits in between and the copy is brought up to
//! date.

use crate::common;
use crate::e2e_table_locks_920::{connect, ok, q, unique_dir};

#[test]
fn a_transactions_with_query_keeps_its_rows() {
    let dir = unique_dir();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_pgwire()
        .spawn();
    let _guard = common::ChildGuard(raw);
    let addr = addrs.pgwire.expect("pgwire");
    let mut a = connect(&addr);
    let mut b = connect(&addr);
    ok(&mut a, "create table x (k int)");
    ok(&mut a, "insert into x values (1), (2)");
    ok(&mut a, "begin");
    let with = "with c as (insert into x values (50) returning k) select count(*) from x";
    assert_eq!(ok(&mut a, with), ["2"], "{with}");
    let update =
        "with c as (update x set k = k + 10 where k = 1 returning k) select count(*) from x";
    assert_eq!(ok(&mut a, update), ["3"], "{update}");
    // another connection commits: the copy is brought up to date
    ok(&mut b, "insert into x values (60)");
    let all = "select string_agg(k::text, ',' order by k) from x";
    assert_eq!(ok(&mut a, all), ["2,11,50,60"]);
    ok(&mut a, "commit");
    assert_eq!(ok(&mut b, all), ["2,11,50,60"]);
    // and the row the WITH query updated is written by another connection
    ok(&mut b, "set lock_timeout = '2s'");
    assert_eq!(
        q(&mut b, "update x set k = 12 where k = 11"),
        Ok(Vec::new())
    );
    assert_eq!(ok(&mut b, all), ["2,12,50,60"]);
}
