//! 9.2.0 — `xpath`, `xpath_exists` and `XMLEXISTS` evaluate XPath 1.0 over
//! a parsed document. Every expected value below is PostgreSQL 18.6's
//! answer to the same statement, taken from a live server.

use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

fn first(e: &mut Engine, sql: &str) -> Value<'static> {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => rows[0].values[0].clone(),
        other => panic!("{sql}: {other:?}"),
    }
}

/// The elements of the xml[] `sql` answers.
fn items(e: &mut Engine, sql: &str) -> Vec<String> {
    match first(e, sql) {
        Value::XmlArray(v) => v.into_iter().map(Option::unwrap_or_default).collect(),
        other => panic!("{sql}: {other:?}"),
    }
}

/// The SQLSTATE and whole message of the error `sql` draws.
fn refusal(e: &mut Engine, sql: &str) -> String {
    let err = e.execute(sql).map(|_| ()).expect_err(sql);
    let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
    format!("{code} {msg}")
}

const DOC: &str = "<r a=\"1\" b='x&amp;y'><i id=\"1\">one</i><i id=\"2\">two<b>bold</b> tail</i>\
<!-- c --><?pi data?><e/><n>3</n><n>4.5</n><t><![CDATA[<raw>]]></t>&amp;&lt;</r>";

fn on_doc(e: &mut Engine, path: &str) -> Vec<String> {
    items(
        e,
        &format!("SELECT xpath('{path}', '{}'::xml)", DOC.replace('\'', "''")),
    )
}

#[test]
fn nodes_are_written_out_as_libxml_writes_them() {
    let mut e = Engine::new();
    assert_eq!(
        on_doc(&mut e, "/r/i"),
        ["<i id=\"1\">one</i>", "<i id=\"2\">two<b>bold</b> tail</i>"]
    );
    assert_eq!(on_doc(&mut e, "/r/@*"), ["1", "x&amp;y"]);
    assert_eq!(on_doc(&mut e, "/r/t/text()"), ["<![CDATA[<raw>]]>"]);
    assert_eq!(on_doc(&mut e, "/r/text()"), ["&amp;&lt;"]);
    assert_eq!(
        on_doc(&mut e, "/r/node()")[2..5],
        ["<!-- c -->", "<?pi data?>", "<e/>"]
    );
    assert_eq!(on_doc(&mut e, "//text()").len(), 8);
    assert_eq!(
        on_doc(&mut e, "/r/i/b/following::*"),
        ["<e/>", "<n>3</n>", "<n>4.5</n>", "<t><![CDATA[<raw>]]></t>"]
    );
    assert!(on_doc(&mut e, "/")[0].ends_with("&amp;&lt;</r>\n"));
    assert_eq!(
        items(&mut e, "SELECT xpath('/', '<!--c--><?p x?><r/><!--d-->')"),
        ["<!--c-->\n<?p x?>\n<r/>\n<!--d-->\n"]
    );
    assert_eq!(
        items(
            &mut e,
            "SELECT xpath('/r', '<r a=\"é&#10;&#9;&lt;&quot;''\">é</r>')"
        ),
        ["<r a=\"&#xE9;&#10;&#9;&lt;&quot;'\">é</r>"]
    );
}

#[test]
fn scalar_results_are_one_element_arrays() {
    let mut e = Engine::new();
    assert_eq!(on_doc(&mut e, "count(/r/i)"), ["2"]);
    assert_eq!(on_doc(&mut e, "sum(/r/n)"), ["7.5"]);
    assert_eq!(on_doc(&mut e, "string(/r/i[2])"), ["twobold tail"]);
    assert_eq!(on_doc(&mut e, "boolean(/r/x)"), ["false"]);
    assert_eq!(on_doc(&mut e, "/nosuch"), Vec::<String>::new());
    for (path, want) in [
        ("1 div 3", "0.3333333333333333"),
        ("1.23456789", "1.2345678900000001"),
        ("123456789012345678", "1.234567890123457e+17"),
        ("0 div -1", "-0"),
        ("string(0 div -1)", "0"),
        ("string(1 div 3)", "0.333333333333333"),
        ("string(2147483647)", "2.147483647e+09"),
        ("string(0.00001)", "0.00001"),
        ("string(-0.000001)", "-1e-06"),
        ("string(4.35 * 100)", "435"),
        ("round(-0.5)", "-0"),
        ("number('-')", "-0"),
        ("number('1e')", "1"),
        ("substring('12345', 1.5, 2.6)", "234"),
        ("\"<a>&\"", "&lt;a&gt;&amp;"),
    ] {
        assert_eq!(
            items(
                &mut e,
                &format!("SELECT xpath('{}', '<r/>')", path.replace('\'', "''"))
            ),
            [want],
            "{path}"
        );
    }
}

#[test]
fn namespaces_resolve_and_travel_with_a_copied_node() {
    let mut e = Engine::new();
    assert_eq!(
        items(
            &mut e,
            "SELECT xpath('/my:a/text()', '<a xmlns=\"http://example.com\">test</a>', ARRAY[ARRAY['my', 'http://example.com']])"
        ),
        ["test"]
    );
    assert_eq!(
        items(
            &mut e,
            "SELECT xpath('//y:b', '<a xmlns:p=\"urn:p\" xmlns:q=\"urn:q\"><p:b q:at=\"1\"><q:c/><d xmlns=\"urn:d\"/></p:b></a>', ARRAY[ARRAY['y','urn:p']])"
        ),
        ["<p:b xmlns:p=\"urn:p\" xmlns:q=\"urn:q\" q:at=\"1\"><q:c/><d xmlns=\"urn:d\"/></p:b>"]
    );
    assert_eq!(
        items(
            &mut e,
            "SELECT xpath('//b', '<a xmlns:p=\"urn:p\"><b xmlns:z=\"urn:z\" p:at=\"1\"/></a>')"
        ),
        ["<b xmlns:z=\"urn:z\" xmlns:p=\"urn:p\" p:at=\"1\"/>"]
    );
    assert_eq!(
        items(&mut e, "SELECT xpath('/a', '<a xmlns=\"urn:x\"><b/></a>')"),
        Vec::<String>::new()
    );
    assert_eq!(
        items(
            &mut e,
            "SELECT xpath('//*/namespace::*', '<a xmlns:p=\"urn:p\"><b xmlns:q=\"urn:q\" xmlns:p=\"urn:p2\"/></a>')"
        ),
        [
            "http://www.w3.org/XML/1998/namespace",
            "urn:p",
            "http://www.w3.org/XML/1998/namespace",
            "urn:p2",
            "urn:q"
        ]
    );
}

#[test]
fn exists_is_true_for_any_value_but_an_empty_node_set() {
    let mut e = Engine::new();
    let row = |e: &mut Engine, sql: &str| first(e, sql);
    assert_eq!(
        row(
            &mut e,
            "SELECT xmlexists('//i' PASSING BY REF '<r><i/></r>')"
        ),
        Value::Bool(true)
    );
    assert_eq!(
        row(&mut e, "SELECT xmlexists('//z' PASSING '<r><i/></r>')"),
        Value::Bool(false)
    );
    assert_eq!(
        row(&mut e, "SELECT xpath_exists('false()', '<r/>')"),
        Value::Bool(true)
    );
    assert_eq!(
        row(&mut e, "SELECT xpath_exists('/r', NULL::xml)"),
        Value::Null
    );
}

#[test]
fn refusals_carry_postgres_words() {
    let mut e = Engine::new();
    let ctx = "\nCONTEXT:  SQL function \"xpath\" statement 1";
    for (sql, want) in [
        (
            "SELECT xpath('/r[', '<r/>')",
            format!("10608 invalid XPath expression\nDETAIL:  Invalid expression{ctx}"),
        ),
        (
            "SELECT xpath('/r[1', '<r/>')",
            format!("10608 invalid XPath expression\nDETAIL:  Invalid predicate{ctx}"),
        ),
        (
            "SELECT xpath('\"abc', '<r/>')",
            format!("10608 invalid XPath expression\nDETAIL:  Unfinished literal{ctx}"),
        ),
        (
            "SELECT xpath('foo()', '<r/>')",
            format!("10608 could not create XPath object\nDETAIL:  Unregistered function{ctx}"),
        ),
        (
            "SELECT xpath('concat(\"a\")', '<r/>')",
            format!(
                "10608 could not create XPath object\nDETAIL:  Invalid number of arguments{ctx}"
            ),
        ),
        (
            "SELECT xpath('/nosuch/p:x', '<r/>')",
            format!(
                "10608 could not create XPath object\nDETAIL:  Undefined namespace prefix{ctx}"
            ),
        ),
        (
            "SELECT xpath('count(1)', '<r/>')",
            format!("10608 could not create XPath object\nDETAIL:  Invalid type{ctx}"),
        ),
        (
            "SELECT xpath('', '<r/>')",
            format!("10608 empty XPath expression{ctx}"),
        ),
        (
            "SELECT xpath('/r', 'notxml')",
            format!(
                "2200M could not parse XML document\nDETAIL:  line 1: Start tag expected, '<' not found\nnotxml\n^{ctx}"
            ),
        ),
        (
            "SELECT xpath('/a', '<a/><b/>'::xml)",
            format!(
                "2200M could not parse XML document\nDETAIL:  line 1: Extra content at the end of the document\n<a/><b/>\n    ^{ctx}"
            ),
        ),
        (
            "SELECT xpath('/', '<p:a/>')",
            format!(
                "2200M could not parse XML document\nDETAIL:  line 1: Namespace prefix p on a is not defined\n<p:a/>\n    ^{ctx}"
            ),
        ),
        (
            "SELECT xpath('/r', '<r/>', ARRAY['a','b'])",
            String::from(
                "22000 invalid array for XML namespace mapping\nDETAIL:  The array must be two-dimensional with length of the second axis equal to 2.",
            ),
        ),
        (
            "SELECT xpath('/r', '<r/>', ARRAY[ARRAY['a',NULL]])",
            String::from("22004 neither namespace name nor URI may be null"),
        ),
        (
            "SELECT xmlexists('foo()' PASSING '<r/>')",
            String::from("10608 could not create XPath object\nDETAIL:  Unregistered function"),
        ),
    ] {
        assert_eq!(refusal(&mut e, sql), want, "{sql}");
    }
}

#[test]
fn errors_wait_for_evaluation_to_reach_them() {
    let mut e = Engine::new();
    assert_eq!(
        items(&mut e, "SELECT xpath('false() and foo()', '<r/>')"),
        ["false"]
    );
    assert_eq!(
        items(&mut e, "SELECT xpath('/nosuch[foo()]', '<r/>')"),
        Vec::<String>::new()
    );
    assert_eq!(
        items(&mut e, "SELECT xpath('count(/nosuch[count(1)])', '<r/>')"),
        ["0"]
    );
}

/// XMLEXISTS takes primary expressions: a cast or an operator outside
/// parentheses is a syntax error at its token, as in PG.
#[test]
fn xmlexists_takes_primary_expressions() {
    let mut e = Engine::new();
    for (sql, near) in [
        ("SELECT xmlexists('/r' PASSING NULL::xml)", "::"),
        ("SELECT xmlexists('/r' PASSING '<r/>'::xml)", "::"),
        ("SELECT xmlexists('/r' || '' PASSING '<r/>')", "||"),
        ("SELECT xmlexists('/r' PASSING 1 + 1)", "+"),
    ] {
        let err = format!("{:?}", e.execute(sql).expect_err(sql));
        assert!(
            err.contains(&format!("syntax error at or near \\\"{near}\\\"")),
            "{sql}: {err}"
        );
    }
    for sql in [
        "SELECT xmlexists('/r' PASSING ('<r/>'::xml))",
        "SELECT xmlexists('/r' PASSING BY VALUE '<r/>' BY REF)",
        "SELECT xmlexists('/r' PASSING xmlparse(document '<r/>'))",
    ] {
        assert_eq!(first(&mut e, sql), Value::Bool(true), "{sql}");
    }
}
