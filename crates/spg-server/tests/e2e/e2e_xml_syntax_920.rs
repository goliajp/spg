//! The SQL/XML calls written in their own syntax: XMLATTRIBUTES,
//! XMLSERIALIZE, XMLPI, XMLROOT, `IS [NOT] DOCUMENT` and XMLEXISTS were
//! syntax errors, and a view over any of them, XMLELEMENT, XMLFOREST,
//! XMLPARSE or XMLCONCAT included, was written back as calls of internal
//! names (`"xmlelement"('foo')`). The expectations are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn the_xml_calls_answer_as_postgresql_does() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "set timezone = 'UTC'");
    ok(&mut s, "create table xt (a text, n int, x xml)");
    ok(&mut s, "insert into xt values ('v', 1, '<r>1</r>')");
    for (sql, want) in [
        (
            "select xmlelement(name Foo, xmlattributes(true as t, null as n, '<\"&' as q), \
             '<x>', 1.5, true, '<b/>'::xml, null)",
            "<foo t=\"true\" q=\"&lt;&quot;&amp;\">&lt;x&gt;1.5true<b/></foo>",
        ),
        (
            "select xmlelement(name foo, xmlattributes(a as b, n), 'c') from xt",
            "<foo b=\"v\" n=\"1\">c</foo>",
        ),
        ("select xmlforest(a, n as m) from xt", "<a>v</a><m>1</m>"),
        (
            "select xmlelement(name a, true, '2020-01-02 10:00:01.5'::timestamp, \
             '2020-01-02 10:00:00+00'::timestamptz, '\\x0102'::bytea, array[1,2])",
            "<a>true2020-01-02T10:00:01.52020-01-02T10:00:00+00:00AQI=<element>1</element><element>2</element></a>",
        ),
        ("select xmlserialize(content x as text) from xt", "<r>1</r>"),
        (
            "select xmlserialize(content '<a><b>1</b><c><d/></c></a><e>x</e>'::xml as text indent)",
            "<a>\n  <b>1</b>\n  <c>\n    <d/>\n  </c>\n</a>\n<e>x</e>",
        ),
        (
            "select xmlserialize(document '<a>t<b>1</b></a>'::xml as text indent)",
            "<a>t<b>1</b></a>",
        ),
        ("select xmlpi(name php, 'echo')", "<?php echo?>"),
        ("select xmlpi(name Foo, ' b c ')", "<?foo b c ?>"),
        (
            "select xmlroot(x, version '1.0', standalone yes) from xt",
            "<?xml version=\"1.0\" standalone=\"yes\"?><r>1</r>",
        ),
        (
            "select xmlroot('<?xml version=\"1.1\" standalone=\"yes\"?><r/>'::xml, version no value)",
            "<?xml version=\"1.0\" standalone=\"yes\"?><r/>",
        ),
        (
            "select xmlroot('<?xml version=\"1.1\" standalone=\"yes\"?><r/>'::xml, version '2', \
             standalone no value)",
            "<?xml version=\"2\"?><r/>",
        ),
        ("select xmlroot('<r/>'::xml, version no value)", "<r/>"),
        (
            "select concat_ws(',', x is document, x is not document, '<a/><b/>'::xml is document, \
             '<?xml version=\"1.0\"?><!-- c --><a/>'::xml is document) from xt",
            "t,f,f,t",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    for (sql, want) in [
        (
            "select xmlpi(name xml)",
            "invalid XML processing instruction",
        ),
        (
            "select xmlpi(name a, 'x?>y')",
            "invalid XML processing instruction",
        ),
        (
            "select xmlserialize(document 'x<a/>'::xml as text)",
            "not an XML document",
        ),
        (
            "select xmlserialize(content x as varchar(3)) from xt",
            "value too long for type character varying(3)",
        ),
        (
            "select xmlelement(name a, xmlattributes(1 + 1))",
            "unnamed XML attribute value must be a column reference",
        ),
        (
            "select xmlforest(1 + 1)",
            "unnamed XML element value must be a column reference",
        ),
    ] {
        let got = err(&mut s, sql);
        assert!(got.contains(want), "{sql}: {got}");
    }
}

#[test]
fn a_view_writes_the_xml_calls_back_in_their_syntax() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "create table xt (a text, n int, x xml)");
    ok(
        &mut s,
        "create view xv as select xmlelement(name foo) as e1, \
         xmlelement(name \"Foo Bar\", a, 'c') as e2, \
         xmlelement(name foo, xmlattributes(a as b, n, 'k' as z), 'c') as e3, \
         xmlforest(a, n as m) as f, xmlparse(content a) as p1, \
         xmlparse(document a preserve whitespace) as p2, \
         xmlserialize(content x as text) as s1, \
         xmlserialize(document x as varchar(10) indent) as s2, \
         xmlpi(name php) as pi1, xmlpi(name php, a) as pi2, \
         xmlroot(x, version '1.0', standalone yes) as r1, xmlroot(x, version no value) as r2, \
         xmlroot(x, version '1.1', standalone no value) as r3, xmlconcat(x, x) as c, \
         x is document as d, x is not document as nd, xmlexists('/r' passing x) as ex, \
         xmlexists('/r' passing by ref x by ref) as ex2 from xt",
    );
    assert_eq!(
        one(&mut s, "select pg_get_viewdef('xv'::regclass)"),
        " SELECT XMLELEMENT(NAME foo) AS e1,
    XMLELEMENT(NAME \"Foo Bar\", a, 'c') AS e2,
    XMLELEMENT(NAME foo, XMLATTRIBUTES(a AS b, n AS n, 'k' AS z), 'c') AS e3,
    XMLFOREST(a AS a, n AS m) AS f,
    XMLPARSE(CONTENT a STRIP WHITESPACE) AS p1,
    XMLPARSE(DOCUMENT a PRESERVE WHITESPACE) AS p2,
    XMLSERIALIZE(CONTENT x AS text NO INDENT) AS s1,
    (XMLSERIALIZE(DOCUMENT x AS character varying(10) INDENT))::character varying(10) AS s2,
    XMLPI(NAME php) AS pi1,
    XMLPI(NAME php, a) AS pi2,
    XMLROOT(x, VERSION '1.0'::text, STANDALONE YES) AS r1,
    XMLROOT(x, VERSION NO VALUE) AS r2,
    XMLROOT(x, VERSION '1.1'::text, STANDALONE NO VALUE) AS r3,
    XMLCONCAT(x, x) AS c,
    x IS DOCUMENT AS d,
    (NOT x IS DOCUMENT) AS nd,
    XMLEXISTS(('/r'::text) PASSING (x)) AS ex,
    XMLEXISTS(('/r'::text) PASSING (x)) AS ex2
   FROM xt;"
    );
}
