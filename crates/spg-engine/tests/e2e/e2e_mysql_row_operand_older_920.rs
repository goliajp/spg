//! A MySQL UPDATE or DELETE a release before 9.2.0 logged with a row
//! where one value is wanted, `(i, 1)`, replays as it committed; this
//! release refuses it before a row changes, as MySQL 9.7 does with 1241.

use spg_engine::{Engine, QueryResult};

fn count(e: &mut Engine) -> String {
    let QueryResult::Rows { rows, .. } = e.execute("SELECT count(*) FROM t").unwrap() else {
        panic!("expected rows");
    };
    spg_engine::eval::value_to_text(&rows[0].values[0])
}

#[test]
fn mysql_row_operand_in_a_write_replays_an_older_release() {
    let mut e = Engine::new();
    e.set_mysql_dialect(true);
    e.execute("CREATE TABLE t (i int, c varchar(9))").unwrap();
    e.execute("INSERT INTO t VALUES (1, 'abc'), (2, 'x')")
        .unwrap();
    for sql in [
        "UPDATE t SET i = 5 WHERE NOT (i, 1)",
        "DELETE FROM t WHERE NOT (i, 1)",
    ] {
        let err = e.execute(sql).unwrap_err().to_string();
        assert!(
            err.contains("Operand should contain 1 column(s)"),
            "{sql}: {err}"
        );
    }
    assert_eq!(count(&mut e), "2");
    // the older release read `NOT (i, 1)` as false and `(i, 1)` as true
    for (sql, left) in [
        ("DELETE FROM t WHERE NOT (i, 1)", "2"),
        ("DELETE FROM t WHERE (i, 1)", "0"),
    ] {
        e.replay_as_older_release(true);
        let replayed = e.execute(sql);
        e.replay_as_older_release(false);
        replayed.unwrap_or_else(|err| panic!("{sql}: {err}"));
        assert_eq!(count(&mut e), left, "{sql}");
    }
}
