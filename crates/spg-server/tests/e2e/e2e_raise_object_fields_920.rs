//! 9.2.0 — `RAISE … USING TABLE / COLUMN / CONSTRAINT / SCHEMA / DATATYPE`
//! name the objects an error or notice concerns, as on PostgreSQL 18.6:
//! the wire carries them in their own fields and GET STACKED DIAGNOSTICS
//! reads them. SPG refused the statement as a syntax error. MESSAGE gives
//! the message, and an option written twice is refused when it runs.

use std::collections::HashMap;
use std::io::Write;
use std::net::TcpStream;

use crate::e2e_copy_903::run;
use crate::e2e_drop_column_920::start;
use crate::e2e_from_item_describe_wire_v7410::pg_msg;
use crate::e2e_table_locks_920::unique_dir;

/// The fields of the first message of type `kind` (`E` or `N`) a simple
/// query draws, by their wire code.
fn fields(s: &mut TcpStream, sql: &str, kind: u8) -> HashMap<u8, String> {
    let mut q = vec![b'Q'];
    q.extend_from_slice(&(u32::try_from(sql.len()).unwrap() + 5).to_be_bytes());
    q.extend_from_slice(sql.as_bytes());
    q.push(0);
    s.write_all(&q).unwrap();
    let mut found = None;
    loop {
        let (ty, body) = pg_msg(s);
        if ty == kind && found.is_none() {
            let mut map = HashMap::new();
            for f in body.split(|b| *b == 0).filter(|f| !f.is_empty()) {
                map.insert(f[0], String::from_utf8_lossy(&f[1..]).into_owned());
            }
            found = Some(map);
        }
        if ty == b'Z' {
            return found.unwrap_or_else(|| panic!("{sql}: no {}", char::from(kind)));
        }
    }
}

#[test]
fn raise_names_the_objects_it_concerns() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let all =
        "USING TABLE = 'tt', COLUMN = 'cc', CONSTRAINT = 'kk', SCHEMA = 'ss', DATATYPE = 'dd'";
    let e = fields(
        &mut s,
        &format!("DO $$ BEGIN RAISE EXCEPTION 'boom' {all}; END $$"),
        b'E',
    );
    let pick = |m: &HashMap<u8, String>, codes: &[u8]| -> Vec<String> {
        codes
            .iter()
            .map(|c| m.get(c).cloned().unwrap_or_default())
            .collect()
    };
    assert_eq!(
        pick(&e, b"CMstcnd"),
        ["P0001", "boom", "ss", "tt", "cc", "kk", "dd"]
    );
    let n = fields(
        &mut s,
        "DO $$ BEGIN RAISE NOTICE 'n' USING TABLE = 'tt'; END $$",
        b'N',
    );
    assert_eq!(pick(&n, b"Mt"), ["n", "tt"]);
    let r = run(
        &mut s,
        &format!(
            "DO $$ DECLARE t text; c text; k text; s text; d text; BEGIN \
             BEGIN RAISE EXCEPTION 'boom' {all}; \
             EXCEPTION WHEN OTHERS THEN GET STACKED DIAGNOSTICS t = TABLE_NAME, \
             c = COLUMN_NAME, k = CONSTRAINT_NAME, s = SCHEMA_NAME, d = PG_DATATYPE_NAME; \
             RAISE NOTICE '% % % % % %', t, c, k, s, d, SQLERRM; END; END $$"
        ),
        "",
    );
    assert_eq!(r.notices, ["tt cc kk ss dd boom"]);
    for (body, code, message) in [
        ("RAISE EXCEPTION USING ERRCODE = '23505'", "23505", "23505"),
        ("RAISE EXCEPTION USING TABLE = 't'", "P0001", "P0001"),
        (
            "RAISE division_by_zero USING MESSAGE = 'mm', TABLE = 't'",
            "22012",
            "mm",
        ),
        ("RAISE SQLSTATE '22012' USING MESSAGE = 'q'", "22012", "q"),
        ("RAISE 'x' USING TABLE = 5", "P0001", "x"),
        (
            "RAISE 'fmt' USING MESSAGE = 'mm'",
            "42601",
            "RAISE option already specified: MESSAGE",
        ),
        (
            "RAISE 'x' USING TABLE = 'a', TABLE = 'b'",
            "42601",
            "RAISE option already specified: TABLE",
        ),
        (
            "RAISE 'x' USING DETAIL = 'a', DETAIL = 'b'",
            "42601",
            "RAISE option already specified: DETAIL",
        ),
        (
            "RAISE division_by_zero USING ERRCODE = '22012'",
            "42601",
            "RAISE option already specified: ERRCODE",
        ),
        (
            "RAISE 'x' USING TABLE = NULL",
            "22004",
            "RAISE statement option cannot be null",
        ),
        (
            "RAISE NOTICE 'x' USING FOO = 1",
            "42601",
            "unrecognized RAISE statement option at or near \"FOO\"",
        ),
    ] {
        let e = fields(&mut s, &format!("DO $$ BEGIN {body}; END $$"), b'E');
        assert_eq!(pick(&e, b"CM"), [code, message], "{body}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
