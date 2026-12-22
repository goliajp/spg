//! The rule against the signatures PostgreSQL 18.6 accepts: `name`, the
//! argument count, how many signatures it refuses, and the accepted ones as
//! type oids (0 an untyped literal).

use alloc::collections::BTreeSet;
use alloc::vec::Vec;

use super::{CERTAIN, UNKNOWN, judged, overloads, takes};
use crate::system_catalog::PG_PROC_FUNCS;

const ACCEPTED: &str = include_str!("../../../tests/fixtures/constant_call_signatures.tsv");

fn signatures(count: usize) -> Vec<Vec<i64>> {
    let mut all: Vec<Vec<i64>> = alloc::vec![Vec::new()];
    for _ in 0..count {
        all = (all.iter())
            .flat_map(|head| {
                core::iter::once(UNKNOWN).chain(CERTAIN).map(|t| {
                    let mut s = head.clone();
                    s.push(t);
                    s
                })
            })
            .collect();
    }
    all.retain(|s| s.iter().any(|t| *t != UNKNOWN));
    all
}

#[test]
fn every_judged_name_takes_exactly_what_postgresql_takes() {
    let (mut pairs, mut refused, mut accepted) = (0, 0, 0);
    for line in ACCEPTED.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        let [name, count, refused_there, taken] = f[..] else {
            panic!("{line}");
        };
        let count: usize = count.parse().unwrap();
        let oids = overloads(name, count).unwrap_or_else(|| panic!("{name}/{count}"));
        let listed = PG_PROC_FUNCS
            .iter()
            .filter(|(_, n, _, k, _)| *n == name && usize::try_from(*k) == Ok(count))
            .map(|(oid, ..)| *oid);
        assert_eq!(oids, Vec::from_iter(listed), "{name}/{count}");
        let taken: BTreeSet<Vec<i64>> = (taken.split(';').filter(|s| !s.is_empty()))
            .map(|s| s.split(',').map(|t| t.parse().unwrap()).collect())
            .collect();
        let (yes, no): (Vec<_>, Vec<_>) =
            (signatures(count).into_iter()).partition(|given| takes(oids, given));
        assert_eq!(BTreeSet::from_iter(yes), taken, "{name}/{count}");
        assert_eq!(no.len(), refused_there.parse().unwrap(), "{name}/{count}");
        pairs += 1;
        refused += no.len();
        accepted += taken.len();
    }
    assert_eq!(judged::JUDGED.len(), pairs);
    assert_eq!((pairs, refused, accepted), (368, 251_880, 3_280));
}

#[test]
fn the_judged_names_are_in_order() {
    assert!(judged::JUDGED.is_sorted());
    for pair in [
        ("abs", 1),
        ("upper", 1),
        ("lower", 1),
        ("length", 1),
        ("date_trunc", 2),
        ("substr", 2),
        ("md5", 1),
    ] {
        assert!(overloads(pair.0, pair.1).is_some(), "{pair:?}");
    }
}

/// A MySQL session answers such a call as a row would, in a MERGE and in a
/// rule as in a SELECT; the refusal is PostgreSQL's.
#[test]
fn a_mysql_merge_and_rule_keep_their_answer() {
    use spg_storage::Value::Int;
    let mut e = crate::Engine::new();
    e.set_mysql_dialect(true);
    for sql in [
        "CREATE TABLE t (a int, w int)",
        "CREATE TABLE u (a int, w int)",
        "INSERT INTO t VALUES (1, 0)",
        "MERGE INTO t USING (SELECT 1 AS a) s ON t.a = s.a \
         WHEN MATCHED THEN UPDATE SET w = length(123)",
        "CREATE RULE r AS ON INSERT TO t WHERE length(7) = 1 \
         DO ALSO INSERT INTO u VALUES (NEW.a, length(7))",
        "INSERT INTO t VALUES (2, 0)",
    ] {
        e.execute(sql)
            .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
    }
    for (sql, want) in [
        (
            "SELECT a, w FROM t ORDER BY a",
            alloc::vec![[Int(1), Int(3)], [Int(2), Int(0)]],
        ),
        ("SELECT a, w FROM u", alloc::vec![[Int(2), Int(1)]]),
    ] {
        let crate::QueryResult::Rows { rows, .. } = e.execute(sql).unwrap() else {
            panic!("{sql}: no rows");
        };
        let got: Vec<_> = rows.iter().map(|r| r.values.clone()).collect();
        assert_eq!(got, want, "{sql}");
    }
}
