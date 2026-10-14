//! 9.2.0 — a name longer than 63 bytes is cut to 63, at a character
//! boundary, with a NOTICE (42622) for each cut, as PostgreSQL's lexer
//! does. SPG kept the whole name, so one CREATE TABLE gave the two engines
//! different tables, and two names alike in their first 63 bytes were one
//! table there and two here. An unquoted name may also hold any non-ASCII
//! character, and `$` after the first (`顧客`, `a$b`), which SPG refused
//! as a syntax error. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};
use std::net::TcpStream;

/// `(SQLSTATE, message)` of each NOTICE a statement raises.
fn notices(s: &mut TcpStream, sql: &str) -> Vec<(String, String)> {
    query(s, sql)
        .iter()
        .filter(|m| m.ty == b'N')
        .map(|m| {
            let get = |c| field(&m.body, c).unwrap_or_default();
            (get(b'C'), get(b'M'))
        })
        .collect()
}

fn cut(name: &str, to: &str) -> (String, String) {
    (
        "42622".into(),
        format!("identifier \"{name}\" will be truncated to \"{to}\""),
    )
}

#[test]
fn a_long_name_is_cut_to_63_bytes() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let a70 = "a".repeat(70);
    let a63 = "a".repeat(63);
    assert_eq!(
        notices(&mut s, &format!("CREATE TABLE {a70} ({a70}b int, c int)")),
        [cut(&a70, &a63), cut(&format!("{a70}b"), &a63)]
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT relname || ':' || length(relname) FROM pg_class WHERE relname LIKE 'aaaa%'"
        ),
        format!("{a63}:63")
    );
    assert_eq!(
        one(
            &mut s,
            &format!(
                "SELECT attname FROM pg_attribute WHERE attrelid = '{a63}'::regclass AND attnum = 1"
            )
        ),
        a63
    );
    assert_eq!(
        notices(&mut s, &format!("INSERT INTO {a70} VALUES (1, 2)")),
        [cut(&a70, &a63)]
    );
    assert_eq!(one(&mut s, &format!("SELECT {a70}bxx FROM {a70}")), "1");
    assert_eq!(
        notices(&mut s, &format!("SELECT c AS {a70}zz FROM {a63}")),
        [cut(&format!("{a70}zz"), &a63)]
    );
    // alike in the first 63 bytes: the same table
    assert_eq!(
        err(&mut s, &format!("CREATE TABLE \"{a70}Q\" (x int)")),
        format!("42P07 relation \"{a63}\" already exists")
    );
    // é is two bytes: 31 of them fit
    let e40 = "é".repeat(40);
    let e31 = "é".repeat(31);
    assert_eq!(
        notices(&mut s, &format!("CREATE TABLE {e40} (x int)")),
        [cut(&e40, &e31)]
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT octet_length(relname) FROM pg_class WHERE relname LIKE 'é%'"
        ),
        "62"
    );
    assert_eq!(
        notices(&mut s, &format!("SELECT 1 AS \"{e40}\" FROM {e31}")),
        [cut(&e40, &e31)]
    );
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn an_unquoted_name_may_hold_any_character() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE 顧客 (名前 text, ä$1 int, n_é int)");
    ok(&mut s, "INSERT INTO 顧客 VALUES ('a', 1, 2)");
    assert_eq!(one(&mut s, "SELECT 名前, ä$1, n_é FROM 顧客"), "a|1|2");
    assert_eq!(one(&mut s, "SELECT a$b FROM (SELECT 1 AS a$b) s"), "1");
    assert_eq!(
        one(
            &mut s,
            "SELECT attname FROM pg_attribute WHERE attrelid = '顧客'::regclass \
             AND attnum > 0 ORDER BY attnum"
        ),
        "名前,ä$1,n_é"
    );
    let _ = child.kill();
    let _ = child.wait();
}

/// Over the extended protocol the NOTICE answers Parse, before
/// ParseComplete, as PostgreSQL sends it; SPG dropped it.
#[test]
fn parse_reports_the_cut() {
    use std::io::Write;
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let long = "a".repeat(70);
    let sql = format!("SELECT 1 AS {long}");
    // twice: the second Parse is answered from the plan cache
    for _ in 0..2 {
        let mut out = Vec::new();
        let mut body = vec![0u8];
        body.extend_from_slice(sql.as_bytes());
        body.extend_from_slice(&[0, 0, 0]);
        out.push(b'P');
        out.extend_from_slice(&u32::try_from(body.len() + 4).unwrap().to_be_bytes());
        out.extend_from_slice(&body);
        out.extend_from_slice(&[b'S', 0, 0, 0, 4]);
        s.write_all(&out).unwrap();
        let mut seen = Vec::new();
        loop {
            let (ty, body) = crate::e2e_table_locks_920::msg(&mut s);
            if ty == b'N' {
                seen.push(field(&body, b'M').unwrap_or_default());
            }
            seen.push(String::from(ty as char));
            if ty == b'Z' {
                break;
            }
        }
        let notice = cut(&long, &"a".repeat(63)).1;
        assert_eq!(seen, [notice, "N".into(), "1".into(), "Z".into()]);
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
