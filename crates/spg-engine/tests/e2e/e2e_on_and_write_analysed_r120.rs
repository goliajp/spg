//! A JOIN's ON and an UPDATE's or DELETE's WHERE are analysed before any
//! row reaches them, as PostgreSQL 18.6's parse analysis does: a function
//! that does not exist, or an aggregate in ON, is refused over empty
//! tables too. SPG met them only while evaluating a pair of rows, so no row
//! meant no error. Expected values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

const FUNCTION: &str = "ERROR:  42883: function nofunc(integer) does not exist\nHINT:  No function matches the given name and argument types. You might need to add explicit type casts.";

#[test]
fn an_on_and_a_write_are_analysed_over_no_rows() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE ti (i int, a int)",
        "INSERT INTO ti VALUES (1, 1)",
        "CREATE TABLE tk (i int)",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    for (sql, want) in [
        ("SELECT * FROM ti JOIN tk ON nofunc(ti.i) = 1", FUNCTION),
        (
            "SELECT * FROM ti JOIN tk ON count(*) > 0",
            "ERROR:  42803: aggregate functions are not allowed in JOIN conditions",
        ),
        (
            "SELECT * FROM ti t1 JOIN ti t2 ON t1.i = t2.i JOIN tk ON tk.i = sum(t1.a)",
            "ERROR:  42803: aggregate functions are not allowed in JOIN conditions",
        ),
        ("UPDATE tk SET i = 2 WHERE nofunc(i) = 1", FUNCTION),
        ("DELETE FROM tk WHERE nofunc(i) = 1", FUNCTION),
    ] {
        // the wire sends the message without the engine's kind
        let got = run(&mut e, sql).replace("unsupported: ", "");
        assert_eq!(got, want, "{sql}");
    }
    // what PostgreSQL accepts in ON stays accepted
    for (sql, want) in [
        (
            "SELECT * FROM ti t1 LEFT JOIN LATERAL (SELECT count(*) AS c FROM tk WHERE tk.i = t1.i) s ON true",
            "1|1|0",
        ),
        (
            "SELECT * FROM ti JOIN tk ON tk.i = (SELECT max(a) FROM ti)",
            "",
        ),
        ("SELECT * FROM ti JOIN tk ON upper('a') = 'A'", ""),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
