//! A DROP that takes several views reads the SQL-standard routine bodies
//! once for the whole statement, not once per view: the views it names,
//! and the views it takes along as dependents of a type.

use spg_engine::Engine;
use spg_engine::cost_counters::ROUTINE_BODY_PARSES;
use std::sync::atomic::Ordering::Relaxed;

const VIEWS: usize = 6;
const BODIES: u64 = 3;

fn with_bodies(e: &mut Engine) {
    for i in 1..=BODIES {
        e.execute(&format!(
            "CREATE FUNCTION b{i}() RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT {i}; END"
        ))
        .unwrap();
    }
}

fn parses(e: &mut Engine, sql: &str) -> u64 {
    let before = ROUTINE_BODY_PARSES.load(Relaxed);
    e.execute(sql).unwrap();
    ROUTINE_BODY_PARSES.load(Relaxed) - before
}

#[test]
fn drop_view_of_many_reads_the_bodies_once() {
    let _one_at_a_time = crate::one_at_a_time();
    let mut e = Engine::new();
    e.execute("CREATE TABLE t (a int)").unwrap();
    for i in 1..=VIEWS {
        e.execute(&format!("CREATE VIEW v{i} AS SELECT a FROM t"))
            .unwrap();
    }
    with_bodies(&mut e);
    let names: Vec<String> = (1..=VIEWS).map(|i| format!("v{i}")).collect();
    let n = parses(&mut e, &format!("DROP VIEW {} CASCADE", names.join(", ")));
    if !crate::counting("drop view body parses", n > 0) {
        return;
    }
    assert_eq!(n, BODIES, "each body is read once for the statement");
}

#[test]
fn drop_type_reads_the_bodies_once_for_the_views_it_takes() {
    let _one_at_a_time = crate::one_at_a_time();
    let mut e = Engine::new();
    e.execute("CREATE TYPE mood AS ENUM ('a', 'b')").unwrap();
    for i in 1..=VIEWS {
        e.execute(&format!("CREATE VIEW c{i} AS SELECT 'a'::mood AS m"))
            .unwrap();
    }
    with_bodies(&mut e);
    let n = parses(&mut e, "DROP TYPE mood CASCADE");
    if !crate::counting("drop type body parses", n > 0) {
        return;
    }
    assert_eq!(n, BODIES, "each body is read once for the statement");
}
