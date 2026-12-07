use spg_sql::ast::{CreateSchemaElement, Statement};
use spg_sql::parser::parse_statement;

#[test]
fn inherits_display_keeps_ordered_parent_names() {
    let sql = r#"CREATE TABLE leaf () INHERITS (parent, public.root, "Mixed.Schema"."P""arent")"#;
    let statement = parse_statement(sql).unwrap();
    let rendered = statement.to_string();
    assert_eq!(rendered, sql);
    assert_eq!(parse_statement(&rendered).unwrap(), statement);
}

#[test]
fn inherits_display_keeps_parents_inside_create_schema() {
    let sql = concat!(
        r#"CREATE SCHEMA "Tree.Schema" CREATE TABLE "Root" (id INT) "#,
        r#"CREATE TABLE "Leaf" () INHERITS ("Tree.Schema"."Root") "#,
        r#"CREATE TABLE twig () INHERITS ("Leaf")"#,
    );
    let statement = parse_statement(sql).unwrap();
    let rendered = statement.to_string();
    assert_eq!(rendered, sql);
    let parsed_again = parse_statement(&rendered).unwrap();
    assert_eq!(parsed_again, statement);

    let Statement::CreateSchema(schema) = parsed_again else {
        panic!("expected a schema declaration");
    };
    let [
        CreateSchemaElement::Table(root),
        CreateSchemaElement::Table(leaf),
        CreateSchemaElement::Table(twig),
    ] = schema.elements.as_slice()
    else {
        panic!("expected three table declarations");
    };
    assert!(root.inherits.is_empty());
    assert_eq!(leaf.inherits, ["Tree.Schema\0Root"]);
    assert_eq!(twig.inherits, ["Leaf"]);
}
