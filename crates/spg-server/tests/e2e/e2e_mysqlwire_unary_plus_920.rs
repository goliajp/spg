//! 9.2.0 — MySQL drops a unary plus as it parses, so `+ti` is the column
//! `ti` itself, as MySQL 9.7 answers it: named `ti`, a TINYINT of length 4,
//! NOT NULL as the column is and not BINARY; `+s` is the string, not a
//! number. A number written after pluses is named as written without them
//! (`+(1)` is `1`, `+1.50` is `1.50`), as is one in parentheses (`( 2 )` is
//! `2`); anything else keeps its text (`+-ti`, `+-1`). SPG named the column
//! `+ti` and sent it as a computed BINARY column, and named `+1` `+1` and
//! `( 2 )` `( 2 )`.

use crate::e2e_mysqlwire_column_meta_920::defs;
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, exec_ok, query_rows, spawn};

#[test]
fn a_unary_plus_leaves_its_operand_as_it_is() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "up");
    exec_ok(
        &mut s,
        "create table t (ti tinyint not null default 0, s varchar(5), d decimal(5,2))",
    );
    exec_ok(&mut s, "insert into t values (3, '5x', 1.5)");
    let shown: Vec<(String, u8, u32, u16)> = defs(
        &mut s,
        "select +ti, + (ti), ++ti, +d, +-ti, +1, + +1, +(1), +1.50, +-1, +1 + 2, ( 2 ), ((1.50)) from t",
    )
    .into_iter()
    // NOT NULL, UNSIGNED and BINARY
    .map(|(name, _, len, ty, flags, _)| (name, ty, len, flags & 0xa1))
    .collect();
    let want = [
        ("ti", 1, 4, 1),
        ("ti", 1, 4, 1),
        ("ti", 1, 4, 1),
        ("d", 246, 7, 0),
        ("+-ti", 8, 4, 0x81),
        ("1", 8, 2, 0x81),
        ("1", 8, 2, 0x81),
        ("1", 8, 2, 0x81),
        ("1.50", 246, 5, 0x81),
        ("+-1", 8, 2, 0x81),
        ("+1 + 2", 8, 3, 0x81),
        ("2", 8, 2, 0x81),
        ("1.50", 246, 5, 0x81),
    ];
    let want: Vec<(String, u8, u32, u16)> = want
        .iter()
        .map(|&(n, t, l, f)| (n.to_string(), t, l, f))
        .collect();
    assert_eq!(shown, want);
    // a hexadecimal string keeps its text
    let names: Vec<String> = (defs(&mut s, "select +0x10, ( 0x10 ) from t").into_iter())
        .map(|d| d.0)
        .collect();
    assert_eq!(names, ["+0x10", "( 0x10 )"]);
    let row: Vec<String> = query_rows(&mut s, "select +s, +'a', +d, +ti from t")[0]
        .iter()
        .map(|v| v.clone().unwrap_or_default())
        .collect();
    assert_eq!(row, ["5x", "a", "1.50", "3"]);
}
