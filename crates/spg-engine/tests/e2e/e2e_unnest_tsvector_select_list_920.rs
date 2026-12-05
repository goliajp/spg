use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;
use spg_storage::DataType;

#[test]
fn e2e_unnest_tsvector_select_list_920() {
    let mut engine = Engine::new();
    for (sql, expected) in [
        (
            "SELECT unnest(to_tsvector('simple','a b a'))",
            "(a,\"{1,3}\",\"{D,D}\")\n(b,{2},{D})",
        ),
        (
            "SELECT unnest('a:1A,3C b'::tsvector)",
            "(a,\"{1,3}\",\"{A,C}\")\n(b,,)",
        ),
        ("SELECT unnest(NULL::tsvector)", ""),
        ("SELECT unnest(''::tsvector)", ""),
        ("CREATE TABLE documents (body tsvector)", ""),
        (
            "INSERT INTO documents VALUES ('a:1A,3C b'), (NULL), ('')",
            "",
        ),
        (
            "SELECT unnest(body) FROM documents",
            "(a,\"{1,3}\",\"{A,C}\")\n(b,,)",
        ),
        (
            "SELECT unnest('a:1'::tsvector), unnest(ARRAY[10,20])",
            "(a,{1},{D})|10\n|20",
        ),
        ("SELECT unnest(ARRAY[10,20])", "10\n20"),
    ] {
        assert_eq!(run(&mut engine, sql), expected, "{sql}");
    }

    let fields = [
        (25, DataType::Text),
        (1005, DataType::SmallIntArray),
        (1009, DataType::TextArray),
    ];
    for sql in [
        "SELECT unnest(to_tsvector('simple','a b a')) AS entry",
        "SELECT unnest(NULL::tsvector) AS entry",
        "SELECT unnest(body) AS entry FROM documents",
    ] {
        let statement = spg_sql::parser::parse_statement(sql).unwrap();
        let (_, columns) = engine.describe_prepared(&statement);
        assert_eq!(columns.len(), 1, "{sql}");
        assert_eq!(columns[0].name, "entry", "{sql}");
        assert_eq!(
            columns[0].record_fields.as_deref(),
            Some(fields.as_slice()),
            "{sql}"
        );
    }
}

#[test]
fn target_list_unnest_streams_records() {
    use spg_engine::{CancelToken, StreamItem};

    let engine = Engine::new();
    for (sql, expected) in [
        (
            "SELECT unnest(to_tsvector('simple','a b a')) AS entry",
            &["(a,\"{1,3}\",\"{D,D}\")", "(b,{2},{D})"][..],
        ),
        ("SELECT unnest(NULL::tsvector) AS entry", &[][..]),
    ] {
        let prepared = engine.prepare_select_streaming(sql).unwrap();
        let mut header = false;
        let mut rows = Vec::new();
        engine
            .execute_readonly_select_streaming_prepared(
                &prepared.stmt,
                CancelToken::none(),
                |item| {
                    match item {
                        StreamItem::Header(columns) => {
                            assert_eq!(columns.len(), 1, "{sql}");
                            assert_eq!(columns[0].name, "entry", "{sql}");
                            assert!(columns[0].record_fields.is_some(), "{sql}");
                            header = true;
                        }
                        StreamItem::Row(cells) => {
                            rows.push(spg_engine::eval::value_to_text(cells.get(0).unwrap()));
                        }
                    }
                    Ok(())
                },
            )
            .unwrap();
        assert!(header, "{sql}");
        assert_eq!(rows, expected, "{sql}");
    }
}
