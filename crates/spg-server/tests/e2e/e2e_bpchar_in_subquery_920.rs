//! 9.2.0 — `IN (SELECT …)` mixing `char(n)` and `text` compares as text,
//! as PostgreSQL 18.6 resolves `bpchar = text`: the char side loses its
//! trailing blanks and the text side keeps its own. SPG ran the subquery
//! first and compared its rows as a list of untyped constants, blind to
//! trailing blanks either way. A written IN list still takes the needle's
//! type. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn an_in_subquery_mixing_char_and_text_compares_as_text() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(
        &mut s,
        "CREATE TABLE bc (k int, c char(5), t text, v varchar(5))",
    );
    ok(
        &mut s,
        "INSERT INTO bc VALUES (1, 'ab', 'ab', 'ab'), (2, 'ab', 'ab ', 'ab '), (3, 'cd', 'cd  ', 'cd')",
    );
    let keys = |w: &str| {
        format!("SELECT coalesce(string_agg(k::text, ',' ORDER BY k), '-') FROM bc o WHERE {w}")
    };
    for (w, want) in [
        ("c IN (SELECT t FROM bc)", "1,2"),
        ("t IN (SELECT c FROM bc)", "1"),
        ("c NOT IN (SELECT t FROM bc)", "3"),
        ("t NOT IN (SELECT c FROM bc)", "2,3"),
        ("c = ANY (SELECT t FROM bc)", "1,2"),
        ("t = ANY (SELECT c FROM bc)", "1"),
        ("c IN (SELECT t FROM bc i WHERE i.k >= o.k)", "1"),
        ("t IN (SELECT c FROM bc i WHERE i.k >= o.k)", "1"),
        ("c IN (SELECT 'ab '::text)", "-"),
        ("c IN (SELECT 'ab ')", "-"),
        ("c IN (SELECT v FROM bc)", "1,2,3"),
        ("v IN (SELECT c FROM bc)", "1,2,3"),
        ("c IN ('ab ', 'cd')", "1,2,3"),
        ("c IN ('ab '::text, 'x'::text)", "1,2"),
        ("t IN ('ab'::char(5), 'cd'::char(5))", "1"),
    ] {
        assert_eq!(one(&mut s, &keys(w)), want, "{w}");
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(concat_ws('|', k, c IN (SELECT t FROM bc), t IN (SELECT c FROM bc)), ',' ORDER BY k) FROM bc"
        ),
        "1|t|t,2|t|f,3|f|f"
    );
    ok(
        &mut s,
        "UPDATE bc SET k = k + 10 WHERE t IN (SELECT c FROM bc)",
    );
    assert_eq!(one(&mut s, &keys("true")), "2,3,11");
    // a char(n) needle in UPDATE's WHERE: 'cd' must not match 'cd  '
    let kv = "SELECT string_agg(k || ':' || v, ',' ORDER BY k) FROM bc";
    ok(
        &mut s,
        "UPDATE bc SET v = 'u' WHERE c IN (SELECT t FROM bc)",
    );
    assert_eq!(one(&mut s, kv), "2:u,3:cd,11:u");
    ok(
        &mut s,
        "UPDATE bc SET v = 'w' WHERE c NOT IN (SELECT t FROM bc)",
    );
    assert_eq!(one(&mut s, kv), "2:u,3:w,11:u");
    ok(
        &mut s,
        "UPDATE bc SET k = k + 100 WHERE c = ANY (SELECT t FROM bc)",
    );
    assert_eq!(one(&mut s, kv), "3:w,102:u,111:u");
    ok(&mut s, "DELETE FROM bc WHERE c IN (SELECT t FROM bc)");
    assert_eq!(one(&mut s, &keys("true")), "3");
    let _ = child.kill();
    let _ = child.wait();
}
