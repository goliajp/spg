//! v7.37.17 (17.6 siblings) — XML probes.

use spg_engine::{Engine, QueryResult};

fn first(e: &mut Engine, sql: &str) -> spg_storage::Value<'static> {
    let r = e
        .execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
    let QueryResult::Rows { rows, .. } = r else {
        panic!("expected Rows");
    };
    rows[0].values[0].clone()
}

fn text(v: &spg_storage::Value<'_>) -> String {
    match v {
        spg_storage::Value::Text(s) => s.to_string(),
        other => panic!("expected Text, got {other:?}"),
    }
}

fn as_bool(v: &spg_storage::Value<'_>) -> bool {
    match v {
        spg_storage::Value::Bool(b) => *b,
        other => panic!("expected Bool, got {other:?}"),
    }
}

#[test]
fn xmlcomment_wraps_text() {
    let mut e = Engine::new();
    assert_eq!(
        text(&first(&mut e, "SELECT xmlcomment('hello')")),
        "<!--hello-->"
    );
    assert_eq!(text(&first(&mut e, "SELECT xmlcomment('')")), "<!---->");
}

#[test]
fn xmlcomment_rejects_dashes() {
    let mut e = Engine::new();
    assert!(e.execute("SELECT xmlcomment('bad -- middle')").is_err());
}

#[test]
fn xml_is_well_formed_shape_heuristic() {
    let mut e = Engine::new();
    assert!(as_bool(&first(
        &mut e,
        "SELECT xml_is_well_formed('<a></a>')"
    )));
    assert!(as_bool(&first(&mut e, "SELECT xml_is_well_formed('')")));
    assert!(!as_bool(&first(
        &mut e,
        "SELECT xml_is_well_formed('not xml')"
    )));
    // Well-formed nesting.
    assert!(as_bool(&first(
        &mut e,
        "SELECT xml_is_well_formed('<a><b></b></a>')"
    )));
    // Note: SPG's heuristic uses only tag-count balance and can
    // report false positives for malformed-nesting cases like
    // '<a><b></a>'. Real DOM-based validation queues with the
    // XML crate epic.
}

// PG 18.6: xpath('/a', '<a/>') is {<a/>}
#[test]
fn xpath_returns_the_matched_node() {
    let mut e = Engine::new();
    assert_eq!(
        first(&mut e, "SELECT xpath('/a', '<a/>')"),
        spg_storage::Value::XmlArray(vec![Some("<a/>".into())])
    );
}

#[test]
fn xpath_exists_finds_the_root() {
    let mut e = Engine::new();
    assert!(as_bool(&first(&mut e, "SELECT xpath_exists('/a', '<a/>')")));
}

#[test]
fn xml_null_passthrough() {
    let mut e = Engine::new();
    assert!(matches!(
        first(&mut e, "SELECT xmlcomment(NULL::text)"),
        spg_storage::Value::Null
    ));
    assert!(matches!(
        first(&mut e, "SELECT xml_is_well_formed(NULL::text)"),
        spg_storage::Value::Null
    ));
}

#[test]
fn xmlserialize_keeps_its_implicit_column_name_and_result_type() {
    use spg_sql::parser::parse_statement;
    use spg_storage::DataType;

    let mut engine = spg_engine::Engine::new();
    let sql = "SELECT XMLSERIALIZE(CONTENT '<tag/>'::xml AS text), \
               XMLSERIALIZE(DOCUMENT '<tag/>'::xml AS varchar(12)) AS serialized, \
               XMLPI(NAME example), XMLROOT('<tag/>'::xml, VERSION '1.1')";
    let expected = [
        ("xmlserialize", DataType::Text),
        ("serialized", DataType::Varchar(12)),
        ("xmlpi", DataType::Xml),
        ("xmlroot", DataType::Xml),
    ];
    let (_, described) = engine.describe_prepared(&parse_statement(sql).unwrap());
    let spg_engine::QueryResult::Rows { columns, rows } = engine.execute(sql).unwrap() else {
        panic!("{sql} did not return rows");
    };
    for schema in [&described, &columns] {
        let actual: Vec<_> = schema.iter().map(|c| (c.name.as_str(), c.ty)).collect();
        assert_eq!(actual, expected);
    }
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].values[0], spg_storage::Value::text("<tag/>"));
}
