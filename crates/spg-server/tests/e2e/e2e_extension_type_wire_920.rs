//! 9.2.0 — the extension types reach clients as PostgreSQL 18 with
//! pgvector and hstore sends them: named by their own oids, a vector's
//! dimension as its modifier, in their send functions' binary forms, and
//! taken back from a binary parameter.
//!
//! A vector or hstore column was described as text, so a binary client
//! read a vector's text as bytes. hstore printed its pairs in the order
//! written, where hstore keeps them shortest key first; `||` joined two
//! as text; a key outside ASCII was garbled.

use crate::common;
use crate::e2e_pg_extended::{local_spawn, open, read_until_ready, send_query, unique_tmpdir};
use crate::e2e_user_type_params_920::{param_oids, run_binary};
use crate::e2e_user_type_wire_920::{binary, described, simple, text, unhex};

#[test]
fn vector_and_hstore_columns_are_their_own_types_on_the_wire() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "CREATE EXTENSION vector",
        "CREATE EXTENSION hstore",
        "CREATE TABLE e (id int, v vector(3), h hstore, w vector)",
        "INSERT INTO e VALUES (1, '[1,2.5,-3]', 'b=>1, a=>NULL, ccc=>x, aa=>y', '[1,2]')",
    ] {
        simple(&mut s, sql);
    }
    let (_, rows) = simple(
        &mut s,
        "SELECT 'vector'::regtype::oid, 'hstore'::regtype::oid",
    );
    let vector: u32 = text(&rows[0][0]).parse().unwrap();
    let hstore: u32 = text(&rows[0][1]).parse().unwrap();
    assert_eq!(
        simple(&mut s, "SELECT v, h, w FROM e").0,
        [vector, hstore, vector]
    );
    // a vector of any dimension, written as a value or as text
    simple(
        &mut s,
        "INSERT INTO e (id, w) SELECT 3, v FROM e WHERE id = 1",
    );
    let (_, rows) = simple(
        &mut s,
        "SELECT w, format_type(atttypid, atttypmod) FROM e, pg_attribute \
         WHERE id = 3 AND attrelid = 'e'::regclass AND attname = 'w'",
    );
    let got = (text(&rows[0][0]), text(&rows[0][1]));
    assert_eq!(got, (String::from("[1,2.5,-3]"), String::from("vector")));
    simple(&mut s, "DELETE FROM e WHERE id = 3");

    // hstore's own order, in text and in PostgreSQL's send form
    let (_, rows) = simple(
        &mut s,
        "SELECT h, 'b=>1'::hstore || 'a=>2, b=>3'::hstore FROM e",
    );
    assert_eq!(
        text(&rows[0][0]),
        r#""a"=>NULL, "b"=>"1", "aa"=>"y", "ccc"=>"x""#
    );
    assert_eq!(text(&rows[0][1]), r#""a"=>"2", "b"=>"3""#);
    let (_, rows) = simple(&mut s, r#"SELECT '"ключ"=>"знач\"ение"'::hstore"#);
    assert_eq!(text(&rows[0][0]), r#""ключ"=>"знач\"ение""#);
    let pg_v = unhex("000300003f80000040200000c0400000");
    let pg_h = unhex(
        "000000040000000161ffffffff000000016200000001310000000261610000000179000000036363630000000178",
    );
    let pg_w = unhex("000200003f80000040000000");
    let rows = binary(&mut s, "SELECT v, h, w FROM e");
    assert_eq!(
        rows,
        [[Some(pg_v.clone()), Some(pg_h.clone()), Some(pg_w.clone())]]
    );
    let sent = bytea(&mut s, "SELECT vector_send(v), hstore_send(h) FROM e");
    assert_eq!(sent, [pg_v.clone(), pg_h.clone()]);

    // `->` answers text, and so does `each`'s value; a malformed literal
    // is pointed at
    assert_eq!(simple(&mut s, "SELECT h -> 'a' FROM e").0, [25]);
    assert_eq!(
        described(&mut s, "SELECT * FROM each('a=>1'::hstore)"),
        [25, 25]
    );
    let e = refusal(&mut s, "SELECT 1, 'a b'::hstore").unwrap();
    assert!(e.contains("near \"b\" at position 2"), "{e}");
    send_query(&mut s, "SELECT 1, 'a b'::hstore");
    let msgs = read_until_ready(&mut s);
    let err = msgs.iter().find(|m| m.ty == b'E').unwrap();
    let at = err
        .body
        .split(|b| *b == 0)
        .find(|f| f.first() == Some(&b'P'));
    assert_eq!(at, Some(&b"P11"[..]));
    // and a binary parameter of each comes back as it went
    let insert = "INSERT INTO e (id, v, h) VALUES (2, $1, $2)";
    assert_eq!(param_oids(&mut s, insert), [vector, hstore]);
    run_binary(&mut s, &[pg_v, pg_h]);
    let (_, rows) = simple(&mut s, "SELECT v, h FROM e WHERE id = 2");
    assert_eq!(text(&rows[0][0]), "[1,2.5,-3]");
    assert_eq!(
        text(&rows[0][1]),
        r#""a"=>NULL, "b"=>"1", "aa"=>"y", "ccc"=>"x""#
    );
}

/// The bytea cells of `sql`'s one row, read from their `\x…` text.
fn bytea(s: &mut std::net::TcpStream, sql: &str) -> Vec<Vec<u8>> {
    let (_, rows) = simple(s, sql);
    rows[0]
        .iter()
        .map(|c| unhex(text(c).strip_prefix("\\x").unwrap()))
        .collect()
}

/// The error message `sql` answers, if any.
fn refusal(s: &mut std::net::TcpStream, sql: &str) -> Option<String> {
    send_query(s, sql);
    let msgs = read_until_ready(s);
    let e = msgs.iter().find(|m| m.ty == b'E')?;
    let fields = e.body.split(|b| *b == 0).filter(|f| !f.is_empty());
    let detail: Vec<String> = fields
        .filter(|f| matches!(f[0], b'C' | b'M' | b'D'))
        .map(|f| String::from_utf8_lossy(&f[1..]).into_owned())
        .collect();
    Some(detail.join("|"))
}

/// An extension is not dropped while a column holds its type; CASCADE
/// drops the columns with it. As PostgreSQL 18 answers.
#[test]
fn an_extension_a_column_uses_is_not_dropped_alone() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "CREATE EXTENSION vector",
        "CREATE EXTENSION hstore",
        "CREATE TABLE e (id int, v vector(3), h hstore, w vector)",
    ] {
        assert_eq!(refusal(&mut s, sql), None, "{sql}");
    }
    assert_eq!(
        refusal(&mut s, "DROP EXTENSION vector").as_deref(),
        Some(
            "2BP01|cannot drop extension vector because other objects depend on it|\
             column w of table e depends on type vector\ncolumn v of table e depends on type vector"
        )
    );
    assert!(refusal(&mut s, "DROP EXTENSION hstore RESTRICT").is_some());
    assert_eq!(refusal(&mut s, "DROP EXTENSION vector CASCADE"), None);
    let (_, rows) = simple(
        &mut s,
        "SELECT string_agg(attname, ',' ORDER BY attnum) FROM pg_attribute \
         WHERE attrelid = 'e'::regclass AND attnum > 0 AND NOT attisdropped",
    );
    assert_eq!(text(&rows[0][0]), "id,h");
}
