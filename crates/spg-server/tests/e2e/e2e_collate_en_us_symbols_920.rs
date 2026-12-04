//! 9.2.0 — on an `en_US.utf8` database, values where digits or currency
//! signs stand next to punctuation order as PostgreSQL 18.6's glibc
//! collation orders them, in a comparison, a sort and an index alike.
//! glibc leaves the next-to-last character of a run of such characters
//! out of its second level when a letter follows the run, so `$!C` is
//! decided before case against `!$c`. Expected values are PostgreSQL
//! 18.6's for the same statements.

use crate::common;
use crate::e2e_drop_column_920::one;
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

#[test]
fn symbols_beside_punctuation_order_as_pg() {
    check("en_US.utf8");
}

/// The spelling `CREATE DATABASE ... LOCALE 'en_US.UTF-8'` stores.
#[test]
fn the_utf_8_spelling_orders_the_same() {
    check("en_US.UTF-8");
}

fn check(lc_collate: &str) {
    let dir = unique_dir();
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .env("SPG_LC_COLLATE", lc_collate)
        .spawn();
    let _guard = common::ChildGuard(child);
    let mut s = connect(&addrs.pgwire.expect("pgwire"));
    assert_eq!(
        one(
            &mut s,
            "select datcollate from pg_database where datname = current_database()"
        ),
        lc_collate
    );
    for (sql, want) in [
        (
            "select '!$c' < '$!C', '$!c' < '!$C', '1!é' < '1É', '1!1é' < '11É', \
             '1!2a' < '12A', '€!c' < '!€C', '!$c' < '$!C' collate \"en_US\", '1!!é' < '1É'",
            "f|t|f|t|f|t|f|t",
        ),
        (
            "select string_agg((a < b)::text, ',') from (values ('$!c©]','!$<C{'), \
             ('$c','$C'), ('$!c','!$C'), ('$!c]','!$<C{'), ('c©','C{'), ('$!c©]','!$<c{'), \
             ('!$c','$!C'), ('$a','a$'), ('€!c','!€C'), ('$-c','-$C')) v(a, b)",
            "true,true,true,true,true,false,false,true,true,true",
        ),
        (
            "select string_agg(v, ',' order by v) from (values ('$!c©]'), ('!$<C{'), ('$c'), \
             ('$C'), ('!$C'), ('$!c'), ('c©'), ('C{'), ('!$<c{'), ('12A'), ('1!2a'), ('1!é'), \
             ('1É')) x(v)",
            "!$<c{,$!c,$!c©],!$<C{,$c,!$C,$C,12A,1!2a,1É,1!é,c©,C{",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    for sql in [
        "create table coll (v text)",
        "insert into coll values ('$!c©]'), ('!$<C{'), ('$c'), ('$C'), ('!$C'), ('$!c'), \
         ('12A'), ('1!2a')",
        "create index on coll (v)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "select string_agg(v, ',' order by v) from coll",
            "$!c,$!c©],!$<C{,$c,!$C,$C,12A,1!2a",
        ),
        (
            "select v from coll where v > '!$<C{' order by v",
            "$c,!$C,$C,12A,1!2a",
        ),
        (
            "select v from coll where v < '1!2a' and v > '$!c' order by v",
            "$!c©],!$<C{,$c,!$C,$C,12A",
        ),
        ("select count(*) from coll where v = '$!C'", "0"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
}
