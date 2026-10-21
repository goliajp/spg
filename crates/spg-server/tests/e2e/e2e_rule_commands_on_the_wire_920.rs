//! 9.2.0 — a rule's `DO (cmd; cmd)` sent in a simple query is one
//! statement, as PostgreSQL 18.6's lexer reads it: the server split the
//! query at the first `;` inside the parentheses, and the rule was a
//! syntax error. Expected values are PostgreSQL's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_rule_s_commands_stay_one_statement() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (a int, id int); CREATE TABLE lg (x int)",
        "CREATE RULE rk AS ON INSERT TO t DO ALSO \
         (INSERT INTO lg VALUES (1); INSERT INTO lg VALUES (2))",
        "CREATE RULE rm AS ON UPDATE TO t DO ALSO \
         (INSERT INTO lg VALUES (new.a); DELETE FROM lg WHERE x = old.a;)",
        "INSERT INTO t VALUES (5, 1); UPDATE t SET a = 6",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(&mut s, "SELECT string_agg(x::text, ',' ORDER BY x) FROM lg"),
        "1,2,6"
    );
    let _ = child.kill();
}
