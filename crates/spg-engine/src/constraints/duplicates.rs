//! The key two rows share when a unique index or constraint is added over
//! rows already there. PostgreSQL 18.6 names the first repeat its scan
//! meets, as the earlier of the two rows holds it (`1.5`, not `1.50`);
//! MySQL 9.7.2 quotes the earliest row that has a twin anywhere, as stored
//! rather than folded by its collation, and names the index: `Duplicate
//! entry 'Ab' for key 't.u1'`.

use alloc::string::String;
use alloc::vec::Vec;

use hashbrown::hash_map::Entry;
use spg_storage::{Catalog, Row, Value};

use super::{Arbiter, ArbiterKey, UniqueIndexKeyer, collated_key_cell, unique_violation};
use crate::{EngineError, MysqlWarning, aggregate};

/// The position and key of the row a repeated key among `keys`, given in
/// scan order, is reported by: the earlier row of PostgreSQL's first
/// repeat, or MySQL's earliest row with a twin. Keys are equal when SQL
/// calls them equal (`5.0` and `5.00`).
fn repeated(
    keys: impl Iterator<Item = (usize, Vec<Value<'static>>)>,
    mysql: bool,
) -> Option<(usize, Vec<Value<'static>>)> {
    // each key's first row: its place in the scan, its position, its key
    type First = (usize, usize, Vec<Value<'static>>);
    let mut first: hashbrown::HashMap<String, First> = hashbrown::HashMap::new();
    let mut earliest: Option<First> = None;
    for (seq, (at, key)) in keys.enumerate() {
        match first.entry(aggregate::encode_canonical_key(&key)) {
            Entry::Vacant(v) => {
                v.insert((seq, at, key));
            }
            Entry::Occupied(e) if !mysql => return Some((e.get().1, e.get().2.clone())),
            Entry::Occupied(e) => {
                if earliest.as_ref().is_none_or(|(s, ..)| e.get().0 < *s) {
                    earliest = Some(e.get().clone());
                }
            }
        }
    }
    earliest.map(|(_, at, key)| (at, key))
}

/// MySQL's scan order: InnoDB keeps a table's rows in primary key order.
fn in_primary_key_order(
    keys: &mut [(usize, Vec<Value<'static>>)],
    schema: &spg_storage::TableSchema,
    cell: impl Fn(usize, usize) -> Value<'static>,
) {
    let Some(pk) = (schema.uniqueness_constraints.iter()).find(|u| u.is_primary_key) else {
        return;
    };
    let pk_of = |at: usize| -> Vec<Value<'static>> {
        (pk.columns.iter())
            .map(|&c| collated_key_cell(&cell(at, c), c, schema, true, None))
            .collect()
    };
    let mut ranked: Vec<_> = keys.iter().map(|(at, _)| (pk_of(*at), *at)).collect();
    ranked.sort_by(|(a, _), (b, _)| {
        let pairs = a.iter().zip(b);
        (pairs.map(|(x, y)| crate::orderby::value_cmp(x, y)))
            .find(|o| o.is_ne())
            .unwrap_or(core::cmp::Ordering::Equal)
    });
    let order: hashbrown::HashMap<usize, usize> = ranked
        .iter()
        .enumerate()
        .map(|(rank, (_, at))| (*at, rank))
        .collect();
    keys.sort_by_key(|(at, _)| order[at]);
}

/// PostgreSQL's refusal to build a unique index over a repeated key.
fn could_not_create(name: &str, columns: &[String], key: &[Value<'_>]) -> EngineError {
    let shown: Vec<String> = key.iter().map(crate::constraints::key_text).collect();
    EngineError::Unsupported(alloc::format!(
        "could not create unique index {name:?} DETAIL: Key ({})=({}) is duplicated.",
        columns.join(", "),
        shown.join(", ")
    ))
}

/// At CREATE UNIQUE INDEX, the rows the statement sees, refused when two
/// of those the predicate takes share a key. The key is the one inserts
/// enforce, so an expression index compares `lower(s)`, not `s`, as
/// PostgreSQL 18.6 does.
pub(crate) fn check_existing_unique_violation(
    idx: &spg_storage::Index,
    schema: &spg_storage::TableSchema,
    rows: &[spg_storage::Row<'static>],
    mysql: bool,
    functions: Option<&Catalog>,
) -> Result<(), EngineError> {
    let keyer = UniqueIndexKeyer::new(idx, schema, mysql)?.calling(functions);
    let mut keys = Vec::new();
    for (at, row) in rows.iter().enumerate() {
        if !keyer.participates(&row.values)? {
            continue;
        }
        let key = keyer.key_of(&row.values)?;
        // NULLS NOT DISTINCT keeps NULL keys in the check
        if idx.nulls_not_distinct || !key.iter().any(Value::is_null) {
            keys.push((at, key));
        }
    }
    if mysql {
        let cell = |at: usize, c: usize| rows[at].values.get(c).cloned().unwrap_or(Value::Null);
        in_primary_key_order(&mut keys, schema, cell);
    }
    let Some((at, key)) = repeated(keys.into_iter(), mysql) else {
        return Ok(());
    };
    if mysql {
        let stored = keyer.stored_key_of(&rows[at].values)?;
        let table = spg_sql::namespace::relname(&schema.name);
        return Err(unique_violation(
            &idx.name,
            table,
            &[],
            &stored,
            false,
            true,
        ));
    }
    Err(could_not_create(&idx.name, &keyer.key_col_names(), &key))
}

/// A key two live rows share under a uniqueness constraint being added.
pub(crate) struct DuplicateKey {
    /// The RESOLVED constraint name, as `pg_unique_conname` gives it.
    pub(crate) conname: String,
    /// The constrained column names, in constraint order.
    pub(crate) columns: Vec<String>,
    /// The shared key, collated as the enforcement path collates it.
    pub(crate) key: Vec<Value<'static>>,
    /// The key as the row MySQL quotes stores it.
    pub(crate) stored: Vec<Value<'static>>,
    primary: bool,
}

impl DuplicateKey {
    /// The refusal of table `table`'s constraint, in MySQL's words when `mysql`.
    pub(crate) fn refusal(&self, table: &str, mysql: bool) -> EngineError {
        if mysql {
            let table = spg_sql::namespace::relname(table);
            return unique_violation(&self.conname, table, &[], &self.stored, self.primary, true);
        }
        could_not_create(&self.conname, &self.columns, &self.key)
    }
}

/// The key two live rows of the table keyed `tkey` share, or `None` when they all differ. `ALTER
/// TABLE … ADD` and `ATTACH PARTITION` ask it; the COMMIT sweep asks the
/// same question and words the answer as a violation instead.
pub(crate) fn first_duplicate_key(
    catalog: &Catalog,
    tkey: &str,
    uc: &spg_storage::UniquenessConstraint,
    mysql: bool,
    live: &spg_storage::snapshot::Snapshot,
) -> Option<DuplicateKey> {
    let table = catalog.get_by_key(tkey)?;
    let schema = table.schema();
    let cell =
        |at: usize, ci: usize| (table.rows()[at].values.get(ci).cloned()).unwrap_or(Value::Null);
    let mut keys: Vec<_> = (0..table.rows().len())
        .filter(|&at| table.is_row_visible(at, live))
        .filter_map(|at| {
            let key: Vec<Value<'static>> = (uc.columns.iter())
                .map(|&ci| collated_key_cell(&cell(at, ci), ci, schema, mysql, Some(catalog)))
                .collect();
            // NULL keys pass each other unless NULLS NOT DISTINCT
            (uc.nulls_not_distinct || !key.iter().any(Value::is_null)).then_some((at, key))
        })
        .collect();
    if mysql {
        in_primary_key_order(&mut keys, schema, cell);
    }
    let (at, key) = repeated(keys.into_iter(), mysql)?;
    Some(DuplicateKey {
        conname: crate::system_catalog::pg_unique_conname(table, uc, tkey),
        columns: (uc.columns.iter())
            .map(|&ci| schema.columns[ci].name.clone())
            .collect(),
        key,
        stored: uc.columns.iter().map(|&ci| cell(at, ci)).collect(),
        primary: uc.is_primary_key,
    })
}

/// The key a refusal quotes: MySQL the inserted row's values as stored,
/// PostgreSQL the key compared.
pub(super) fn shown_key(
    columns: &[usize],
    row: &[Value<'static>],
    key: &[Value<'static>],
    mysql: bool,
) -> Vec<Value<'static>> {
    if mysql {
        (columns.iter())
            .map(|&c| row.get(c).cloned().unwrap_or(Value::Null))
            .collect()
    } else {
        key.to_vec()
    }
}

impl<'a> UniqueIndexKeyer<'a> {
    /// The keyer, evaluating its key and predicate against `functions`, so
    /// a part that calls a user function finds it.
    pub(crate) fn calling(mut self, functions: Option<&'a Catalog>) -> Self {
        if let Some(cat) = functions {
            self.ctx = self.ctx.with_catalog(cat);
        }
        self
    }
}

impl Arbiter {
    pub(crate) fn mysql_duplicate_warning(
        &self,
        table: &spg_storage::Table,
        row: &[Value<'static>],
        index: Option<&UniqueIndexKeyer<'_>>,
    ) -> Result<MysqlWarning, EngineError> {
        let schema = table.schema();
        let (name, primary, values) = match &self.key {
            ArbiterKey::Columns(cols) => {
                let constraint = (schema.uniqueness_constraints.iter())
                    .find(|uc| uc.columns == *cols && self.predicate.is_none());
                let (name, primary) = if let Some(uc) = constraint {
                    let name = uc
                        .name
                        .clone()
                        .unwrap_or_else(|| schema.columns[cols[0]].name.clone());
                    (name, uc.is_primary_key)
                } else {
                    let idx = table
                        .indices()
                        .iter()
                        .find(|idx| {
                            idx.is_unique
                                && !idx.has_expression_part()
                                && idx.partial_predicate == self.predicate
                                && super::unique_key_positions(idx) == *cols
                        })
                        .expect("column arbiter comes from a unique key");
                    (idx.name.clone(), false)
                };
                (name, primary, shown_key(cols, row, &[], true))
            }
            ArbiterKey::Index(name) => (
                name.clone(),
                false,
                index
                    .expect("index arbiter has a keyer")
                    .stored_key_of(row)?,
            ),
        };
        let EngineError::Unsupported(message) =
            unique_violation(&name, &schema.name, &[], &values, primary, true)
        else {
            unreachable!("unique_violation returns an unsupported error")
        };
        Ok(MysqlWarning {
            level: "Warning",
            code: 1062,
            message,
        })
    }
}

pub(crate) fn mysql_conflict_key(
    catalog: &Catalog,
    table: &spg_storage::Table,
    columns: &[usize],
    row: &[Value<'static>],
) -> Vec<Value<'static>> {
    columns
        .iter()
        .map(|&col| collated_key_cell(&row[col], col, table.schema(), true, Some(catalog)))
        .collect()
}

pub(crate) fn mysql_column_arbiter_hit(
    catalog: &Catalog,
    table: &spg_storage::Table,
    (columns, predicate): (&[usize], Option<&str>),
    (row, key): (&[Value<'static>], &[Value<'static>]),
    live: &spg_storage::snapshot::Snapshot,
) -> super::ArbiterHit {
    use super::ArbiterHit;

    let fold = |row: &[Value<'static>]| mysql_conflict_key(catalog, table, columns, row);
    let probe = predicate
        .is_none()
        .then(|| {
            columns.iter().find_map(|&col| {
                let column = &table.schema().columns[col];
                if !crate::collate::column_key_is_bytewise(column, true)
                    || !super::indexkeyable_type(&column.ty)
                {
                    return None;
                }
                table.indices().iter().find_map(|idx| {
                    if idx.column_position != col
                        || !matches!(idx.kind, spg_storage::IndexKind::BTree(_))
                        || idx.partial_predicate.is_some()
                        || idx.has_expression_part()
                        || !idx.extra_column_positions.is_empty()
                    {
                        return None;
                    }
                    let probe = super::unique_probe_key(table, idx, col, true, &row[col])?;
                    Some(super::probe_key_conflict(
                        table, idx, &probe, key, &fold, live,
                    ))
                })
            })
        })
        .flatten();
    let matches = |row: &Row<'static>| {
        super::same_key(&fold(&row.values), key)
            && predicate.is_none_or(|pred| {
                super::row_satisfies_index_predicate(catalog, &table.schema().name, pred, row)
            })
    };
    let hot = probe.unwrap_or_else(|| {
        crate::bump_counter!(crate::constraints::ON_CONFLICT_ROW_SCANS);
        table
            .rows()
            .iter()
            .enumerate()
            .position(|(at, row)| table.is_row_visible(at, live) && matches(row))
    });
    match hot {
        Some(at) => ArbiterHit::Hot(at),
        None if table.has_cold_rows_fast()
            && super::iter_cold_rows_of_parent(catalog, table)
                .iter()
                .any(matches) =>
        {
            ArbiterHit::Cold
        }
        None => ArbiterHit::None,
    }
}
