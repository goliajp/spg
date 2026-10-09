//! A partition partitioned in turn renders its `PARTITION BY` after its
//! bounds, so the rendering parses back to the same statement.

use spg_sql::parser::parse_statement;

#[test]
fn a_sub_partitioned_partition_renders_whole() {
    for sql in [
        "CREATE TABLE q2 PARTITION OF q FOR VALUES IN (2) PARTITION BY RANGE (d)",
        "CREATE TABLE q2 PARTITION OF q DEFAULT PARTITION BY LIST (k)",
        "CREATE TABLE q2 PARTITION OF q FOR VALUES FROM (1) TO (5)",
    ] {
        let parsed = parse_statement(sql).unwrap();
        let shown = parsed.to_string();
        assert_eq!(parse_statement(&shown).unwrap(), parsed, "{shown}");
        assert_eq!(
            shown.contains("PARTITION BY"),
            sql.contains("PARTITION BY"),
            "{shown}"
        );
    }
}
