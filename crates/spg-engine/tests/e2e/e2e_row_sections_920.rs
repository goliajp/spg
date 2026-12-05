//! 9.2.0 (N3) — row sections: a statement that writes only rows a log
//! reader can name runs next to readers and to writers of other tables, on
//! a copy of the committed database, and its tables are published when it
//! leaves. With no one else in, it holds the database alone and changes it
//! in place; the tests that need company keep a reader open.

use std::sync::{Arc, Barrier};

use spg_engine::{Engine, EngineError, QueryResult};

fn root() -> Engine {
    let mut e = Engine::new();
    e.detach_world();
    e
}

fn count(e: &mut Engine, table: &str) -> String {
    let mut s = e.enter_read();
    match s
        .execute_readonly(&format!("SELECT count(*) FROM {table}"))
        .unwrap()
    {
        QueryResult::Rows { rows, .. } => spg_engine::eval::value_to_text(&rows[0].values[0]),
        other => panic!("{other:?}"),
    }
}

fn setup(r: &mut Engine) -> Engine {
    let mut a = r.connect();
    for sql in [
        "CREATE TABLE p (id int PRIMARY KEY, v text)",
        "CREATE TABLE q (id int PRIMARY KEY, v text)",
        "CREATE TABLE k (x int)",
        "CREATE SEQUENCE s",
    ] {
        a.enter_write().execute(sql).expect(sql);
    }
    a
}

#[test]
fn a_row_section_publishes_its_rows_when_it_leaves() {
    let mut r = root();
    let mut a = setup(&mut r);
    let mut b = r.connect();
    // Someone reading, so the section works on a copy.
    let mut c = r.connect();
    let _reading = c.enter_read();
    let targets = a
        .enter_read()
        .row_section_targets("INSERT INTO p VALUES (1, 'one')")
        .unwrap()
        .expect("a keyed autocommit insert runs in a row section");
    assert_eq!(targets.len(), 1);
    {
        let mut w = a.enter_rows(targets);
        w.execute("INSERT INTO p VALUES (1, 'one')").unwrap();
        // A reader that started now shares the database as it was.
        assert_eq!(count(&mut b, "p"), "0");
    }
    assert_eq!(count(&mut b, "p"), "1");
}

#[test]
fn row_sections_on_different_tables_run_side_by_side() {
    let mut r = root();
    let mut a = setup(&mut r);
    let mut b = r.connect();
    let mut c = r.connect();
    let reading = c.enter_read();
    let both_inside = Arc::new(Barrier::new(2));
    let (ba, bb) = (both_inside.clone(), both_inside.clone());
    let ta = std::thread::spawn(move || {
        let mut w = a.enter_rows(vec!["p".into()]);
        w.execute("INSERT INTO p VALUES (1, 'p')").unwrap();
        ba.wait(); // both sections are open at once
        drop(w);
        a
    });
    let tb = std::thread::spawn(move || {
        let mut w = b.enter_rows(vec!["q".into()]);
        w.execute("INSERT INTO q VALUES (1, 'q')").unwrap();
        bb.wait();
        drop(w);
        b
    });
    let mut a = ta.join().unwrap();
    tb.join().unwrap();
    drop(reading);
    assert_eq!(count(&mut a, "p"), "1");
    assert_eq!(
        count(&mut a, "q"),
        "1",
        "neither section's publish lost the other's table"
    );
}

#[test]
fn a_row_section_refuses_what_it_did_not_latch() {
    for company in [false, true] {
        refuses_what_it_did_not_latch(company);
    }
}

fn refuses_what_it_did_not_latch(company: bool) {
    let mut r = root();
    let mut a = setup(&mut r);
    let mut c = r.connect();
    let reading = company.then(|| c.enter_read());
    let mut w = a.enter_rows(vec!["p".into()]);
    for sql in [
        "INSERT INTO q VALUES (1, 'q')",
        "UPDATE k SET x = 2",
        "SELECT nextval('s')",
    ] {
        assert!(
            matches!(w.execute(sql), Err(EngineError::NeedsWriteSection)),
            "{sql}"
        );
    }
    w.execute("INSERT INTO p VALUES (1, 'p')").unwrap();
    assert!(matches!(
        w.execute("SELECT count(*) FROM p"),
        Ok(QueryResult::Rows { .. })
    ));
    drop(w);
    assert_eq!(
        a.enter_read()
            .row_section_targets("UPDATE k SET x = 2")
            .unwrap(),
        None,
        "an update of a table without a key needs a write section"
    );
    assert!(
        a.enter_read()
            .row_section_targets("INSERT INTO k VALUES (1)")
            .unwrap()
            .is_some(),
        "an inserted row needs no key"
    );
    drop(reading);
}

#[test]
fn a_failed_statement_in_a_row_section_publishes_nothing() {
    let mut r = root();
    let mut a = setup(&mut r);
    a.enter_write()
        .execute("INSERT INTO p VALUES (1, 'one')")
        .unwrap();
    {
        let mut w = a.enter_rows(vec!["p".into()]);
        assert!(
            w.execute("UPDATE p SET v = 'x' RETURNING 1 / (id - id)")
                .is_err()
        );
    }
    let mut s = a.enter_read();
    match s.execute_readonly("SELECT v FROM p").unwrap() {
        QueryResult::Rows { rows, .. } => {
            assert_eq!(spg_engine::eval::value_to_text(&rows[0].values[0]), "one");
        }
        other => panic!("{other:?}"),
    }
}
