//! XMLTABLE in FROM: the row XPath selects the rows, each column's XPath
//! runs from the row node and its result is read by the column type's
//! input, DEFAULT fills an empty result only when one is needed, and a
//! view over it is written back as PostgreSQL writes it. Every expected
//! value is PostgreSQL 18.6's answer to the same statement.

use spg_engine::{Engine, QueryResult};

fn rows(e: &mut Engine, sql: &str) -> Vec<String> {
    match e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}")) {
        QueryResult::Rows { rows, .. } => rows
            .iter()
            .map(|r| {
                let cells: Vec<String> = (r.values.iter())
                    .map(|v| match v {
                        spg_storage::Value::Null => String::from("NULL"),
                        v => spg_engine::eval::value_to_text(v),
                    })
                    .collect();
                cells.join("|")
            })
            .collect(),
        other => panic!("{sql}: {other:?}"),
    }
}

fn err(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Err(er) => er.to_string(),
        Ok(r) => panic!("{sql}: expected an error, got {r:?}"),
    }
}

#[test]
fn a_column_reads_its_xpath_result_as_postgresql_does() {
    let mut e = Engine::new();
    for (sql, want) in [
        (
            "select * from xmltable('/r/x' passing '<r><x a=\"q\"><y>1</y>t<y>2</y></x></r>' \
             columns v text path '.', w xml path '.', a text path '@a', aa xml path '@a')",
            vec!["1t2|<x a=\"q\"><y>1</y>t<y>2</y></x>|q|q"],
        ),
        (
            "select * from xmltable('/r/x' passing '<r><x a=\"q&amp;\"><y>1&lt;</y></x></r>' \
             columns v text path 'y', w xml path 'y/text()', a xml path '@a', \
             s xml path 'string(y)', b xml path 'count(y)>0')",
            vec!["1<|1&lt;|q&amp;|1&lt;|true"],
        ),
        (
            "select * from xmltable('/r/x' passing '<r><x><y>1</y><y>2</y></x></r>' columns \
             c int path 'count(y)', b bool path 'count(y)>1', bi int path 'count(y)>1', \
             bt text path 'count(y)>1', n float8 path '1 div 3', nn text path '1 div 0', \
             big text path '100000000000000000000', small text path '0.000001')",
            vec!["2|true|1|true|0.333333333333333|Infinity|1e+20|1e-06"],
        ),
        (
            "select * from xmltable('/r/x' passing '<r><x><y>1</y><y>2</y></x></r>' \
             columns v xml path 'y')",
            vec!["<y>1</y><y>2</y>"],
        ),
        (
            "select * from xmltable('/r/x' passing '<r><x><![CDATA[<a&b>]]></x><x>a&amp;b&#65;</x>\
             <x><!-- c -->k<?pi d?></x></r>' columns v text path '.', c xml path 'comment()', \
             t xml path 'text()')",
            vec![
                "<a&b>|NULL|<![CDATA[<a&b>]]>",
                "a&bA|NULL|a&amp;bA",
                "k|<!-- c -->|k",
            ],
        ),
        (
            "select * from xmltable('/r/x/y' passing '<r><x n=\"1\"><y>a</y></x><x n=\"2\"><y>b</y>\
             <y>c</y></x></r>' columns n int path '../@n', y text path '.', o for ordinality)",
            vec!["1|a|1", "2|b|2", "2|c|3"],
        ),
        (
            "select * from xmltable('/r/x' passing '<r><x><z>a</z></x></r>' \
             columns z text, \"Z\" text, z2 text path 'Z')",
            vec!["a|NULL|NULL"],
        ),
        (
            "select * from xmltable('//namespace::*' passing '<r xmlns:p=\"u\"/>' \
             columns a text path '.')",
            vec!["http://www.w3.org/XML/1998/namespace", "u"],
        ),
        (
            "select * from xmltable('/r' passing '<r><a> 12 </a></r>' \
             columns a int path 'a', b text path 'a')",
            vec!["12| 12 "],
        ),
        (
            "select * from xmltable('count(/r)' passing '<r/>' columns z text)",
            vec![],
        ),
        (
            "select * from xmltable('/r/x' passing null columns z text)",
            vec![],
        ),
        (
            "select * from xmltable('/r/x' passing '<r><x>abc   </x></r>' \
             columns a varchar(3) path '.', b char(2) path '\"ab  \"')",
            vec!["abc|ab"],
        ),
    ] {
        assert_eq!(rows(&mut e, sql), want, "{sql}");
    }
}

#[test]
fn defaults_not_null_and_the_refusals() {
    let mut e = Engine::new();
    for (sql, want) in [
        (
            "select * from xmltable('/r/x' passing '<r><x/></r>' \
             columns v text path 'y', w text path 'y' default 'dd', z int path 'y' default 7 not null)",
            vec!["NULL|dd|7"],
        ),
        // a cast after the unparenthesized document is a column's, not the document's
        (
            "select * from xmltable('/r' passing '<r/>' columns a int path 'x' default '5'::int, \
             b text path 'x'::text)",
            vec!["5|NULL"],
        ),
        (
            "select * from xmltable('/r' passing '<r/>' columns a int path 'x' default 2.7, \
             c text path 'x' default 5, d int path 'x' default null)",
            vec!["3|5|NULL"],
        ),
        (
            "select * from xmltable(xmlnamespaces('http://x' as a), '/a:r/a:x' \
             passing '<r xmlns=\"http://x\"><x>1</x></r>' columns v text path '.', w text path 'a:y')",
            vec!["1|NULL"],
        ),
        (
            "select * from xmltable(xmlnamespaces(default 'http://x'), '/r' passing null columns a int)",
            vec![],
        ),
    ] {
        assert_eq!(rows(&mut e, sql), want, "{sql}");
    }
    for (sql, want) in [
        (
            "select * from xmltable('/r/x' passing '<r><x><y>1</y><y>2</y></x></r>' columns v text path 'y')",
            "more than one value returned by column XPath expression",
        ),
        (
            "select * from xmltable('/r/x' passing '<r><x/></r>' columns z int path 'y' not null)",
            "null is not allowed in column \"z\"",
        ),
        (
            "select * from xmltable('/r/x' passing '<r><x><y/></x></r>' columns q int path 'y')",
            "invalid input syntax for type integer: \"\"",
        ),
        (
            "select * from xmltable('/r/x' passing '<r><x>abcd</x></r>' columns z varchar(3) path '.')",
            "value too long for type character varying(3)",
        ),
        (
            "select * from xmltable(null passing '<r/>' columns z text)",
            "row filter expression must not be null",
        ),
        (
            "select * from xmltable('/r/x' passing '<r><x/></r>' columns z text path null)",
            "column filter expression must not be null\nDETAIL:  Filter for column \"z\" is null.",
        ),
        (
            "select * from xmltable('' passing '<r/>' columns z text)",
            "row path filter must not be empty string",
        ),
        (
            "select * from xmltable('/r' passing '<r/>' columns z text path '')",
            "column path filter must not be empty string",
        ),
        (
            "select * from xmltable('/r/x' passing '<r><x/></r><r/>' columns z text)",
            "could not parse XML document",
        ),
        (
            "select * from xmltable('/r' passing '<r/>' columns a int path 'q:x')",
            "could not create XPath object\nDETAIL:  Undefined namespace prefix",
        ),
        (
            "select * from xmltable('/nomatch' passing '<r/>' columns a int path 'x[')",
            "invalid XPath expression",
        ),
        (
            "select * from xmltable(xmlnamespaces(default 'x'), '/r' passing '<r/>' columns a int)",
            "DEFAULT namespace is not supported",
        ),
        (
            "select * from xmltable(xmlnamespaces(null as p), '/r' passing '<r/>' columns a int)",
            "namespace URI must not be null",
        ),
        // a default that reads no column is evaluated ahead, needed or not
        (
            "select * from xmltable('/r' passing '<r><a>1</a></r>' columns a int default 1/0)",
            "division by zero",
        ),
        (
            "select * from xmltable('/r' passing '<r/>' columns b xml path 'x' default 'a<b')",
            "invalid XML content",
        ),
        (
            "select * from xmltable('/r' passing '<r/>' columns a int path 'x' default null not null)",
            "null is not allowed in column \"a\"",
        ),
        (
            "select * from xmltable('/r' passing '<r/>' columns a int default 'abc')",
            "invalid input syntax for type integer: \"abc\"",
        ),
        (
            "select * from xmltable('/r' passing '<r/>' columns c bool path 'x' default 1)",
            "argument of XMLTABLE must be type boolean, not type integer",
        ),
        (
            "select * from xmltable('/r' passing ('<r/>'::text) columns a int)",
            "argument of XMLTABLE must be type xml, not type text",
        ),
        (
            "select * from xmltable('/r' passing '<r/>' columns a int, a text)",
            "column name \"a\" is not unique",
        ),
        (
            "select * from xmltable('/r' passing '<r/>' columns a int) as t(a, b)",
            "XMLTABLE function has 1 columns available but 2 columns specified",
        ),
    ] {
        let got = err(&mut e, sql);
        assert!(got.contains(want), "{sql}: {got}");
    }
}

#[test]
fn an_xmltable_reads_the_rows_to_its_left() {
    let mut e = Engine::new();
    e.execute("create table docs(id int, z int, p text, d xml)")
        .unwrap();
    e.execute(
        "insert into docs values (1, 0, 'a', '<r><x><a>1</a></x><x><b>2</b></x></r>'), \
         (2, 1, 'b', '<r><x><a>3</a><b>4</b></x></r>'), (3, 2, 'a', null), (4, 0, 'a', '<r/>')",
    )
    .unwrap();
    for (sql, want) in [
        (
            "select docs.id, t.* from docs, xmltable('/r/x' passing d columns a int, b int) t order by 1, 2",
            vec!["1|1|NULL", "1|NULL|2", "2|3|4"],
        ),
        // the default is read only where it is needed: id 2 has every `a`,
        // and its default would divide by zero
        (
            "select docs.id, t.* from docs, xmltable('/r/x' passing d columns a int path 'a' \
             default 10/(z - 1)) t where docs.id = 2",
            vec!["2|3"],
        ),
        (
            "select docs.id, t.* from docs, xmltable('/r/x' passing d columns a int path p \
             default id*100) t order by 1, 2",
            vec!["1|1", "1|100", "2|4"],
        ),
        (
            "select docs.id, t.* from docs left join lateral xmltable('/r/x' passing d \
             columns a int) t on true order by 1, 2",
            vec!["1|1", "1|NULL", "2|3", "3|NULL", "4|NULL"],
        ),
        (
            "select docs.id, t.* from docs cross join lateral xmltable('/r/x' passing docs.d \
             columns o for ordinality, a int) as t order by 1, 2",
            vec!["1|1|1", "1|2|NULL", "2|1|3"],
        ),
        (
            "select id, (select string_agg(a::text, ',') from xmltable('/r/x/*' passing docs.d \
             columns a int path '.')) from docs order by 1",
            vec!["1|1,2", "2|3,4", "3|NULL", "4|NULL"],
        ),
        (
            "select * from xmltable('/r' passing '<r/>' columns a int path 'x', b text) as t(c)",
            vec!["NULL|NULL"],
        ),
        // a bare name XMLTABLE's own columns do not supply is the outer row's
        (
            "select id, (select count(*) from xmltable('/a/b' passing xmlelement(name a, \
             xmlelement(name b, id), xmlelement(name b, id)) columns v int path '.')) \
             from (values (1), (2)) v(id)",
            vec!["1|2", "2|2"],
        ),
    ] {
        assert_eq!(rows(&mut e, sql), want, "{sql}");
    }
    e.execute(
        "prepare pq(xml, text) as select * from xmltable('/r/x' passing $1 columns v text path $2)",
    )
    .unwrap();
    assert_eq!(
        rows(&mut e, "execute pq('<r><x><k>9</k></x></r>', 'k')"),
        vec!["9"]
    );
    let got = err(
        &mut e,
        "select docs.id, t.* from docs, xmltable('/r/x' passing d columns a int path 'a' \
         default 10/z) t",
    );
    assert!(got.contains("division by zero"), "{got}");
    e.execute(
        "create table cx as select * from xmltable('/r' passing '<r/>' columns o for ordinality, \
         a int, c varchar(4), d numeric(6,2), e xml, f bool, k char(3), l int[] path '\"{1,2}\"')",
    )
    .unwrap();
    assert_eq!(
        rows(
            &mut e,
            "select attname, format_type(atttypid, atttypmod) from pg_attribute \
             where attrelid = 'cx'::regclass and attnum > 0 order by attnum"
        ),
        vec![
            "o|integer",
            "a|integer",
            "c|character varying(4)",
            "d|numeric(6,2)",
            "e|xml",
            "f|boolean",
            "k|character(3)",
            "l|integer[]"
        ]
    );
}

#[test]
fn a_view_over_xmltable_reads_back_as_postgresql_writes_it() {
    let mut e = Engine::new();
    e.execute("create table docs(id int, p text, d xml)")
        .unwrap();
    e.execute(
        "create view w1 as select * from xmltable('/r/x' passing '<r><x a=\"1\"/></r>' columns \
         a int path '@a', b text, o for ordinality, c text default 'z' not null, \
         e varchar(3) null, f xml path '.' default '<q/>')",
    )
    .unwrap();
    e.execute(
        "create view w2 as select t.a from xmltable(xmlnamespaces('http://x' as \"P\", \
         default 'http://d'), '/r' passing by ref '<r/>' by value columns a int) t",
    )
    .unwrap();
    e.execute(
        "create view w3 as select docs.id, t.* from docs, xmltable(('/r/' || p) passing d \
         columns a int path p default id * 100 not null) t",
    )
    .unwrap();
    e.execute(
        "create view w4 as select docs.id, x.a from docs cross join lateral \
         xmltable('/r' passing '<r/>' columns a int) x",
    )
    .unwrap();
    for (sql, want) in [
        (
            "select pg_get_viewdef('w1')",
            " SELECT a,\n    b,\n    o,\n    c,\n    e,\n    f\n   FROM XMLTABLE(('/r/x'::text) \
             PASSING ('<r><x a=\"1\"/></r>'::xml) COLUMNS a integer PATH ('@a'::text), b text, \
             o FOR ORDINALITY, c text DEFAULT ('z'::text) NOT NULL, e character varying(3), \
             f xml DEFAULT ('<q/>'::xml) PATH ('.'::text));",
        ),
        (
            "select pg_get_viewdef('w2')",
            " SELECT a\n   FROM XMLTABLE(XMLNAMESPACES ('http://x'::text AS \"P\", \
             DEFAULT 'http://d'::text), ('/r'::text) PASSING ('<r/>'::xml) COLUMNS a integer) t;",
        ),
        (
            "select pg_get_viewdef('w3')",
            " SELECT docs.id,\n    t.a\n   FROM docs,\n    LATERAL XMLTABLE((('/r/'::text || \
             docs.p)) PASSING (docs.d) COLUMNS a integer DEFAULT ((docs.id * 100)) \
             PATH (docs.p) NOT NULL) t;",
        ),
        (
            "select pg_get_viewdef('w3', true)",
            " SELECT docs.id,\n    t.a\n   FROM docs,\n    LATERAL XMLTABLE(('/r/'::text || \
             docs.p) PASSING (docs.d) COLUMNS a integer DEFAULT (docs.id * 100) \
             PATH (docs.p) NOT NULL) t;",
        ),
        (
            "select pg_get_viewdef('w4')",
            " SELECT docs.id,\n    x.a\n   FROM (docs\n     CROSS JOIN LATERAL \
             XMLTABLE(('/r'::text) PASSING ('<r/>'::xml) COLUMNS a integer) x);",
        ),
    ] {
        assert_eq!(rows(&mut e, sql), vec![want], "{sql}");
    }
    assert_eq!(
        rows(&mut e, "select * from w1"),
        vec!["1|NULL|1|z|NULL|<x a=\"1\"/>"]
    );
    let got = err(&mut e, "select * from w2");
    assert!(got.contains("DEFAULT namespace is not supported"), "{got}");
}

/// A default already of the column's type keeps its precision; one of
/// another type, or an untyped literal, takes the column's modifier.
/// PostgreSQL 18.6's answers.
#[test]
fn a_default_of_the_columns_own_type_keeps_its_precision() {
    let mut e = Engine::new();
    let col = |decl: &str| {
        format!("select a from xmltable('/r/x' passing '<r><x/></r>' columns a {decl})")
    };
    for (decl, want) in [
        ("numeric(5,2) path 'a' default 1.005", "1.005"),
        ("numeric(5,2) path 'a' default 1.005::numeric(6,3)", "1.005"),
        ("numeric(5,2) path 'a' default '1.005'", "1.01"),
        ("numeric(5,2) path 'a' default 7", "7.00"),
        (
            "timestamp(0) path 'a' default '2024-01-01 10:00:00.6'::timestamp",
            "2024-01-01 10:00:00.6",
        ),
        (
            "timestamp(0) path 'a' default '2024-01-01 10:00:00.6'",
            "2024-01-01 10:00:01",
        ),
    ] {
        assert_eq!(rows(&mut e, &col(decl)), vec![want], "{decl}");
    }
}
