use spg_engine::json::{self, JsonValue};
use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

const INSERT: &str = "WHEN NOT MATCHED THEN INSERT (id, v) VALUES (s.id, s.v)";
const INHERITED: &str = "MERGE INTO inherited t USING source s ON t.id = s.id
    WHEN NOT MATCHED THEN INSERT (id, v) VALUES (s.id, s.v)";
const PARTITIONED: &str = "MERGE INTO part t USING source s ON t.id = s.id
    WHEN NOT MATCHED THEN INSERT (id, v) VALUES (s.id, s.v)";
const INHERITED_MEMBERS: &[&str] = &["  Merge on inherited t_1", "  Merge on inherited_child t_2"];
const INHERITED_TEXT: &[&str] = &[
    "Merge on inherited t",
    "  ->  Hash Left Join",
    "        Hash Cond: (s.id = t.id)",
    "        ->  Seq Scan on source s",
    "        ->  Hash",
    "              ->  Append",
    "                    ->  Seq Scan on inherited t_1",
    "                    ->  Seq Scan on inherited_child t_2",
];

fn setup(sql: &[&str]) -> Engine {
    let mut e = Engine::new();
    e.execute("CREATE TABLE source (id int, v int)").unwrap();
    for sql in sql {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    e
}

fn inherited() -> Engine {
    setup(&[
        "CREATE TABLE inherited (id int, v int)",
        "CREATE TABLE inherited_child () INHERITS (inherited)",
    ])
}

fn range_partitions() -> Engine {
    setup(&[
        "CREATE TABLE part (id int, v int) PARTITION BY RANGE (id)",
        "CREATE TABLE hi PARTITION OF part FOR VALUES FROM (10) TO (20)",
        "CREATE TABLE lo PARTITION OF part FOR VALUES FROM (0) TO (10)",
    ])
}

fn rows(e: &mut Engine, sql: &str) -> Vec<Vec<Value<'static>>> {
    let QueryResult::Rows { rows, .. } =
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"))
    else {
        panic!("expected rows for {sql}");
    };
    rows.into_iter().map(|row| row.values).collect()
}

fn lines(e: &mut Engine, options: &str, sql: &str) -> Vec<String> {
    rows(e, &format!("EXPLAIN ({options}) {sql}"))
        .into_iter()
        .map(|row| match row.as_slice() {
            [Value::Text(s)] => s.to_string(),
            _ => panic!("expected one text column for {sql}, got {row:?}"),
        })
        .collect()
}

fn object(value: &JsonValue) -> &[(String, JsonValue)] {
    let JsonValue::Object(fields) = value else {
        panic!("expected object, got {value:?}");
    };
    fields
}

fn array(value: &JsonValue) -> &[JsonValue] {
    let JsonValue::Array(items) = value else {
        panic!("expected array, got {value:?}");
    };
    items
}

fn field<'a>(node: &'a JsonValue, key: &str) -> Option<&'a JsonValue> {
    object(node)
        .iter()
        .find_map(|(k, v)| (k == key).then_some(v))
}

fn property<'a>(node: &'a JsonValue, key: &str) -> &'a JsonValue {
    field(node, key).unwrap_or_else(|| panic!("missing {key} in {node:?}"))
}

fn string(s: &str) -> JsonValue {
    JsonValue::String(s.to_owned())
}

fn json_plan(e: &mut Engine, options: &str, sql: &str) -> JsonValue {
    let output = lines(e, &format!("{options}, FORMAT JSON"), sql);
    let [doc] = output.as_slice() else {
        panic!("expected one JSON plan row for {sql}, got {output:?}");
    };
    let parsed = json::parse(doc).unwrap();
    let [entry] = array(&parsed) else {
        panic!("expected one plan entry, got {parsed:?}");
    };
    property(entry, "Plan").clone()
}

fn plans(node: &JsonValue) -> &[JsonValue] {
    array(property(node, "Plans"))
}

fn merge_join(root: &JsonValue) -> &JsonValue {
    assert_eq!(property(root, "Node Type"), &string("ModifyTable"));
    assert_eq!(property(root, "Operation"), &string("Merge"));
    let [join] = plans(root) else {
        panic!("expected one join under the MERGE root, got {root:?}");
    };
    join
}

fn target_scan<'a>(root: &'a JsonValue, expected_join: &str) -> &'a JsonValue {
    let join = merge_join(root);
    assert_eq!(property(join, "Node Type"), &string(expected_join));
    // Materialized CTEs, if present, precede the two join inputs.
    let [.., _, right] = plans(join) else {
        panic!("expected the join inputs, got {join:?}");
    };
    if expected_join == "Hash Join" {
        assert_eq!(property(right, "Node Type"), &string("Hash"));
        let [scan] = plans(right) else {
            panic!("expected one input to Hash, got {right:?}");
        };
        scan
    } else {
        right
    }
}

fn assert_members(root: &JsonValue, expected: &[(&str, &str)]) {
    let want = JsonValue::Array(
        expected
            .iter()
            .map(|&(name, alias)| {
                JsonValue::Object(vec![
                    ("Relation Name".to_owned(), string(name)),
                    ("Alias".to_owned(), string(alias)),
                ])
            })
            .collect(),
    );
    assert_eq!(field(root, "Target Tables"), Some(&want), "{root:?}");
}

fn assert_scan(scan: &JsonValue, (relation, alias): (&str, &str)) {
    assert_eq!(property(scan, "Node Type"), &string("Seq Scan"));
    assert_eq!(property(scan, "Relation Name"), &string(relation));
    assert_eq!(property(scan, "Alias"), &string(alias));
}

fn assert_append(scan: &JsonValue, expected: &[(&str, &str)]) {
    assert_eq!(property(scan, "Node Type"), &string("Append"));
    assert_eq!(plans(scan).len(), expected.len());
    for (scan, &member) in plans(scan).iter().zip(expected) {
        assert_scan(scan, member);
        assert_eq!(property(scan, "Parent Relationship"), &string("Member"));
    }
}

fn assert_text_members(output: &[String], expected: &[&str]) {
    let members: Vec<_> = output
        .iter()
        .skip(1)
        .take_while(|line| line.starts_with("  Merge on "))
        .map(String::as_str)
        .collect();
    assert_eq!(members, expected, "{output:?}");
}

#[test]
fn inherited_targets_json() {
    let mut e = inherited();
    let mut root = json_plan(&mut e, "COSTS OFF", INHERITED);
    let expected = [("inherited", "t_1"), ("inherited_child", "t_2")];
    assert_members(&root, &expected);
    assert_append(target_scan(&root, "Hash Join"), &expected);
    assert_eq!(
        property(merge_join(&root), "Hash Cond"),
        &string("(s.id = t.id)")
    );
    let JsonValue::Object(fields) = &mut root else {
        panic!("expected a plan object");
    };
    fields.retain(|(key, _)| key != "Target Tables");
    assert_eq!(root, json_plan(&mut e, "COSTS OFF, VERBOSE", INHERITED));
}

#[test]
fn inherited_targets_text() {
    let output = lines(&mut inherited(), "COSTS OFF", INHERITED);
    assert_text_members(&output, INHERITED_MEMBERS);
    assert_eq!(output[0], INHERITED_TEXT[0]);
    assert_eq!(output[3..], INHERITED_TEXT[1..]);
}

#[test]
fn range_targets_json() {
    let root = json_plan(&mut range_partitions(), "COSTS OFF", PARTITIONED);
    let expected = [("lo", "t_1"), ("hi", "t_2")];
    assert_members(&root, &expected);
    assert_append(target_scan(&root, "Hash Join"), &expected);
    assert_eq!(
        property(merge_join(&root), "Hash Cond"),
        &string("(s.id = t.id)")
    );
}

#[test]
fn range_targets_text() {
    let output = lines(&mut range_partitions(), "COSTS OFF", PARTITIONED);
    assert_text_members(&output, &["  Merge on lo t_1", "  Merge on hi t_2"]);
}

#[test]
fn recursive_partition_targets_are_leaves() {
    let mut e = range_partitions();
    for sql in [
        "CREATE TABLE mid PARTITION OF part FOR VALUES FROM (20) TO (40) PARTITION BY RANGE (id)",
        "CREATE TABLE mid_hi PARTITION OF mid FOR VALUES FROM (30) TO (40)",
        "CREATE TABLE mid_lo PARTITION OF mid FOR VALUES FROM (20) TO (30)",
    ] {
        e.execute(sql).unwrap();
    }
    let root = json_plan(&mut e, "COSTS OFF", PARTITIONED);
    let expected = [
        ("lo", "t_1"),
        ("hi", "t_2"),
        ("mid_lo", "t_3"),
        ("mid_hi", "t_4"),
    ];
    assert_members(&root, &expected);
    assert_append(target_scan(&root, "Hash Join"), &expected);
}

#[test]
fn inherited_targets_list_a_shared_descendant_once() {
    let mut e = inherited();
    e.execute("CREATE TABLE other_child () INHERITS (inherited)")
        .unwrap();
    e.execute("CREATE TABLE grandchild () INHERITS (inherited_child, other_child)")
        .unwrap();
    let root = json_plan(&mut e, "COSTS OFF", INHERITED);
    let expected = [
        ("inherited", "t_1"),
        ("inherited_child", "t_2"),
        ("other_child", "t_3"),
        ("grandchild", "t_4"),
    ];
    assert_members(&root, &expected);
    assert_append(target_scan(&root, "Hash Join"), &expected);
}

fn one_leaf() -> Engine {
    setup(&[
        "CREATE TABLE part (id int, v int) PARTITION BY RANGE (id)",
        "CREATE TABLE leaf PARTITION OF part FOR VALUES FROM (0) TO (10)",
    ])
}

#[test]
fn single_leaf_target_json_uses_the_scan_alias() {
    let mut e = one_leaf();
    let expected = [("leaf", "t")];
    for (sql, join, property_name, condition) in [
        (
            PARTITIONED.to_owned(),
            "Hash Join",
            "Hash Cond",
            "(s.id = t.id)",
        ),
        (
            format!("MERGE INTO part t USING source s ON t.id > s.id {INSERT}"),
            "Nested Loop",
            "Join Filter",
            "(t.id > s.id)",
        ),
    ] {
        let root = json_plan(&mut e, "COSTS OFF", &sql);
        assert_members(&root, &expected);
        assert_scan(target_scan(&root, join), expected[0]);
        assert_eq!(
            property(merge_join(&root), property_name),
            &string(condition)
        );
    }
}

#[test]
fn single_leaf_target_text_uses_the_scan_alias() {
    let mut e = one_leaf();
    let output = lines(&mut e, "COSTS OFF", PARTITIONED);
    assert_text_members(&output, &["  Merge on leaf t"]);
    assert_eq!(
        output,
        [
            "Merge on part t",
            "  Merge on leaf t",
            "  ->  Hash Left Join",
            "        Hash Cond: (s.id = t.id)",
            "        ->  Seq Scan on source s",
            "        ->  Hash",
            "              ->  Seq Scan on leaf t",
        ]
    );
    let sql = format!("MERGE INTO part AS leaf USING source s ON leaf.id = s.id {INSERT}");
    assert_text_members(&lines(&mut e, "COSTS OFF", &sql), &["  Merge on leaf"]);
}

#[test]
fn nested_loop_lists_its_right_input_members() {
    let sql = format!("MERGE INTO part t USING source s ON t.id > s.id {INSERT}");
    let mut e = range_partitions();
    let root = json_plan(&mut e, "COSTS OFF", &sql);
    let expected = [("lo", "t_1"), ("hi", "t_2")];
    assert_members(&root, &expected);
    assert_append(target_scan(&root, "Nested Loop"), &expected);
    assert_eq!(
        property(merge_join(&root), "Join Filter"),
        &string("(t.id > s.id)")
    );
    assert_text_members(
        &lines(&mut e, "COSTS OFF", &sql),
        &["  Merge on lo t_1", "  Merge on hi t_2"],
    );
}

#[test]
fn plain_and_empty_targets_omit_target_tables() {
    let mut e = setup(&[
        "CREATE TABLE plain (id int, v int)",
        "CREATE TABLE part (id int, v int) PARTITION BY RANGE (id)",
        "CREATE TABLE source_child () INHERITS (source)",
    ]);
    for target in ["plain", "part"] {
        let sql = format!("MERGE INTO {target} t USING source s ON t.id = s.id {INSERT}");
        let root = json_plan(&mut e, "COSTS OFF", &sql);
        assert_eq!(field(&root, "Target Tables"), None);
        let inputs = plans(merge_join(&root));
        assert_append(&inputs[0], &[("source", "s_1"), ("source_child", "s_2")]);
        let output = lines(&mut e, "COSTS OFF", &sql);
        assert_text_members(&output, &[]);
        if target == "plain" {
            assert_scan(target_scan(&root, "Nested Loop"), ("plain", "t"));
        } else {
            let right = target_scan(&root, "Hash Join");
            assert_eq!(property(right, "Node Type"), &string("Result"));
            assert_eq!(property(right, "One-Time Filter"), &string("false"));
        }
    }
}

#[test]
fn only_the_target_is_listed_when_both_sides_expand() {
    let mut e = inherited();
    e.execute("CREATE TABLE source_child () INHERITS (source)")
        .unwrap();
    let root = json_plan(&mut e, "COSTS OFF", INHERITED);
    let expected = [("inherited", "t_1"), ("inherited_child", "t_2")];
    assert_members(&root, &expected);
    assert_append(target_scan(&root, "Hash Join"), &expected);
    let source = &plans(merge_join(&root))[0];
    assert_append(source, &[("source", "s_1"), ("source_child", "s_2")]);
    assert_eq!(field(source, "Target Tables"), None);
}

#[test]
fn derived_cte_and_empty_sources_keep_the_real_target_scans() {
    let mut e = inherited();
    for (cte, source) in [
        ("", "(SELECT * FROM source) s"),
        ("", "(SELECT * FROM source WHERE false) s"),
        ("WITH feed AS (SELECT * FROM source) ", "feed s"),
    ] {
        let sql = format!("{cte}MERGE INTO inherited t USING {source} ON t.id = s.id {INSERT}");
        let root = json_plan(&mut e, "COSTS OFF", &sql);
        let expected = [("inherited", "t_1"), ("inherited_child", "t_2")];
        assert_members(&root, &expected);
        assert_append(target_scan(&root, "Hash Join"), &expected);
    }
}

#[test]
fn target_names_and_aliases_follow_the_scan_display_rules() {
    let mut e = setup(&[
        "CREATE TABLE part (id int, v int) PARTITION BY RANGE (id)",
        r#"CREATE TABLE "leaf ""quoted\name" PARTITION OF part FOR VALUES FROM (0) TO (10)"#,
    ]);
    let sql = format!("MERGE INTO part USING source s ON part.id = s.id {INSERT}");
    let root = json_plan(&mut e, "COSTS OFF", &sql);
    let relation = "leaf \"quoted\\name";
    assert_members(&root, &[(relation, "part")]);
    let scan = target_scan(&root, "Hash Join");
    assert_eq!(property(scan, "Alias"), &string("part"));
    // The old JSON scan field takes the first word of its title.
    assert_eq!(property(scan, "Relation Name"), &string("leaf"));
    let line = format!("  Merge on {relation} part");
    assert_text_members(&lines(&mut e, "COSTS OFF", &sql), &[line.as_str()]);

    let sql = r#"MERGE INTO part AS "long target alias with ""quote\name"
                USING source s ON true WHEN MATCHED THEN DELETE"#;
    let root = json_plan(&mut e, "COSTS OFF", sql);
    let alias = "long target alias with \"quote\\name";
    assert_members(&root, &[(relation, alias)]);
    assert_eq!(
        property(target_scan(&root, "Nested Loop"), "Alias"),
        &string(alias)
    );
}

#[test]
fn member_aliases_do_not_rename_the_source() {
    let mut e = inherited();
    let sql = "MERGE INTO inherited t USING source t_1 ON t.id = t_1.id
               WHEN MATCHED THEN UPDATE SET v = t_1.v RETURNING t.id";
    let root = json_plan(&mut e, "COSTS OFF", sql);
    let expected = [("inherited", "t_1"), ("inherited_child", "t_2")];
    assert_members(&root, &expected);
    assert_append(target_scan(&root, "Hash Join"), &expected);
    let join = merge_join(&root);
    assert_scan(&plans(join)[0], ("source", "t_1"));
    assert_eq!(property(join, "Hash Cond"), &string("(t_1.id = t.id)"));
}

#[test]
fn plan_only_targets_respect_options_and_leave_data_untouched() {
    let mut e = inherited();
    for sql in [
        "CREATE TABLE audit (n serial, id int)",
        "CREATE FUNCTION audit_merge() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN INSERT INTO audit (id) VALUES (NEW.id); RETURN NULL; END $$",
        "INSERT INTO inherited VALUES (1, 10)",
        "INSERT INTO source VALUES (2, 20)",
        "CREATE TRIGGER log_insert AFTER INSERT ON inherited
         FOR EACH ROW EXECUTE FUNCTION audit_merge()",
    ] {
        e.execute(sql).unwrap();
    }
    let state_queries = [
        "SELECT * FROM inherited",
        "SELECT * FROM source",
        "SELECT * FROM audit",
        "SELECT last_value, is_called FROM audit_n_seq",
    ];
    let before = state_queries.map(|sql| rows(&mut e, sql));
    let expected = [("inherited", "t_1"), ("inherited_child", "t_2")];
    for options in ["ANALYZE FALSE, COSTS OFF", "COSTS ON"] {
        assert_members(&json_plan(&mut e, options, INHERITED), &expected);
        let output = lines(&mut e, options, INHERITED);
        assert_text_members(&output, INHERITED_MEMBERS);
    }
    assert_eq!(before, state_queries.map(|sql| rows(&mut e, sql)));
}

#[test]
fn outside_the_display_scope_keeps_the_ordinary_plan() {
    let mut e = inherited();
    let verbose = json_plan(&mut e, "COSTS OFF, VERBOSE", INHERITED);
    assert_eq!(field(&verbose, "Target Tables"), None);
    assert_eq!(
        lines(&mut e, "COSTS OFF, VERBOSE", INHERITED),
        INHERITED_TEXT
    );
    for options in ["FORMAT XML", "FORMAT YAML"] {
        let output = lines(&mut e, options, INHERITED);
        let [doc] = output.as_slice() else {
            panic!("expected one plan row, got {output:?}");
        };
        assert!(doc.contains("inherited_child"), "{doc}");
        assert!(
            !doc.contains("Target Tables") && !doc.contains("Target-Tables"),
            "{doc}"
        );
    }
    for sql in [
        "SELECT * FROM inherited",
        "DELETE FROM inherited WHERE id = 1",
    ] {
        assert_eq!(
            field(&json_plan(&mut e, "COSTS OFF", sql), "Target Tables"),
            None
        );
        assert_text_members(&lines(&mut e, "COSTS OFF", sql), &[]);
    }
    let analyze = "ANALYZE, COSTS OFF, TIMING OFF, SUMMARY OFF";
    assert_eq!(
        field(&json_plan(&mut e, analyze, INHERITED), "Target Tables"),
        None
    );
    assert_text_members(&lines(&mut e, analyze, INHERITED), &[]);
    e.set_mysql_dialect(true);
    assert_eq!(json_plan(&mut e, "COSTS OFF", INHERITED), verbose);
    assert_eq!(lines(&mut e, "COSTS OFF", INHERITED), INHERITED_TEXT);
}
