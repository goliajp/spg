//! Index declarations a partitioned parent passes on to its children.

use super::{CatalogIndex, OidClass, Vec};

pub(super) fn append_indexes(
    schema: &spg_storage::TableSchema,
    key: &str,
    number: &mut dyn FnMut(OidClass, &str, &str) -> i64,
    out: &mut Vec<CatalogIndex>,
) {
    // 9.0.0 — a partitioned parent's index DECLARATION. SPG keeps it
    // as a `CREATE INDEX` template that every partition replays, and
    // listed nothing here: `pg_indexes` had no row for it, so
    // `pg_dump` (which reads `indexdef` from this view) emitted the
    // partitions' indexes alone and a partition created after the
    // restore inherited none. PostgreSQL 18.6 carries the parent's
    // index as a relation of its own and writes it `ON ONLY`.
    if let Some(spg_storage::PartitionRole::Parent {
        index_template_sources,
        ..
    }) = schema.partitioned_as()
    {
        for src in index_template_sources {
            let Ok(spg_sql::ast::Statement::CreateIndex(ci)) =
                spg_sql::parser::parse_stored_statement(src)
            else {
                continue;
            };
            let positions: Vec<usize> = core::iter::once(&ci.column)
                .chain(ci.extra_columns.iter())
                .filter_map(|c| schema.column_position(c))
                .collect();
            if positions.len() != 1 + ci.extra_columns.len() {
                continue;
            }
            let oid = number(OidClass::IndexDecl, key, &ci.name);
            out.push(CatalogIndex {
                oid,
                table: key.into(),
                name: ci.name.clone(),
                key_name: ci.name.clone(),
                part_expressions: alloc::vec![None; positions.len()],
                part_orders: alloc::vec![
                    spg_storage::KeyOrder::default();
                    positions.len()
                ],
                part_opclasses: alloc::vec![None; positions.len()],
                part_collations: core::iter::once(ci.key_collation.clone())
                    .chain(ci.extra_collations.iter().cloned())
                    .collect(),
                columns: positions,
                included: Vec::new(),
                is_unique: ci.is_unique,
                is_primary: false,
                is_exclusion: false,
                is_immediate: true,
                am_oid: match ci.method {
                    spg_sql::ast::IndexMethod::Brin => 3580,
                    _ => 403,
                },
                partial_predicate: None,
                expression: None,
                nulls_not_distinct: ci.nulls_not_distinct,
                is_storage: false,
                backs_constraint: None,
                only: true,
            });
        }
    }
}
