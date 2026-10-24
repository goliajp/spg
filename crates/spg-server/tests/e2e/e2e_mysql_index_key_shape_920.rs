//! 9.2.0 — under MySQL an index key is a column, a column prefix or a
//! parenthesised expression, as MySQL 9.7's grammar has it: `(id + 1)`,
//! a bare `lower(s)` and `(1)` are syntax errors near `+ 1)`, `s))` and
//! `1)`, measured on 9.7. SPG took all three as keys.

use crate::e2e_mysqlwire_query::{auth_open_mode, err_of, exec_ok, spawn};

#[test]
fn a_mysql_index_key_takes_mysqls_shape() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(&mut s, "create table t (id int, s varchar(20))");
    let head = "You have an error in your SQL syntax; check the manual that \
                corresponds to your MySQL server version for the right syntax \
                to use near ";
    for (sql, near) in [
        ("create index i1 on t (id + 1)", "+ 1)"),
        ("create index i4 on t (lower(s))", "s))"),
        ("create index i5 on t (1)", "1)"),
    ] {
        let (errno, _, msg) = err_of(&mut s, sql);
        assert_eq!(errno, 1064, "{sql}: {msg}");
        assert_eq!(msg, format!("{head}'{near}' at line 1"), "{sql}");
    }
    exec_ok(&mut s, "create index i2 on t ((id + 1))");
    exec_ok(&mut s, "create index i6 on t (id, s(3) desc)");
}
