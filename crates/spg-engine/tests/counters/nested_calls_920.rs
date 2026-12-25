//! A call's type asked for its first argument's more than once, and so did
//! each argument its own: the work doubled or tripled with every level, and
//! 18 nested `abs` took seconds. The growth is read off a counter at small
//! depths first, so a doubling fails instead of running for hours.

use spg_engine::cost_counters::{EXPRESSION_TYPINGS, USER_TYPE_LOOKUPS};
use spg_engine::{Engine, QueryResult};
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::Relaxed;

/// What opens a level, what is innermost, and what closes a level.
type Form = (&'static str, &'static str, &'static str);

const BOTH: [Form; 9] = [
    ("abs(", "a", ")"),
    ("round(", "a", ")"),
    ("coalesce(", "a", ", 1)"),
    ("nullif(", "a", ", 0)"),
    ("greatest(", "a", ", 1)"),
    ("least(1, ", "a", ")"),
    ("CASE WHEN a > 0 THEN ", "a", " ELSE 1 END"),
    ("lower(", "b", ")"),
    ("-(", "a", ")"),
];

const POSTGRES: [Form; 11] = [
    ("own(", "a", ")"),
    ("overloaded(", "a", ")"),
    ("pg_catalog.abs(", "a", ")"),
    ("'x' || (", "b", ")"),
    ("(", "b", " || 'x')"),
    ("'1' + (", "a", ")"),
    ("1 + (", "a", ")"),
    ("(", "j", " -> 'k')"),
    ("(ARRAY[", "a", "])[1]"),
    ("date_trunc('day', ", "z", ")"),
    ("l2_normalize(", "v", ")"),
];

const MYSQL: [Form; 2] = [
    ("ifnull(", "a", ", 1)"),
    ("DATE_ADD(", "d", ", INTERVAL 1 DAY)"),
];

/// Levels a call may be nested here; the parser refuses a few more.
const DEEP: usize = 60;

fn nested((open, leaf, close): Form, n: usize) -> String {
    format!("{}{leaf}{}", open.repeat(n), close.repeat(n))
}

/// How deep `form` goes: an operator and its parentheses take two of the
/// parser's levels, a call or a CASE one.
fn deepest(e: &Engine, form: Form) -> usize {
    let fits = |n: &usize| e.prepare(&alone(form, *n)).is_ok();
    let n = (1..=DEEP).rev().find(fits).unwrap_or(0);
    let brackets = form.0.matches(['(', '[', '\'', '+']).count();
    let least = if brackets > 1 || form.0.starts_with(['(', '-']) {
        20
    } else {
        DEEP
    };
    assert!(n >= least, "{form:?}: {n} levels");
    n
}

/// `form` as a CASE's result, which is typed as written, with no value
/// computed for it.
fn alone(form: Form, n: usize) -> String {
    format!("SELECT CASE WHEN true THEN {} END FROM t", nested(form, n))
}

fn engine() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE EXTENSION vector",
        "CREATE TYPE mood AS ENUM ('sad', 'happy')",
        "CREATE TABLE t (a INT, b TEXT, j JSONB, z TIMESTAMPTZ, m mood, v VECTOR(3), d DATE)",
        "INSERT INTO t VALUES \
         (1, 'y', '{}', '2026-01-01 00:00:00+00', 'happy', '[1,2,3]', '2026-01-01')",
        "CREATE FUNCTION own(x INT) RETURNS INT LANGUAGE sql AS 'SELECT x'",
        "CREATE FUNCTION overloaded(x INT) RETURNS INT LANGUAGE sql AS 'SELECT x'",
        "CREATE FUNCTION overloaded(x TEXT) RETURNS TEXT LANGUAGE sql AS 'SELECT x'",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    e
}

/// Room for the evaluator's debug frames at every depth asked here.
fn with_room(f: impl FnOnce() + Send + 'static) {
    let run = std::thread::Builder::new().stack_size(32 << 20).spawn(f);
    run.unwrap().join().unwrap();
}

/// What describing `form` alone, `n` deep, adds to the counter.
fn typings(e: &Engine, form: Form, n: usize) -> u64 {
    let sql = alone(form, n);
    let stmt = e.prepare(&sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    let before = EXPRESSION_TYPINGS.load(Relaxed);
    assert_eq!(e.describe_prepared(&stmt).1.len(), 1, "{sql}");
    EXPRESSION_TYPINGS.load(Relaxed) - before
}

#[test]
fn an_argument_is_typed_once_at_each_level() {
    let _one_at_a_time = crate::one_at_a_time();
    with_room(|| {
        let e = engine();
        if !crate::counting("expression typings", typings(&e, BOTH[0], 1) > 0) {
            return;
        }
        let mut wrong = Vec::new();
        for form in BOTH.into_iter().chain(POSTGRES) {
            let [two, four, six] = [2, 4, 6].map(|n| typings(&e, form, n));
            // a level is its own expression and at most two operands
            if six - four != four - two || four - two > 6 {
                wrong.push(format!(
                    "{form:?}: 2, 4 and 6 levels take {two}, {four}, {six}"
                ));
                continue;
            }
            let n = deepest(&e, form);
            let (deep, levels) = (typings(&e, form, n), (n - 2) as u64);
            if deep != two + levels * (four - two) / 2 {
                wrong.push(format!("{form:?}: {n} levels take {deep}, 2 take {two}"));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    });
}

/// `counter` over running `form` at growing depths: the passes over a
/// statement look at each level's whole operand, so the count grows with the
/// cube of the depth at most, where a doubling takes 32 times at twice 5
/// levels. A row is evaluated at 5 and 10 levels only, as a debug evaluator's
/// stack holds no more of every form; deeper, the statement finds no row.
fn runs(e: &mut Engine, counter: &AtomicU64, form: Form, wrong: &mut Vec<String>) {
    let deep = [10, 20, deepest(e, form)];
    for (rows, tail, levels) in [(1, "", &[5, 10][..]), (0, " WHERE a > 1", &deep)] {
        let mut last = None;
        for &n in levels {
            let sql = format!("SELECT {} FROM t{tail}", nested(form, n));
            let before = counter.load(Relaxed);
            match e.execute(&sql) {
                Ok(QueryResult::Rows { rows: got, .. }) => assert_eq!(got.len(), rows, "{sql}"),
                got => {
                    wrong.push(format!("{form:?}{tail}, {n} levels: {got:?}"));
                    return;
                }
            }
            let now = counter.load(Relaxed) - before;
            if rows == 1 && now == 0 {
                wrong.push(format!("{form:?}, {n} levels: nothing counted"));
            }
            if let Some((m, was)) = last.replace((n, now))
                && now * (m as u64).pow(3) > was * (n as u64).pow(3)
            {
                wrong.push(format!(
                    "{form:?}{tail}: {m} levels take {was}, {n} take {now}"
                ));
                return;
            }
        }
    }
}

#[test]
fn a_nested_call_runs_in_either_dialect() {
    let _one_at_a_time = crate::one_at_a_time();
    with_room(|| {
        let mut e = engine();
        let probe = typings(&e, BOTH[0], 1);
        if !crate::counting("expression typings", probe > 0) {
            return;
        }
        let mut wrong = Vec::new();
        // typed without the catalog, and again with it where that tells nothing
        let own_in_nullif = ("CASE WHEN true THEN own(nullif(", "a", ", 0)) END");
        for form in (BOTH.into_iter().chain(POSTGRES)).chain([own_in_nullif]) {
            runs(&mut e, &EXPRESSION_TYPINGS, form, &mut wrong);
        }
        e.set_mysql_dialect(true);
        for form in BOTH.into_iter().chain(MYSQL) {
            runs(&mut e, &EXPRESSION_TYPINGS, form, &mut wrong);
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    });
}

#[test]
fn the_enum_a_nested_call_answers_is_looked_for_once_at_each_level() {
    let _one_at_a_time = crate::one_at_a_time();
    with_room(|| {
        let mut e = engine();
        let before = USER_TYPE_LOOKUPS.load(Relaxed);
        e.execute("SELECT coalesce(m, 'sad') FROM t").unwrap();
        let moved = USER_TYPE_LOOKUPS.load(Relaxed) > before;
        if !crate::counting("user type lookups", moved) {
            return;
        }
        let mut wrong = Vec::new();
        for form in [
            ("coalesce(", "m", ", 'sad')"),
            ("greatest(", "m", ", 'sad')"),
            ("CASE WHEN a > 0 THEN ", "m", " ELSE 'sad' END"),
        ] {
            runs(&mut e, &USER_TYPE_LOOKUPS, form, &mut wrong);
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    });
}
