//! The index-shaped objects `pg_class` and `pg_index` list, and the OID each takes.

use super::*;
use spg_storage::OidClass;

/// v7.39.13 — every object that gets an index OID, enumerated ONCE.
///
/// Five places walked `t.indices()` from `OID_INDEX_BASE` and had to agree on the order, and one of
/// them says so in a comment: "Index oids follow the SAME sequence synth_pg_index_raw uses". They
/// agreed on what they enumerated and were all wrong about the same thing.
///
/// SPG builds a SINGLE-column index for a composite constraint added by `ALTER TABLE` — the form
/// `pg_dump` emits — while the constraint records every column. `pg_index` therefore guessed which
/// constraint an index backed by PREFIX-matching its columns, and reported the guess. Measured
/// against PG 18.6, reported by sentori:
///
/// ```text
///                                 PG 18.6                 SPG 7.39.12
///   PK(a,b), then INDEX ix(a)   ix f/f/1, pkey t/t/2   BOTH t/t/1
///   INDEX ix(a), then PK(a,b)   ix f/f/1, pkey t/t/2   ix only
///   is ix actually unique?      no                     says yes
/// ```
///
/// The third line is the dangerous one: an index that is not unique, reporting that it is. A
/// migration guard that asserts uniqueness before relying on it gets a yes and is wrong — the
/// opposite direction from the defect 7.39.11 fixed, which was a real key reporting NOT unique and
/// merely raised a false alarm.
///
/// So nothing prefix-matches any more. A storage index reports its own columns and its own
/// uniqueness, and each uniqueness constraint gets the row PostgreSQL gives it: its own columns,
/// unique, primary when it says so. A storage index whose columns EXACTLY equal a constraint's is
/// that constraint's index and carries its flags, which is how an inline `PRIMARY KEY (a, b)` stays
/// one row.
pub(crate) struct CatalogIndex {
    pub oid: i64,
    /// 9.0.0 (C9) — the table's stored KEY, so a lookup finds it
    /// whichever schema it is in. A surface that DISPLAYS it asks
    /// `Catalog::listed_name` / `listed_schema` for the two halves.
    pub table: alloc::string::String,
    pub name: alloc::string::String,
    /// The name the OID registry and the size estimates key it under: the
    /// stored index's own, which a constraint's index shows under another.
    pub key_name: alloc::string::String,
    /// 0-based column positions on the parent table.
    pub columns: Vec<usize>,
    pub included: Vec<usize>,
    pub is_unique: bool,
    pub is_primary: bool,
    /// The access method's OID, already resolved — `IndexKind` carries
    /// the index's data, and a synthesised row has none to carry.
    pub am_oid: i64,
    pub partial_predicate: Option<alloc::string::String>,
    pub expression: Option<alloc::string::String>,
    pub nulls_not_distinct: bool,
    /// `false` for the row a constraint gets when no storage index has
    /// exactly its columns — it exists in PostgreSQL and not in SPG's
    /// storage, and the difference matters to anything that asks the
    /// index for statistics.
    pub is_storage: bool,
    /// 8.0.3 — the position, in its table's uniqueness constraints, of the
    /// constraint this index backs. `pg_constraint.conindid` reads it; it
    /// was 0, and `pg_dump` joins on that column to tell a constraint's
    /// index from a bare one — so every primary key and UNIQUE constraint
    /// dumped as `CREATE UNIQUE INDEX`, and restored as one.
    pub backs_constraint: Option<usize>,
    /// 9.0.0 — `ON ONLY`: this index is a partitioned parent's
    /// DECLARATION, which PostgreSQL carries as a relation of its own
    /// and `pg_dump` writes as `CREATE INDEX … ON ONLY …`. SPG kept it
    /// as a template string and listed nothing, so a dump emitted only
    /// the partitions' indexes and a partition created after the
    /// restore inherited none.
    pub only: bool,
    /// 9.0.0 — each key part's expression text, aligned with `columns`;
    /// `None` where the part is the column itself. `indkey` is 0 for an
    /// expression part and `indexprs` lists them all.
    pub part_expressions: Vec<Option<alloc::string::String>>,
    /// 9.0.0 — each key part's `DESC` / `NULLS FIRST`, aligned with
    /// `columns`, for `indoption`.
    pub part_orders: Vec<spg_storage::KeyOrder>,
    /// 9.0.0 — the operator class each key part was declared with,
    /// aligned with `columns`; `None` where the index named none and
    /// PostgreSQL picks the type's default. `indclass` reads it.
    pub part_opclasses: Vec<Option<alloc::string::String>>,
    /// Each key part's own `COLLATE`, aligned with `columns`, for `indcollation`.
    pub part_collations: Vec<Option<alloc::string::String>>,
}

/// `pg_index.indcollation` for key part `i` of type `ty`: the collation the
/// key names, else its column's, else its type's; 0 for a type that has none.
pub(super) fn part_collation_oid(
    cat: &Catalog,
    ci: &CatalogIndex,
    i: usize,
    ty: Option<spg_storage::DataType>,
) -> u32 {
    let Some(ty) = ty.filter(|t| {
        matches!(
            t,
            DataType::Text | DataType::Varchar(_) | DataType::Char(_) | DataType::Name
        )
    }) else {
        return 0;
    };
    let named = ci.part_collations.get(i).and_then(Option::as_deref);
    let column = || {
        let expression = ci.part_expressions.get(i).is_some_and(Option::is_some);
        let col = cat
            .get(&ci.table)?
            .schema()
            .columns
            .get(*ci.columns.get(i)?)?;
        (!expression).then(|| attr_collation(cat, col))
    };
    let oid = match named {
        Some(n) => pg_attr_collation_named(ty, Some(n)),
        None => column().unwrap_or(100),
    };
    u32::try_from(oid).unwrap_or(0)
}

/// PostgreSQL's own name for a constraint's index.
fn constraint_index_name(
    table: &str,
    uc: &spg_storage::UniquenessConstraint,
    cols: &[String],
) -> alloc::string::String {
    // PostgreSQL names a constraint's index after the constraint when
    // one was named, and generates the rest.
    if let Some(n) = &uc.name {
        return n.clone();
    }
    if uc.is_primary_key {
        return alloc::format!("{table}_pkey");
    }
    let mut n = alloc::string::String::from(table);
    for c in cols {
        n.push('_');
        n.push_str(c);
    }
    n.push_str("_key");
    n
}

pub(crate) fn catalog_indexes(cat: &spg_storage::Catalog) -> Vec<CatalogIndex> {
    enumerate_indexes(
        cat,
        cat.visible_relation_keys(),
        &mut |class, table, name| {
            let key = index_key(cat, table, name);
            i64::from(
                cat.oid_of(class, &key)
                    .expect("every index is given an OID by the statement that makes it"),
            )
        },
    )
}

/// The index-shaped objects of the table keyed `key`, without their OIDs.
pub(crate) fn table_indexes(cat: &spg_storage::Catalog, key: &str) -> Vec<CatalogIndex> {
    enumerate_indexes(cat, alloc::vec![key.into()], &mut |_, _, _| 0)
}

/// Every index-shaped object of every table (all databases, all sessions'
/// temporary tables), as the registry keys them, and whether each belongs
/// to a temporary table: what [`sync_index_oids`] makes the registry hold.
pub(crate) fn index_identities(cat: &spg_storage::Catalog) -> Vec<(OidClass, String, bool)> {
    let mut out = Vec::new();
    enumerate_indexes(cat, cat.table_names(), &mut |class, table, name| {
        let temporary =
            spg_sql::namespace::bare_of(table).starts_with(spg_storage::Catalog::TEMP_NAME_MARKER);
        out.push((class, index_key(cat, table, name), temporary));
        0
    });
    out
}

/// Each table's index-shaped objects that carry a size estimate, by the
/// name the registry keys them under — all but partitioned parents'
/// declarations, which PostgreSQL never measures.
pub(crate) fn estimated_index_names(
    cat: &spg_storage::Catalog,
) -> alloc::collections::BTreeMap<String, Vec<String>> {
    let mut out: alloc::collections::BTreeMap<String, Vec<String>> =
        alloc::collections::BTreeMap::new();
    enumerate_indexes(cat, cat.table_names(), &mut |class, table, name| {
        if class != OidClass::IndexDecl {
            out.entry(table.into()).or_default().push(name.into());
        }
        0
    });
    out
}

/// The numbers an image from before 108 gave its indexes: from 100,001 in
/// the order the tables are listed, each table's stored indexes, then the
/// constraints no stored index covers, then its `ON ONLY` declarations.
pub(crate) fn number_legacy_indexes(cat: &spg_storage::Catalog) -> Vec<((OidClass, String), u32)> {
    let mut next: u32 = 100_000;
    let mut out = Vec::new();
    enumerate_indexes(
        cat,
        cat.visible_relation_keys(),
        &mut |class, table, name| {
            next += 1;
            out.push(((class, index_key(cat, table, name)), next));
            i64::from(next)
        },
    );
    out
}

fn index_key(cat: &spg_storage::Catalog, table: &str, name: &str) -> String {
    let table = cat
        .oid_of(OidClass::Table, table)
        .expect("every table is given an OID when created");
    alloc::format!("{table}/{name}")
}

fn enumerate_indexes(
    cat: &spg_storage::Catalog,
    tables: Vec<String>,
    number: &mut dyn FnMut(OidClass, &str, &str) -> i64,
) -> Vec<CatalogIndex> {
    let mut out: Vec<CatalogIndex> = Vec::new();
    for tname in tables {
        // 9.0.0 (C9) — the loop walks KEYS; `tname` is the name a client reads and `nsp` the schema
        // column it belongs in, while every catalog lookup below goes on `key`.
        let key = tname;
        let nsp = alloc::string::String::from(cat.listed_schema(&key));
        let Some(tname) = cat.listed_name(&key).map(alloc::string::String::from) else {
            continue;
        };
        let Some(t) = cat.get_by_key(&key) else {
            continue;
        };
        let ucs = &t.schema().uniqueness_constraints;
        let col_names: Vec<alloc::string::String> =
            t.schema().columns.iter().map(|c| c.name.clone()).collect();
        let mut claimed: Vec<bool> = alloc::vec![false; ucs.len()];
        for idx in t.indices() {
            // v7.39.13 — SPG's own probe index for a constraint's non-leading columns is not an
            // index anyone declared, and PostgreSQL has no equivalent to show. Skipped because
            // storage RECORDS that SPG built it — the fact the two versions before this one tried
            // to infer from a name and then from a column prefix.
            if idx.constraint_internal {
                continue;
            }
            let oid = number(OidClass::Index, &key, &idx.name);
            let columns: Vec<usize> = core::iter::once(idx.column_position)
                .chain(idx.extra_column_positions.iter().copied())
                .collect();
            // v7.39.13 — the index says whether it is a constraint's,
            // and only then are the columns matched to find WHICH.
            //
            // Matching on columns alone — by prefix in 7.39.12, by equality in the first cut of
            // this — renamed `CREATE INDEX idx_d_a ON d (a)` to the name of the `UNIQUE (a)` beside
            // it, and reported an expression index on `(a + 1)` as the primary key, because its
            // stored column position is the key's.
            let exact = if idx.constraint_backing {
                ucs.iter().position(|uc| uc.columns == columns)
            } else {
                None
            };
            if let Some(i) = exact {
                claimed[i] = true;
            }
            let uc = exact.map(|i| &ucs[i]);
            // A constraint's index carries PostgreSQL's name for it. SPG generates `t_a_pkey_0_0`
            // for an inline composite key; PostgreSQL calls that index `t_pkey`, and a schema
            // reader matching names against `pg_constraint` finds nothing under the other spelling.
            let name = uc.map_or_else(
                || idx.name.clone(),
                |u| {
                    let cols: Vec<alloc::string::String> = u
                        .columns
                        .iter()
                        .filter_map(|p| col_names.get(*p).cloned())
                        .collect();
                    constraint_index_name(&tname, u, &cols)
                },
            );
            out.push(CatalogIndex {
                oid,
                table: key.clone(),
                name,
                key_name: idx.name.clone(),
                columns,
                // a constraint's index carries the constraint's INCLUDE columns
                included: match uc {
                    Some(u) if idx.included_columns.is_empty() => u.included.clone(),
                    _ => idx.included_columns.clone(),
                },
                is_unique: idx.is_unique || uc.is_some(),
                is_primary: uc.is_some_and(|u| u.is_primary_key),
                am_oid: am_oid_of_index(idx),
                partial_predicate: idx.partial_predicate.clone(),
                expression: idx.expression.clone(),
                // a constraint's index takes its NULLS treatment from the constraint
                nulls_not_distinct: idx.nulls_not_distinct
                    || uc.is_some_and(|u| u.nulls_not_distinct),
                is_storage: true,
                only: false,
                backs_constraint: exact,
                part_expressions: (0..=idx.extra_column_positions.len())
                    .map(|i| idx.part_expression(i).map(alloc::string::String::from))
                    .collect(),
                part_orders: core::iter::once(spg_storage::KeyOrder {
                    descending: idx.descending,
                    nulls_first: idx.nulls_first,
                })
                .chain(
                    (0..idx.extra_column_positions.len())
                        .map(|i| idx.extra_orders.get(i).copied().unwrap_or_default()),
                )
                .collect(),
                part_opclasses: {
                    let declared = cat.index_opclasses(&idx.name);
                    (0..=idx.extra_column_positions.len())
                        .map(|i| declared.get(i).cloned().flatten())
                        .collect()
                },
                part_collations: core::iter::once(idx.collation.clone())
                    .chain(
                        (0..idx.extra_column_positions.len())
                            .map(|i| idx.extra_collations.get(i).cloned().flatten()),
                    )
                    .collect(),
            });
        }
        // The constraints no storage index covers exactly. PostgreSQL
        // has an index for every one of them; SPG enforces them without
        // one, and a catalog that omits them tells a schema reader the
        // table has no primary key.
        for (i, uc) in ucs.iter().enumerate() {
            if claimed[i] {
                continue;
            }
            let cols: Vec<alloc::string::String> = uc
                .columns
                .iter()
                .filter_map(|p| col_names.get(*p).cloned())
                .collect();
            let name = constraint_index_name(&tname, uc, &cols);
            let oid = number(OidClass::ConstraintIndex, &key, &name);
            out.push(CatalogIndex {
                oid,
                table: key.clone(),
                key_name: name.clone(),
                name,
                columns: uc.columns.clone(),
                included: uc.included.clone(),
                is_unique: true,
                is_primary: uc.is_primary_key,
                am_oid: 403, // btree — what PostgreSQL builds for a key
                partial_predicate: None,
                expression: None,
                nulls_not_distinct: uc.nulls_not_distinct,
                is_storage: false,
                only: false,
                backs_constraint: Some(i),
                part_expressions: alloc::vec![None; uc.columns.len()],
                part_orders: alloc::vec![spg_storage::KeyOrder::default(); uc.columns.len()],
                part_opclasses: alloc::vec![None; uc.columns.len()],
                part_collations: alloc::vec![None; uc.columns.len()],
            });
        }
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
        }) = t.schema().partitioned_as()
        {
            for src in index_template_sources {
                let Ok(spg_sql::ast::Statement::CreateIndex(ci)) =
                    spg_sql::parser::parse_statement(src)
                else {
                    continue;
                };
                let positions: Vec<usize> = core::iter::once(&ci.column)
                    .chain(ci.extra_columns.iter())
                    .filter_map(|c| t.schema().column_position(c))
                    .collect();
                if positions.len() != 1 + ci.extra_columns.len() {
                    continue;
                }
                let oid = number(OidClass::IndexDecl, &key, &ci.name);
                out.push(CatalogIndex {
                    oid,
                    table: key.clone(),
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
    out
}
