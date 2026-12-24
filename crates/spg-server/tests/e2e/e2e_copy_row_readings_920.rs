//! A COPY is one command, but each of its rows is a statement of the log.
//! Every row was logged with the readings the command started from, so a
//! recovery drew the first row's `gen_random_uuid()` for each of them: a
//! key's second row was refused, and the rows of the COPY were gone. What
//! a row drew must be what it holds after two starts, and on a follower.

use std::net::TcpStream;
use std::path::Path;
use std::time::Duration;

use crate::common::wait_until;
use crate::e2e_copy_freeze_920::copy;
use crate::e2e_drop_column_920::start;
use crate::e2e_follower_position_920::{Primary, copied};
use crate::e2e_table_locks_920::{ok, q, unique_dir};

const TABLE: &str = "create table t (id int, g uuid primary key default gen_random_uuid(), \
     u uuid default uuidv7(), r float8 default random(), c timestamptz default clock_timestamp(), \
     at timestamptz default now(), rc int default row_count(), n serial)";
/// What a trigger drew.
const LOG: &str = "create table log (n serial, w text, r float8, c timestamptz)";
/// FORMAT json stores NULL in a column its object does not name, which a
/// serial numbers and any other default does not fill.
const JSON: &str = "create table j (id int unique, n serial, u uuid)";
const ROWS: &str = "select * from t order by n";
const LOGGED: &str = "select * from log order by n";
const STATE: [&str; 3] = [ROWS, LOGGED, "select * from j order by n"];

/// Run `steps` on a new server and kill it twice: `t` and `log` hold what
/// they held each time, `t` its `rows` rows, no two of them alike.
fn survives(case: &str, rows: usize, setup: &[&str], steps: impl Fn(&mut TcpStream, &Path)) {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [TABLE, LOG, JSON].iter().chain(setup) {
        ok(&mut s, sql);
    }
    steps(&mut s, &dir);
    let drawn = "select count(*), count(distinct g), count(distinct r), count(distinct c) from t";
    assert_eq!(
        ok(&mut s, drawn),
        [[rows.to_string().as_str(); 4].join("|")],
        "{case}"
    );
    let live = STATE.map(|sql| ok(&mut s, sql));
    for again in 1..3 {
        child.kill().unwrap();
        child.wait().unwrap();
        (child, s) = start(&dir);
        assert_eq!(
            STATE.map(|sql| ok(&mut s, sql)),
            live,
            "{case}, start {again}"
        );
    }
    if rows > 0 {
        // the numbers go on from where they were
        let last = ok(&mut s, "select last_value from t_n_seq")[0].clone();
        let next = ok(&mut s, "insert into t default values returning n - 1");
        assert_eq!(next, [last], "{case}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

const ROW_TRIGGER: &str = "create function f() returns trigger language plpgsql as $$ begin \
     insert into log (w, r, c) values (tg_when, random(), clock_timestamp()); \
     return new; end $$";

fn copies(s: &mut TcpStream, sql: &str, rows: &str, tag: &str) {
    assert_eq!(copy(s, sql, rows).0.as_deref(), Ok(tag), "{sql}");
}

#[test]
fn each_row_of_a_copy_keeps_what_it_drew() {
    for (with, rows, stored) in [
        ("", "1\n2\n3", 3),
        (" with (on_error ignore)", "1\nx\n3", 2),
        (" with (on_error set_null)", "1\nx\n3", 2),
        (" with (format csv)", "1\n2\n3", 3),
    ] {
        let sql = format!("copy t (id) from stdin{with}");
        survives(&sql, stored, &[], |s, _| {
            copies(s, &sql, rows, &format!("COPY {stored}"));
        });
        survives(&format!("{sql}, in a block"), 4, &[], |s, _| {
            ok(s, "begin");
            ok(s, "insert into t (id) values (0)");
            copies(s, &sql, "1\n2\n3", "COPY 3");
            ok(s, "commit");
        });
    }
    for with in ["", " with (on_error set_null)"] {
        survives(&format!("a file{with}"), 3, &[], |s, dir| {
            let path = dir.join("rows.txt");
            std::fs::write(&path, "1\n2\n3\n").unwrap();
            ok(s, &format!("copy t (id) from '{}'{with}", path.display()));
        });
    }
}

#[test]
fn a_trigger_of_a_copy_keeps_what_it_drew() {
    for (when, each) in [
        ("trigger x before insert on t", "row"),
        ("trigger x after insert on t", "row"),
        ("trigger x before insert on t", "statement"),
        ("trigger x after insert on t", "statement"),
        // drawn by the COMMIT the COPY ends with
        (
            "constraint trigger x after insert on t deferrable initially deferred",
            "row",
        ),
    ] {
        let trigger = format!("create {when} for each {each} execute function f()");
        survives(&trigger, 3, &[ROW_TRIGGER, &trigger], |s, _| {
            copies(s, "copy t (id) from stdin", "1\n2\n3", "COPY 3");
            assert!(!ok(s, LOGGED).is_empty(), "{trigger}");
        });
    }
}

#[test]
fn a_row_of_a_json_copy_keeps_what_its_trigger_drew() {
    // a time that differs by row shows the number of the call in a uuidv7
    let trigger = ROW_TRIGGER.replace(
        "return new",
        "new.u := uuidv7(new.id * interval '1 day'); return new",
    );
    let setup = [
        trigger.as_str(),
        "create trigger x before insert on j for each row execute function f()",
    ];
    for with in ["", ", on_error set_null"] {
        let sql = format!("copy j from stdin with (format json{with})");
        survives(&sql, 0, &setup, |s, _| {
            copies(s, &sql, "{\"id\":1}\n{\"id\":2}\n{\"id\":3}", "COPY 3");
            let drawn = "select count(distinct r), count(distinct c) from log";
            assert_eq!(ok(s, drawn), ["3|3"], "{sql}");
        });
    }
}

#[test]
fn a_row_that_fails_keeps_the_number_it_took() {
    let key = ["create unique index on t (id)"];
    survives("set_null", 2, &key, |s, _| {
        let sql = "copy t (id) from stdin with (on_error set_null)";
        copies(s, sql, "1\n1\n3", "COPY 2");
        assert_eq!(ok(s, "select n from t order by n"), ["1", "3"]);
    });
    survives("json, set_null", 0, &[], |s, _| {
        let sql = "copy j from stdin with (format json, on_error set_null)";
        copies(s, sql, "{\"id\":1}\n{\"id\":3}\n{\"id\":3}", "COPY 2");
        ok(s, "insert into j values (9)");
        assert_eq!(ok(s, "select n from j order by n"), ["1", "2", "4"]);
    });
    // the COPY fails with its last row, which had a number
    survives("a COPY that fails", 1, &key, |s, _| {
        copy(s, "copy t (id) from stdin", "1\n2\n1").0.unwrap_err();
        ok(s, "insert into t (id) values (1)");
        assert_eq!(ok(s, "select n from t"), ["4"]);
    });
}

#[test]
fn a_follower_holds_what_each_row_drew() {
    let mut p = Primary::new();
    p.run(TABLE);
    let mut f = p.follower(&unique_dir(), &[]);
    copied(&mut f);
    for with in ["", " with (on_error set_null)"] {
        let sql = format!("copy t (id) from stdin{with}");
        copies(&mut p.s, &sql, "1\n2\n3", "COPY 3");
    }
    let live = Ok(ok(&mut p.s, ROWS));
    let mut got = Ok(Vec::new());
    wait_until(Duration::from_secs(20), || {
        got = q(&mut f.s, ROWS);
        got == live
    });
    assert_eq!(got, live);
}
