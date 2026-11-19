//! XML content is read when it is input, as PostgreSQL 18.6 reads it: a
//! malformed `'…'::xml` or an INSERT into an xml column is refused with
//! 2200N, libxml's DETAIL and a caret under the literal, and XMLPARSE
//! with 2200N or 2200M and no caret. SPG checked only that tags were
//! balanced, under 42883 and with no DETAIL, so an undefined entity or an
//! unquoted attribute value was stored. Expected texts are from live PG.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};
use std::net::TcpStream;

/// `CODE message @position`, then the DETAIL, of the error a statement raises.
fn refusal(s: &mut TcpStream, sql: &str) -> (String, String) {
    let msgs = query(s, sql);
    let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
    let get = |c| field(&e.body, c).unwrap_or_default();
    (
        format!("{} {} @{}", get(b'C'), get(b'M'), get(b'P')),
        get(b'D'),
    )
}

#[test]
fn xml_input_is_read_as_libxml_reads_it() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "create table xt (x xml)");
    for (sql, want, detail) in [
        (
            "select '<a>'::xml",
            "2200N invalid XML content @8",
            "line 1: Premature end of data in tag a line 1\n<a>\n   ^",
        ),
        (
            "select '&nosuch;'::xml",
            "2200N invalid XML content @8",
            "line 1: Entity 'nosuch' not defined\n&nosuch;\n        ^",
        ),
        (
            "select 'a</b>'::xml",
            "2200N invalid XML content @8",
            "line 1: chunk is not well balanced\na</b>\n ^",
        ),
        (
            "select '<a x=1/>'::xml",
            "2200N invalid XML content @8",
            "line 1: AttValue: \" or ' expected\n<a x=1/>\n     ^\n\
             line 1: attributes construct error\n<a x=1/>\n     ^\n\
             line 1: Couldn't find end of Start Tag a line 1\n<a x=1/>\n     ^",
        ),
        (
            "insert into xt values ('<a><b></a>')",
            "2200N invalid XML content @24",
            "line 1: Opening and ending tag mismatch: b line 1 and a\n<a><b></a>\n          ^\n\
             line 1: Premature end of data in tag a line 1\n<a><b></a>\n          ^",
        ),
        (
            "select xmlparse(content '<a>')",
            "2200N invalid XML content @",
            "line 1: Premature end of data in tag a line 1\n<a>\n   ^",
        ),
        (
            "select xmlparse(document '<a x=1/>')",
            "2200M invalid XML document @",
            "line 1: AttValue: \" or ' expected\n<a x=1/>\n     ^\n\
             line 1: attributes construct error\n<a x=1/>\n     ^\n\
             line 1: Couldn't find end of Start Tag a line 1\n<a x=1/>\n     ^\n\
             line 1: Extra content at the end of the document\n<a x=1/>\n     ^",
        ),
        (
            "select xmlparse(document '<a/><b/>')",
            "2200M invalid XML document @",
            "line 1: Extra content at the end of the document\n<a/><b/>\n    ^",
        ),
    ] {
        assert_eq!(refusal(&mut s, sql), (want.into(), detail.into()), "{sql}");
    }
    assert_eq!(one(&mut s, "select 'x<a/>'::xml"), "x<a/>");
    assert_eq!(
        one(&mut s, "select '<?xml version=\"1.0\"?><a/>'::xml"),
        "<a/>"
    );
    assert_eq!(one(&mut s, "select '<a>&amp;</a>'::xml"), "<a>&amp;</a>");
}

/// Markup the input ends inside (a CDATA section, a comment, a PI) is
/// reported at the end, where libxml stops: a CDATA section with what it
/// had read but its last two characters, then the open element's own
/// complaint, as PostgreSQL 18.6 shows them. Expected texts are from live PG.
#[test]
fn unfinished_markup_is_reported_where_libxml_stops() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for (sql, want, detail) in [
        (
            "select '<a><![CDATA[x</a>'::xml",
            "2200N invalid XML content @8",
            "line 1: CData section not finished\nx</\n<a><![CDATA[x</a>\n                 ^\nline 1: Premature end of data in tag a line 1\n<a><![CDATA[x</a>\n                 ^",
        ),
        (
            "select '<a><![CDATA['::xml",
            "2200N invalid XML content @8",
            "line 1: Unregistered error message\n<a><![CDATA[\n            ^\nline 1: Premature end of data in tag a line 1\n<a><![CDATA[\n            ^",
        ),
        (
            "select '<a><![CDATA[xy'::xml",
            "2200N invalid XML content @8",
            "line 1: CData section not finished\n<a><![CDATA[xy\n              ^\nline 1: Premature end of data in tag a line 1\n<a><![CDATA[xy\n              ^",
        ),
        (
            "select '<a><b><![CDATA[éé€xyz'::xml",
            "2200N invalid XML content @8",
            "line 1: CData section not finished\néé€x\n<a><b><![CDATA[éé€xyz\n                         ^\nline 1: Premature end of data in tag b line 1\n<a><b><![CDATA[éé€xyz\n                         ^",
        ),
        (
            "select '<a><!-- x </a>'::xml",
            "2200N invalid XML content @8",
            "line 1: Comment not terminated\n<a><!-- x </a>\n              ^\nline 1: Premature end of data in tag a line 1\n<a><!-- x </a>\n              ^",
        ),
        (
            "select '<a><?pi x </a>'::xml",
            "2200N invalid XML content @8",
            "line 1: ParsePI: PI pi never end ...\n<a><?pi x </a>\n              ^\nline 1: Premature end of data in tag a line 1\n<a><?pi x </a>\n              ^",
        ),
        (
            "select '<![CDATA[xyz'::xml",
            "2200N invalid XML content @8",
            "line 1: CData section not finished\nx\n<![CDATA[xyz\n            ^",
        ),
        (
            "select xmlparse(document '<a>\n<![CDATA[xyz')",
            "2200M invalid XML document @",
            "line 2: CData section not finished\nx\n<![CDATA[xyz\n            ^\nline 2: Premature end of data in tag a line 1\n<![CDATA[xyz\n            ^",
        ),
        (
            "select xmlparse(document '<!-- x')",
            "2200M invalid XML document @",
            "line 1: Comment not terminated\n<!-- x\n      ^\nline 1: Start tag expected, '<' not found\n<!-- x\n      ^",
        ),
    ] {
        assert_eq!(refusal(&mut s, sql), (want.into(), detail.into()), "{sql}");
    }
    // what it had read, up to 50 characters
    let digits = "0123456789".repeat(6);
    let (_, detail) = refusal(&mut s, &format!("select '<a><![CDATA[{digits}'::xml"));
    let want = format!("line 1: CData section not finished\n{}\n", &digits[..50]);
    assert!(detail.starts_with(&want), "{detail}");
}
