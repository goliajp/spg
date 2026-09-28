//! Write-time constraint enforcement split out of `lib.rs`: foreign-key
//! resolution / enforcement (resolve_foreign_key, enforce_fk_inserts,
//! plan_fk_parent_deletions / plan_fk_parent_updates, apply_fk_child_step,
//! the cascade helpers), UNIQUE / PK enforcement
//! (enforce_unique_index_inserts, enforce_uniqueness_inserts,
//! check_existing_unique_violation), CHECK constraints
//! (enforce_check_constraints), and ON CONFLICT resolution
//! (resolve_on_conflict_columns, apply_on_conflict_assignments, the
//! upsert key-lookup helpers). All free functions taking an explicit
//! catalog so callers with an active `&mut Table` borrow can use them;
//! the DML / DDL execution paths in `dml.rs` / `ddl.rs` drive them.

use alloc::boxed::Box;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_sql::ast::Expr;
use spg_storage::{Catalog, ColumnSchema, Row, StorageError, Value};

use crate::aggregate;
use crate::eval::{self, EvalError};
use crate::{Engine, EngineError, check_unsigned_range, coerce_value, value_to_literal_expr};

/// v7.38 — builds an index key string for a row, or `None` when the row is
/// absent from the index (NULL key, or a false partial predicate).
type KeyStrFn<'a> = dyn Fn(&[Value<'static>]) -> Result<Option<String>, EngineError> + 'a;

/// v7.6.1 — resolve a parser-level `ForeignKeyConstraint` (column
/// names + parent table name) into the storage-layer shape (column
/// indices + same parent table). Validates everything the engine
/// needs to know about the FK at CREATE TABLE time:
///
///   - parent table exists (catalog lookup, unless self-referencing)
///   - parent columns exist on the parent table
///   - parent column list matches the local arity (defaults to the
///     parent's primary index column when omitted)
///   - parent columns are covered by a `BTree` UNIQUE-class index
///     (SPG's stand-in for `PRIMARY KEY`/`UNIQUE`) — required so
///     the v7.6.2 INSERT path can do an O(log n) parent lookup
///   - local columns exist on the table being created
pub(crate) fn resolve_foreign_key(
    local_table_name: &str,
    local_cols: &[ColumnSchema],
    fk: spg_sql::ast::ForeignKeyConstraint,
    catalog: &Catalog,
) -> Result<spg_storage::ForeignKeyConstraint, EngineError> {
    // Resolve local columns.
    let mut local_columns = Vec::with_capacity(fk.columns.len());
    for name in &fk.columns {
        let pos = local_cols
            .iter()
            .position(|c| c.name == *name)
            .ok_or_else(|| {
                EngineError::Unsupported(alloc::format!(
                    "FOREIGN KEY references unknown local column {name:?}"
                ))
            })?;
        local_columns.push(pos);
    }
    // Self-referencing FK: parent table is the one we're creating.
    // The parent column resolution uses the local column list since
    // the catalog doesn't have this table yet.
    let is_self_ref = fk.parent_table == local_table_name;
    let (parent_cols_for_lookup, parent_table_str): (&[ColumnSchema], &str) = if is_self_ref {
        (local_cols, local_table_name)
    } else {
        let parent_table = catalog.get(&fk.parent_table).ok_or_else(|| {
            EngineError::Storage(StorageError::TableNotFound {
                name: fk.parent_table.clone(),
            })
        })?;
        (
            parent_table.schema().columns.as_slice(),
            fk.parent_table.as_str(),
        )
    };
    // Resolve parent column names → positions. If the FK omitted the
    // parent column list, fall back to the parent's primary index
    // column (single-column only — composite default is rejected
    // because there's no unambiguous "PK" in SPG's index list).
    let parent_columns: Vec<usize> = if fk.parent_columns.is_empty() {
        if fk.columns.len() != 1 {
            return Err(EngineError::Unsupported(
                "composite FOREIGN KEY without explicit parent column list is not supported \
                 — list the parent columns explicitly"
                    .into(),
            ));
        }
        // Find a single BTree index on the parent and use its column.
        let pos = pick_pk_index_column(catalog, parent_table_str, is_self_ref, local_cols)
            .ok_or_else(|| {
                EngineError::Unsupported(alloc::format!(
                    "parent table {parent_table_str:?} has no PRIMARY-key / UNIQUE BTree index \
                     to default the FOREIGN KEY against"
                ))
            })?;
        alloc::vec![pos]
    } else {
        let mut out = Vec::with_capacity(fk.parent_columns.len());
        for name in &fk.parent_columns {
            let pos = parent_cols_for_lookup
                .iter()
                .position(|c| c.name == *name)
                .ok_or_else(|| {
                    EngineError::Unsupported(alloc::format!(
                        "FOREIGN KEY references unknown parent column \
                         {name:?} on table {parent_table_str:?}"
                    ))
                })?;
            out.push(pos);
        }
        out
    };
    if parent_columns.len() != local_columns.len() {
        return Err(EngineError::Unsupported(alloc::format!(
            "FOREIGN KEY arity mismatch: {} local columns vs {} parent columns",
            local_columns.len(),
            parent_columns.len()
        )));
    }
    // For non-self-referencing FKs, verify the parent column set is
    // covered by a BTree index. SPG doesn't have a `PRIMARY KEY`
    // declaration; the convention is "the parent column for FK
    // purposes must have a BTree index" — which the user creates via
    // `CREATE INDEX ... USING btree (col)` (the default). We accept
    // any single-column BTree index that covers a parent column;
    // composite parent column lists require an index whose `column_position`
    // matches the first parent column (multi-column BTree indices
    // are not in the v7.x roadmap).
    if !is_self_ref {
        let parent_table = catalog.get(&fk.parent_table).expect("checked above");
        let primary_parent_col = parent_columns[0];
        let has_btree = parent_table
            .schema()
            .columns
            .get(primary_parent_col)
            .is_some()
            && parent_table.indices().iter().any(|idx| {
                // v7.38.1 (L12) — a composite B-tree leading on the
                // parent column covers it too (a prefix probe descends
                // on the leading component alone).
                matches!(
                    idx.kind,
                    spg_storage::IndexKind::BTree(_) | spg_storage::IndexKind::BTreeMulti(_)
                ) && idx.column_position == primary_parent_col
                    && idx.partial_predicate.is_none()
            });
        if !has_btree {
            return Err(EngineError::Unsupported(alloc::format!(
                "FOREIGN KEY parent column on {:?} is not covered by an unconditional BTree \
                 index — create one with `CREATE INDEX ... ON {} ({})` first",
                parent_table_str,
                parent_table_str,
                parent_table.schema().columns[primary_parent_col].name,
            )));
        }
    }
    let on_delete = fk_action_sql_to_storage(fk.on_delete);
    let on_update = fk_action_sql_to_storage(fk.on_update);
    let match_type = match fk.match_type {
        spg_sql::ast::MatchType::Simple => spg_storage::MatchType::Simple,
        spg_sql::ast::MatchType::Full => spg_storage::MatchType::Full,
    };
    Ok(spg_storage::ForeignKeyConstraint {
        name: fk.name,
        local_columns,
        parent_table: fk.parent_table,
        parent_columns,
        on_delete,
        on_update,
        deferrable: fk.deferrable,
        initially_deferred: fk.initially_deferred,
        match_type,
        validated: !fk.not_valid,
    })
}

/// v7.6.1 — pick a sentinel "primary key" column from the parent
/// table when the FK didn't name parent columns. Picks the first
/// single-column unconditional BTree index — that's the closest
/// thing SPG has to a PRIMARY KEY today. Self-referencing FKs use
/// `local_cols` as the column source.
fn pick_pk_index_column(
    catalog: &Catalog,
    parent_name: &str,
    is_self_ref: bool,
    local_cols: &[ColumnSchema],
) -> Option<usize> {
    if is_self_ref {
        // Self-ref FK omitted parent columns: pick column 0 by
        // convention (no catalog entry yet). Engine will widen this
        // when v7.6.7 lands; v7.6.1 only handles the explicit form.
        let _ = local_cols;
        return Some(0);
    }
    let parent = catalog.get(parent_name)?;
    parent.indices().iter().find_map(|idx| {
        if matches!(idx.kind, spg_storage::IndexKind::BTree(_))
            && idx.partial_predicate.is_none()
            && idx.included_columns.is_empty()
            && idx.expression.is_none()
        {
            Some(idx.column_position)
        } else {
            None
        }
    })
}

/// v7.9.8 / v7.9.10 — resolve the column positions that
/// identify a conflict for ON CONFLICT. Returns a Vec of
/// column positions (1 element for single-column form, N for
/// composite). When the user wrote bare `ON CONFLICT DO …`,
/// falls back to the table's first unconditional BTree index
/// (always single-column today).
/// Returns the conflict-key column positions plus whether the
/// matched constraint declares NULLS NOT DISTINCT (v7.29 — a NULL
/// in the key only rules out a conflict under the default
/// NULLS DISTINCT semantics).
/// v7.39 (round 240) — the arbiter column sets an ON CONFLICT clause
/// watches. PG's rules, probed against 18.4:
///
///   * a BARE `ON CONFLICT` (no target) arbitrates on EVERY unique
///     constraint and unique index — SPG used to pick the FIRST one, so a
///     row conflicting on any other raised a duplicate-key error straight
///     through the DO NOTHING;
///   * an EXPLICIT `(cols)` target must match a unique constraint or a
///     unique index; a column set nothing enforces is 42P10 "there is no
///     unique or exclusion constraint matching the ON CONFLICT
///     specification" — SPG accepted any column list and quietly
///     arbitrated on values nothing guarantees unique;
///   * a table with no unique anything still accepts the bare form (no
///     arbiter simply means no conflict is possible).
///
/// Each entry is (column positions, nulls_not_distinct).
/// v7.38.5 — one arbiter an `ON CONFLICT` clause watches: the key
/// columns, whether its NULLs compare equal, and the partial index's
/// predicate when it has one (rows the predicate rejects are not in
/// the index and so cannot conflict on it).
pub(crate) struct Arbiter {
    pub(crate) key: ArbiterKey,
    /// Whether NULLs in the key compare equal (`NULLS NOT DISTINCT`).
    pub(crate) nnd: bool,
    /// A partial index's predicate: rows it rejects are not in the index
    /// and so cannot conflict on it.
    pub(crate) predicate: Option<alloc::string::String>,
}

/// 9.0.0 — what an arbiter's key is made of.
pub(crate) enum ArbiterKey {
    /// A set of columns: a UNIQUE / PRIMARY KEY constraint, a unique index
    /// whose every part is a column, or a target nothing declares.
    Columns(Vec<usize>),
    /// A unique index with at least one expression part, by name. Its key
    /// is read through [`UniqueIndexKeyer`], the reader the uniqueness
    /// check itself uses.
    Index(alloc::string::String),
}

impl Arbiter {
    fn columns(cols: Vec<usize>, nnd: bool, predicate: Option<alloc::string::String>) -> Self {
        Self {
            key: ArbiterKey::Columns(cols),
            nnd,
            predicate,
        }
    }
}

/// 9.0.0 — one target element, resolved against the table.
enum InferPart {
    Column(usize),
    Expression(alloc::string::String),
}

/// 9.0.0 — does target element `elem` (resolved to `part`) name key part
/// `i` of `idx`? The part must be the same column or the same expression,
/// and a COLLATE or operator class written on the element must be the
/// index part's own (measured on PG 18.6: `(lower(email) COLLATE "C")`
/// matches no index declared without it; `(lower(email) text_ops)`
/// matches one declared without a class, `text_ops` being the default).
fn infer_part_matches(
    cat: &Catalog,
    idx: &spg_storage::Index,
    i: usize,
    part: &InferPart,
    elem: &spg_sql::ast::ConflictTargetElem,
) -> bool {
    let same_key = match (part, crate::index_def::key_parts(idx).swap_remove(i)) {
        (InferPart::Column(a), crate::index_def::KeyPart::Column(b)) => *a == b,
        (InferPart::Expression(a), crate::index_def::KeyPart::Expression(b)) => a == b,
        _ => false,
    };
    if !same_key {
        return false;
    }
    let part_collation = if i == 0 {
        idx.collation.as_deref()
    } else {
        idx.extra_collations.get(i - 1).and_then(Option::as_deref)
    };
    if let Some(c) = &elem.collation
        && !part_collation.is_some_and(|p| p.eq_ignore_ascii_case(c))
    {
        return false;
    }
    if let Some(op) = &elem.opclass {
        let declared = cat.index_opclasses(&idx.name).get(i).cloned().flatten();
        let ok = match declared {
            Some(d) => d.eq_ignore_ascii_case(op),
            None => crate::opclass::is_default(op),
        };
        if !ok {
            return false;
        }
    }
    true
}

/// The arbiters an `ON CONFLICT` clause watches.
///
///   * no target: every UNIQUE / PRIMARY KEY constraint and every unique
///     index — partial ones and, 9.0.0, expression ones included;
///   * a target: every unique constraint or unique index it INFERS, as PG
///     does — the same set of key parts in any order, with any COLLATE or
///     operator class written on an element matching the part's own, and a
///     partial index only when the clause's `WHERE` is its predicate. None
///     inferred is 42P10.
pub(crate) fn on_conflict_arbiters(
    catalog: &Catalog,
    table_name: &str,
    target: &[spg_sql::ast::ConflictTargetElem],
    index_where: Option<&spg_sql::ast::Expr>,
    constraint_columns: Option<Vec<usize>>,
) -> Result<Vec<Arbiter>, EngineError> {
    let table = catalog.get(table_name).ok_or_else(|| {
        EngineError::Storage(StorageError::TableNotFound {
            name: table_name.into(),
        })
    })?;
    let schema = table.schema();
    let unique_btree = |idx: &spg_storage::Index| {
        idx.is_unique
            && matches!(
                idx.kind,
                spg_storage::IndexKind::BTree(_) | spg_storage::IndexKind::BTreeMulti(_)
            )
    };
    // `ON CONFLICT ON CONSTRAINT <name>` — the constraint's columns, and
    // nothing to infer.
    if let Some(cols) = constraint_columns {
        let nnd = schema
            .uniqueness_constraints
            .iter()
            .any(|uc| uc.columns == cols && uc.nulls_not_distinct);
        return Ok(alloc::vec![Arbiter::columns(cols, nnd, None)]);
    }
    if target.is_empty() {
        let mut out: Vec<Arbiter> = schema
            .uniqueness_constraints
            .iter()
            .map(|uc| Arbiter::columns(uc.columns.clone(), uc.nulls_not_distinct, None))
            .collect();
        for idx in table.indices().iter().filter(|i| unique_btree(i)) {
            let predicate = idx.partial_predicate.clone();
            if idx.has_expression_part() {
                // 9.0.0 — an expression unique index is an arbiter too. It
                // was skipped, so `INSERT … ON CONFLICT DO NOTHING` over
                // `UNIQUE (lower(email))` escaped to the uniqueness check
                // and raised where PG 18.6 answers `INSERT 0 0`.
                out.push(Arbiter {
                    key: ArbiterKey::Index(idx.name.clone()),
                    nnd: idx.nulls_not_distinct,
                    predicate,
                });
                continue;
            }
            let cols = unique_key_positions(idx);
            // v7.38.5 (sentori r8) — a PARTIAL unique index arbitrates too,
            // its predicate deciding which rows are in play.
            if !out.iter().any(|a| {
                matches!(&a.key, ArbiterKey::Columns(c) if *c == cols) && a.predicate == predicate
            }) {
                out.push(Arbiter::columns(cols, idx.nulls_not_distinct, predicate));
            }
        }
        // Legacy fallback, kept deliberately: schemas from before SPG
        // tracked index uniqueness spell their arbiter as a plain
        // `CREATE INDEX`, and the bare clause has always deduped on it.
        // Only engaged when nothing declared-unique exists.
        if out.is_empty() {
            for idx in table.indices() {
                if matches!(idx.kind, spg_storage::IndexKind::BTree(_))
                    && idx.partial_predicate.is_none()
                    && !idx.has_expression_part()
                    && idx.included_columns.is_empty()
                {
                    out.push(Arbiter::columns(
                        alloc::vec![idx.column_position],
                        false,
                        None,
                    ));
                }
            }
        }
        return Ok(out);
    }
    // Resolve each element to a column or an expression's canonical text.
    let mut parts: Vec<InferPart> = Vec::with_capacity(target.len());
    for elem in target {
        parts.push(match &elem.expr {
            spg_sql::ast::Expr::Column(c) if c.qualifier.is_none() => {
                let pos = schema
                    .columns
                    .iter()
                    .position(|col| col.name == c.name)
                    .ok_or_else(|| {
                        EngineError::Unsupported(alloc::format!(
                            "column \"{}\" does not exist",
                            c.name
                        ))
                    })?;
                InferPart::Column(pos)
            }
            other => InferPart::Expression(other.to_string()),
        });
    }
    let where_text = index_where.map(alloc::string::ToString::to_string);
    let mut out: Vec<Arbiter> = Vec::new();
    // A constraint's index keys on its columns under their own collation
    // and default operator class, so only bare column elements infer it.
    let bare_columns: Option<Vec<usize>> = parts
        .iter()
        .zip(target)
        .map(|(p, e)| match p {
            InferPart::Column(c)
                if e.collation.is_none()
                    && e.opclass.as_deref().is_none_or(crate::opclass::is_default) =>
            {
                Some(*c)
            }
            _ => None,
        })
        .collect();
    if let Some(cols) = &bare_columns {
        let mut sorted = cols.clone();
        sorted.sort_unstable();
        for uc in &schema.uniqueness_constraints {
            let mut u = uc.columns.clone();
            u.sort_unstable();
            if u == sorted {
                out.push(Arbiter::columns(
                    uc.columns.clone(),
                    uc.nulls_not_distinct,
                    None,
                ));
            }
        }
    }
    for idx in table.indices().iter().filter(|i| unique_btree(i)) {
        let n = 1 + idx.extra_column_positions.len();
        if n != parts.len() {
            continue;
        }
        // Order-insensitive: each element claims one distinct key part.
        let mut claimed = alloc::vec![false; n];
        let all = parts.iter().zip(target).all(|(p, e)| {
            (0..n).any(|i| {
                if !claimed[i] && infer_part_matches(catalog, idx, i, p, e) {
                    claimed[i] = true;
                    true
                } else {
                    false
                }
            })
        });
        if !all {
            continue;
        }
        // A partial index is inferred only by a clause whose WHERE is its
        // predicate; a full one regardless of the clause's WHERE.
        if let Some(pred) = &idx.partial_predicate
            && where_text.as_deref() != Some(pred.as_str())
        {
            continue;
        }
        let key = if idx.has_expression_part() {
            ArbiterKey::Index(idx.name.clone())
        } else {
            ArbiterKey::Columns(unique_key_positions(idx))
        };
        let duplicate = out.iter().any(|a| match (&a.key, &key) {
            (ArbiterKey::Columns(x), ArbiterKey::Columns(y)) => {
                let (mut x, mut y) = (x.clone(), y.clone());
                x.sort_unstable();
                y.sort_unstable();
                x == y && a.predicate == idx.partial_predicate
            }
            (ArbiterKey::Index(x), ArbiterKey::Index(y)) => x == y,
            _ => false,
        });
        if !duplicate {
            out.push(Arbiter {
                key,
                nnd: idx.nulls_not_distinct,
                predicate: idx.partial_predicate.clone(),
            });
        }
    }
    if !out.is_empty() {
        return Ok(out);
    }
    let Some(positions) = bare_columns else {
        return Err(EngineError::Unsupported(
            "there is no unique or exclusion constraint matching the ON CONFLICT specification"
                .into(),
        ));
    };
    // DELIBERATE divergence, awaiting the owner's decision: PG
    // refuses a column target that nothing it can infer enforces (42P10);
    // SPG arbitrates on the columns, and on a partial unique index over
    // exactly them when the clause's WHERE does not name its predicate.
    // mailrs's caldav upserts still issue that shape.
    //
    // 8.0.2 — accepting must not DISCARD: with a unique index on `LOWER(a)`
    // and nothing on `a`, the existence probe asks about `a` itself, and
    // `e2e_expression_index_impersonating_a_column` fails if it stops.
    let mut sorted = positions.clone();
    sorted.sort_unstable();
    let covering: Vec<&spg_storage::Index> = table
        .indices()
        .iter()
        .filter(|idx| {
            idx.is_unique
                && !idx.has_expression_part()
                && matches!(idx.kind, spg_storage::IndexKind::BTree(_))
                && {
                    let mut k = unique_key_positions(idx);
                    k.sort_unstable();
                    k == sorted
                }
        })
        .collect();
    let partial_pred = if covering.iter().any(|i| i.partial_predicate.is_none()) {
        None
    } else {
        covering.iter().find_map(|i| i.partial_predicate.clone())
    };
    Ok(alloc::vec![Arbiter::columns(
        positions,
        false,
        partial_pred
    )])
}

/// 9.0.0 — where an expression-index arbiter found its conflict.
pub(crate) enum ArbiterHit {
    None,
    Hot(usize),
    /// In a cold segment: it conflicts, and it cannot be updated in place.
    Cold,
}

/// 9.0.0 — the live row an expression-index arbiter conflicts with.
///
/// Descends the index on the key's leading part when its B-tree can
/// answer that, and otherwise reads the rows; either way every candidate's
/// whole key is compared through `keyer`, and a row the index predicate
/// rejects is not in the index.
pub(crate) fn index_arbiter_hit(
    catalog: &Catalog,
    table: &spg_storage::Table,
    idx: &spg_storage::Index,
    keyer: &UniqueIndexKeyer<'_>,
    key: &[Value<'static>],
    mysql: bool,
    live: &spg_storage::snapshot::Snapshot,
) -> Result<ArbiterHit, EngineError> {
    let encoded = aggregate::encode_key(key);
    let candidate = |values: &[Value<'static>]| -> Result<bool, EngineError> {
        Ok(keyer.participates(values)? && aggregate::encode_key(&keyer.key_of(values)?) == encoded)
    };
    let probeable = matches!(idx.kind, spg_storage::IndexKind::BTree(_))
        && !mysql
        && (idx.expression.is_none() || table.expr_index_is_complete(&idx.name))
        && table.index_collation(idx).is_none()
        && table.cold_row_count() == 0;
    if probeable && let Some(lead) = spg_storage::IndexKey::from_value(&key[0]) {
        for loc in idx.lookup_eq(&lead) {
            let spg_storage::RowLocator::Hot(ri) = loc else {
                continue;
            };
            if !table.is_row_visible(*ri, live) {
                continue;
            }
            if let Some(row) = table.rows().get(*ri)
                && candidate(&row.values)?
            {
                return Ok(ArbiterHit::Hot(*ri));
            }
        }
        return Ok(ArbiterHit::None);
    }
    for (ri, row) in table.rows().iter().enumerate() {
        if !table.is_row_visible(ri, live) {
            continue;
        }
        if candidate(&row.values)? {
            return Ok(ArbiterHit::Hot(ri));
        }
    }
    for row in iter_cold_rows_of_parent(catalog, table) {
        if candidate(&row.values)? {
            return Ok(ArbiterHit::Cold);
        }
    }
    Ok(ArbiterHit::None)
}

/// v7.37.15 (Phase C.3) — does this BTree index locator point at a
/// gate-on tombstone? A `RowLocator::Hot(i)` indexes into
/// `table.headers()`; if that header is `is_deleted()` (`xmax !=
/// XMAX_ALIVE`) the row was DELETE-tombstoned under the in-place
/// write path (kept physically present, index entry left behind), so
/// index-based existence checks (FK parent lookup, ON CONFLICT
/// single-column) must treat it as ABSENT. Cold locators cannot be
/// tombstoned in place, so they always count as present. Under the
/// default gate (physical delete) no header is ever tombstoned, so
/// this returns `false` for every hot locator and the gate-off path
/// is byte-for-byte unchanged.
fn locator_is_tombstoned(
    table: &spg_storage::Table,
    loc: &spg_storage::RowLocator,
    live: &spg_storage::snapshot::Snapshot,
) -> bool {
    loc.as_hot().is_some_and(|i| !table.is_row_visible(i, live))
}

/// 9.2.0 — transactions still running whose outcome decides a foreign-key
/// check: they insert, delete or re-key a row the check found. The
/// statement waits for them and runs again, as PostgreSQL waits on the
/// row's lock. Empty when the check was decided.
#[derive(Debug, Default)]
#[must_use]
pub(crate) struct InFlight(pub(crate) Vec<u64>);

impl InFlight {
    fn add(&mut self, version: u64) {
        if !self.0.contains(&version) {
            self.0.push(version);
        }
    }
}

/// 9.2.0 — what a child's foreign-key check found: the parent keys it
/// relies on (to claim, see [`crate::fk_claims`]), or the transactions
/// whose outcome decides it.
#[derive(Debug)]
#[must_use]
pub(crate) struct FkFound {
    pub(crate) waits: InFlight,
    pub(crate) relies_on: Vec<crate::fk_claims::RefKey>,
}

/// 9.2.0 — what a row version a foreign-key check found will be once the
/// transactions still running end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowFate {
    /// Visible, and no one else is removing it.
    Live,
    /// Visible, and this transaction, still running, deletes or replaces it.
    Leaving(u64),
    /// Not yet visible: this transaction, still running, inserted it.
    Arriving(u64),
    /// Gone whatever happens: deleted by a committed transaction or by the
    /// reader itself, or inserted by one that rolled back.
    Dead,
}

fn row_fate(
    table: &spg_storage::Table,
    pos: usize,
    live: &spg_storage::snapshot::Snapshot,
) -> RowFate {
    use spg_storage::row_header::XMAX_ALIVE;
    let Some(h) = table.headers().get(pos) else {
        return RowFate::Dead;
    };
    let running = |v: u64| !live.is_own(v) && live.in_progress.contains(v);
    if table.is_row_visible(pos, live) {
        if h.xmax != XMAX_ALIVE && running(h.xmax) {
            RowFate::Leaving(h.xmax)
        } else {
            RowFate::Live
        }
    } else if h.xmax == XMAX_ALIVE && running(h.xmin) {
        RowFate::Arriving(h.xmin)
    } else {
        RowFate::Dead
    }
}

/// Whether a referenced key is there for a referencing row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyThere {
    /// At this position of the parent table, or not in one the check can
    /// name (a cold row, or a row of the same statement).
    Yes(Option<usize>),
    No,
    /// Transactions still running decide it; they were added to the
    /// statement's [`InFlight`].
    Undecided,
}

/// Does a parent key, held by the row versions at `positions` (every
/// version holding it), stand for a referencing row? A version another
/// transaction is removing stands only if that transaction keeps the key
/// (a new version of its own holds it); otherwise the answer waits for
/// it. A parent another transaction inserted and has not committed does
/// not stand: PostgreSQL 18 refuses the child at once.
fn parent_key_stands(
    parent: &spg_storage::Table,
    positions: &[usize],
    live: &spg_storage::snapshot::Snapshot,
    pending: &mut InFlight,
) -> KeyThere {
    use spg_storage::row_header::XMAX_ALIVE;
    let mut leaving = Vec::new();
    for &p in positions {
        match row_fate(parent, p, live) {
            RowFate::Live => return KeyThere::Yes(Some(p)),
            RowFate::Leaving(x) => {
                let kept = positions.iter().copied().find(|&q| {
                    parent
                        .headers()
                        .get(q)
                        .is_some_and(|h| h.xmin == x && h.xmax == XMAX_ALIVE)
                });
                if kept.is_some() {
                    return KeyThere::Yes(kept);
                }
                leaving.push(x);
            }
            RowFate::Arriving(_) | RowFate::Dead => {}
        }
    }
    if leaving.is_empty() {
        return KeyThere::No;
    }
    for x in leaving {
        pending.add(x);
    }
    KeyThere::Undecided
}

/// v7.9.8 — check whether the BTree index on `column_pos` of
/// `table_name` already has a row with this key.
fn on_conflict_key_exists(
    catalog: &Catalog,
    table_name: &str,
    column_pos: usize,
    key: &Value,
    live: &spg_storage::snapshot::Snapshot,
) -> bool {
    let Some(table) = catalog.get(table_name) else {
        return false;
    };
    let Some(idx_key) = spg_storage::IndexKey::from_value(key) else {
        return false;
    };
    let probed = table.indices().iter().any(|idx| {
        matches!(idx.kind, spg_storage::IndexKind::BTree(_))
            && idx.column_position == column_pos
            && idx.partial_predicate.is_none()
            // 8.0.3 — and not an EXPRESSION index on this column.
            //
            // `CREATE UNIQUE INDEX ON t (LOWER(a))` records
            // `column_position` = a's position and an `expression`. Every
            // other filter in this file excludes it; this one did not, so
            // a tree keyed by `lower(a)` answered a question about `a`.
            // Probed with the RAW value it hits whenever the value is
            // already lower-case:
            //
            //   one row ('X'), INSERT ('x') ON CONFLICT (a) DO NOTHING
            //     PG 18.6   ERROR: there is no unique or exclusion
            //               constraint matching the ON CONFLICT
            //               specification
            //     SPG       INSERT 0 0        -- the row is GONE
            //
            // `SELECT count(*) FROM t WHERE a = 'x'` is 0 on both
            // engines, so nothing about the data said they should
            // collide. The recorded divergence above says SPG's laxness
            // "only ACCEPTS more"; here it accepted the statement and
            // then silently dropped the row, which is the opposite.
            && idx.expression.is_none()
            // v7.40.11 / 9.0.3 — asked in the tree's own key space: a
            // locale-collated tree is keyed by sort keys, and `lookup_eq`
            // of the RAW value answered "no locators" whatever was
            // stored. `unique_probe_key` declines a tree it cannot ask.
            // v7.37.15 (Phase C.3) — a tombstoned index hit is not a
            // live conflict: the key was freed by a gate-on DELETE, so
            // re-inserting it must NOT trip ON CONFLICT. Gate-off has no
            // tombstones → every locator counts → unchanged.
            && unique_probe_key(table, idx, column_pos, false, key).is_some_and(|ik| {
                idx.lookup_eq(&ik)
                    .iter()
                    .any(|loc| !locator_is_tombstoned(table, loc, live))
            })
    });
    if probed {
        return true;
    }
    // v7.40.11 — and if no index could answer, ASK THE ROWS.
    //
    // 7.40.10 taught the INSERT-time uniqueness check to decline a
    // locale-collated index and fold the table; this arbiter kept
    // probing, found nothing, and let the row through to be refused by
    // the check that had just been fixed:
    //
    //   INSERT … ON CONFLICT (email) DO UPDATE …
    //     ERROR:  duplicate key value violates unique constraint
    //
    // Caught by the drop-in panel against the published 7.40.10 image.
    // Before that release the second row was simply stored, so the case
    // passed for the wrong reason and neither half was visible.
    //
    // Only when a unique index on this column exists but could not be
    // probed — an unindexed column has no arbiter and no conflict, and
    // must keep answering false.
    // 8.0.2 — a PRIMARY KEY and a UNIQUE constraint are uniqueness
    // rules too, and their index does not carry `is_unique`.
    //
    // Both install an implicit B-tree on the leading column
    // (`ddl.rs`, the two `add_index` sites) and record the rule as a
    // `UniquenessConstraint`; only `CREATE UNIQUE INDEX` sets the flag
    // on the index itself. So this test found nothing for the two ways
    // a schema usually declares uniqueness, the fallback below never
    // ran, the arbiter answered "no such key", and the row went on to
    // be refused by the uniqueness check — the exact failure v7.40.11
    // wrote this fallback to stop, still open for `PRIMARY KEY` and
    // `UNIQUE`.
    //
    // Measured on the candidate image under `en_US.utf8`, one row
    // present, `INSERT … ON CONFLICT (k) DO NOTHING`:
    //
    //   k text PRIMARY KEY        ERROR: duplicate key value …
    //   k text UNIQUE             ERROR: duplicate key value …
    //   CREATE UNIQUE INDEX (k)   INSERT 0 0
    //
    // Three spellings of one rule, and only the third worked. PG
    // answers `INSERT 0 0` to all three. Reported by sentori as §3.22
    // at a fifth site; this is what made that site different from the
    // four v8.0.1 taught.
    // 9.0.3 — "could not be probed" means exactly that: a collated tree
    // that `unique_probe_key` can ask has answered above, and reading
    // every row after a miss made each non-conflicting insert O(table).
    let unprobable = |idx: &spg_storage::Index| {
        table.index_collation(idx).is_some()
            && unique_probe_key(table, idx, column_pos, false, key).is_none()
    };
    let collated_btree_on_col = |pos: usize| {
        table.indices().iter().any(|idx| {
            idx.column_position == pos
                && idx.extra_column_positions.is_empty()
                && idx.partial_predicate.is_none()
                && idx.expression.is_none()
                && unprobable(idx)
        })
    };
    let has_unprobable_unique = table.indices().iter().any(|idx| {
        idx.is_unique
            && idx.column_position == column_pos
            && idx.extra_column_positions.is_empty()
            && idx.partial_predicate.is_none()
            && idx.expression.is_none()
            && unprobable(idx)
    }) || table
        .schema()
        .uniqueness_constraints
        .iter()
        .any(|uc| uc.columns.as_slice() == [column_pos] && collated_btree_on_col(column_pos));
    if !has_unprobable_unique {
        return false;
    }
    crate::bump_counter!(crate::constraints::ON_CONFLICT_ROW_SCANS);
    let schema = table.schema();
    let want = collated_key_cell(key, column_pos, schema, false);
    table.rows().iter().enumerate().any(|(row_idx, r)| {
        table.is_row_visible(row_idx, live)
            && r.values
                .get(column_pos)
                .is_some_and(|v| collated_key_cell(v, column_pos, schema, false) == want)
    })
}

/// 9.0.3 — the live hot rows whose `columns` hold exactly `key`, found
/// through an index. `None` when no index on these columns can answer,
/// and the caller reads the rows.
///
/// ON CONFLICT found its conflict, and the row DO UPDATE rewrites, by
/// reading every row of the table: sentori's ingest upserts
/// `issue_user_hits` on its primary key `(issue_id, user_key)` for every
/// event, and on a 100,000-row table that one statement took 48 ms where
/// PostgreSQL 18.6 takes about 1 ms — growing with the table for as long
/// as the product runs.
///
/// Every candidate an index returns is checked here against `key` with
/// the same raw equality the scan used, so an index only decides which
/// rows get looked at. The composite tree is asked in its own key space
/// (`Index::multi_key_for_row`, the function its entries were built
/// with); a single-column tree through `unique_probe_key`.
fn hot_rows_with_key(
    table: &spg_storage::Table,
    columns: &[usize],
    key: &[&Value],
    mysql: bool,
    live: &spg_storage::snapshot::Snapshot,
) -> Option<Vec<usize>> {
    let live_match = |ri: usize| {
        table.is_row_visible(ri, live)
            && table.rows().get(ri).is_some_and(|r| {
                columns
                    .iter()
                    .enumerate()
                    .all(|(i, &pos)| r.values.get(pos) == Some(key[i]))
            })
    };
    let plain_tree = |idx: &spg_storage::Index| {
        matches!(idx.kind, spg_storage::IndexKind::BTree(_))
            && idx.partial_predicate.is_none()
            && idx.expression.is_none()
    };
    for idx in table.indices() {
        if !plain_tree(idx) || idx.extra_column_positions.is_empty() {
            continue;
        }
        let tuple: Vec<usize> = core::iter::once(idx.column_position)
            .chain(idx.extra_column_positions.iter().copied())
            .collect();
        if tuple != columns {
            continue;
        }
        let width = columns.iter().copied().max().map_or(0, |m| m + 1);
        let mut row = alloc::vec![Value::Null; width];
        for (i, &pos) in columns.iter().enumerate() {
            row[pos] = key[i].clone().into_owned();
        }
        let Some(probe) = idx.multi_key_for_row(&row) else {
            continue;
        };
        return Some(
            idx.lookup_eq_multi(&probe)
                .iter()
                .filter_map(|l| l.as_hot())
                .filter(|&ri| live_match(ri))
                .collect(),
        );
    }
    for (i, &col) in columns.iter().enumerate() {
        for idx in table.indices() {
            if !plain_tree(idx)
                || idx.column_position != col
                || !idx.extra_column_positions.is_empty()
            {
                continue;
            }
            let Some(ik) = unique_probe_key(table, idx, col, mysql, key[i]) else {
                continue;
            };
            return Some(
                idx.lookup_eq(&ik)
                    .iter()
                    .filter_map(|l| l.as_hot())
                    .filter(|&ri| live_match(ri))
                    .collect(),
            );
        }
    }
    None
}

/// v7.9.9 / v7.9.10 — look up an existing row's position by
/// matching all `column_positions` against the incoming `key`
/// tuple: through an index on those columns when one can answer
/// (9.0.3, `hot_rows_with_key`), by reading the rows otherwise.
pub(crate) fn lookup_row_position_by_keys(
    catalog: &Catalog,
    table_name: &str,
    column_positions: &[usize],
    key: &[&Value],
    live: &spg_storage::snapshot::Snapshot,
) -> Option<usize> {
    lookup_row_position_in(catalog.get(table_name)?, column_positions, key, live)
}

/// [`lookup_row_position_by_keys`] in a table already in hand.
pub(crate) fn lookup_row_position_in(
    table: &spg_storage::Table,
    column_positions: &[usize],
    key: &[&Value],
    live: &spg_storage::snapshot::Snapshot,
) -> Option<usize> {
    // 9.0.3 — through an index when one can answer.
    if let Some(hits) = hot_rows_with_key(table, column_positions, key, false, live) {
        return hits.into_iter().min();
    }
    crate::bump_counter!(crate::constraints::ON_CONFLICT_ROW_SCANS);
    // v7.37.15 (Phase C.3) — skip gate-on tombstones: a DELETE-
    // tombstoned row is not a live conflict target, so ON CONFLICT DO
    // UPDATE must not resolve onto it (it would resurrect a dead row).
    // `.position()` over `.enumerate()` yields the row index, so the
    // header check reuses the same index. `is_deleted()` is never true
    // under the default gate → gate-off path byte-for-byte unchanged.
    table.rows().iter().enumerate().position(|(row_idx, r)| {
        table.is_row_visible(row_idx, live)
            && column_positions
                .iter()
                .enumerate()
                .all(|(i, &pos)| r.values.get(pos) == Some(key[i]))
    })
}

/// v7.9.10 — does the table already contain a row whose
/// `column_positions` tuple equals `key`? Through an index when one
/// can answer (9.0.3); a row scan otherwise.
pub(crate) fn on_conflict_keys_exist(
    catalog: &Catalog,
    table_name: &str,
    column_positions: &[usize],
    key: &[&Value],
    live: &spg_storage::snapshot::Snapshot,
) -> bool {
    if column_positions.len() == 1 {
        return on_conflict_key_exists(catalog, table_name, column_positions[0], key[0], live);
    }
    let Some(table) = catalog.get(table_name) else {
        return false;
    };
    let matches = |r: &Row<'static>| {
        column_positions
            .iter()
            .enumerate()
            .all(|(i, &pos)| r.values.get(pos) == Some(key[i]))
    };
    // v7.37.15 (Phase C.3) — a gate-on DELETE-tombstoned hot row is not
    // a live conflict, so skip it (else re-inserting the freed composite
    // key would falsely trip ON CONFLICT). Cold rows below cannot be
    // tombstoned in place. `is_deleted()` is never true under the
    // default gate → gate-off path byte-for-byte unchanged.
    // 9.0.3 — through an index when one can answer; the rows otherwise.
    let hot_hit = match hot_rows_with_key(table, column_positions, key, false, live) {
        Some(hits) => !hits.is_empty(),
        None => {
            crate::bump_counter!(crate::constraints::ON_CONFLICT_ROW_SCANS);
            table
                .rows()
                .iter()
                .enumerate()
                .any(|(row_idx, r)| table.is_row_visible(row_idx, live) && matches(r))
        }
    };
    if hot_hit {
        return true;
    }
    // v7.36 (cold-tier coverage) — composite ON CONFLICT key
    // existence check must also see cold-tier rows; otherwise an
    // INSERT whose unique-key tuple lives only in the cold tier
    // silently bypasses ON CONFLICT and writes a duplicate.
    iter_cold_rows_of_parent(catalog, table)
        .iter()
        .any(&matches)
}

/// v7.38.5 (sentori r8) — does this row belong in a partial index?
///
/// A partial unique index only holds the rows its predicate accepts, so
/// only those rows can conflict on it. A predicate that will not parse
/// or will not evaluate answers `false` — "not in the index" — which is
/// the same degradation `check_existing_unique_violation` chose, and it
/// keeps a malformed predicate from turning into a spurious conflict.
pub(crate) fn row_satisfies_index_predicate(
    catalog: &Catalog,
    table_name: &str,
    predicate: &str,
    row: &Row<'static>,
) -> bool {
    let Some(table) = catalog.get(table_name) else {
        return false;
    };
    let Ok(expr) = spg_sql::parser::parse_expression(predicate) else {
        return false;
    };
    let ctx = eval::EvalContext::new(&table.schema().columns, None);
    eval::eval_expr(&expr, row, &ctx).is_ok_and(|v| predicate_truthy(&v))
}

/// v7.38.5 — `on_conflict_keys_exist`, restricted to the rows a partial
/// index actually holds. `None` is the whole-table question and behaves
/// exactly as before.
pub(crate) fn on_conflict_keys_exist_where(
    catalog: &Catalog,
    table_name: &str,
    column_positions: &[usize],
    key: &[&Value],
    predicate: Option<&str>,
    live: &spg_storage::snapshot::Snapshot,
) -> bool {
    let Some(pred) = predicate else {
        return on_conflict_keys_exist(catalog, table_name, column_positions, key, live);
    };
    let Some(table) = catalog.get(table_name) else {
        return false;
    };
    let matches = |r: &Row<'static>| {
        column_positions
            .iter()
            .enumerate()
            .all(|(i, &pos)| r.values.get(pos) == Some(key[i]))
            && row_satisfies_index_predicate(catalog, table_name, pred, r)
    };
    // 9.0.3 — through an index when one can answer; the rows otherwise.
    let hot_hit = match hot_rows_with_key(table, column_positions, key, false, live) {
        Some(hits) => !hits.is_empty(),
        None => {
            crate::bump_counter!(crate::constraints::ON_CONFLICT_ROW_SCANS);
            table
                .rows()
                .iter()
                .enumerate()
                .any(|(row_idx, r)| table.is_row_visible(row_idx, live) && matches(r))
        }
    };
    if hot_hit {
        return true;
    }
    iter_cold_rows_of_parent(catalog, table)
        .iter()
        .any(&matches)
}

/// v7.9.9 — apply ON CONFLICT DO UPDATE SET assignments to an
/// existing row.
///
/// `incoming` is the rejected INSERT row (used to resolve
/// `EXCLUDED.col` references in the assignment exprs);
/// `target_pos` is the position of the existing row in the table.
/// Each assignment substitutes `EXCLUDED.col` with the matching
/// incoming value, evaluates the resulting expression against
/// the existing row, and writes the new value into the
/// corresponding column of the returned `Vec<Value<'static>>`. If
/// `where_` evaluates falsy, returns Ok(None) — PG behaviour:
/// the conflicting row is silently kept unchanged.
pub(crate) fn apply_on_conflict_assignments(
    catalog: &Catalog,
    table_name: &str,
    alias: Option<&str>,
    target_pos: usize,
    incoming: &[Value<'static>],
    assignments: &[(String, Expr)],
    where_: Option<&Expr>,
    // v7.39 (round 525) — the session. `ON CONFLICT DO UPDATE SET who =
    // current_setting('app.tenant')` failed the whole upsert without it.
    sess: Option<&crate::eval::DmlSession>,
) -> Result<Option<Vec<Value<'static>>>, EngineError> {
    let table = catalog.get(table_name).ok_or_else(|| {
        EngineError::Storage(StorageError::TableNotFound {
            name: table_name.into(),
        })
    })?;
    let schema_cols = table.schema().columns.clone();
    let existing = table
        .rows()
        .get(target_pos)
        .ok_or_else(|| {
            EngineError::Unsupported(alloc::format!(
                "ON CONFLICT DO UPDATE: row position {target_pos} out of bounds on {table_name:?}"
            ))
        })?
        .clone();
    // v7.39 (round 240) — `INSERT INTO t AS me`: the DO UPDATE
    // expressions refer to the target row by the alias when one is given
    // (PG makes the original name unavailable then), so the alias IS the
    // table qualifier here.
    let mut ctx = eval::EvalContext::new(&schema_cols, Some(alias.unwrap_or(table_name)));
    if let Some(sv) = sess {
        ctx = ctx.with_session(sv);
    }
    // Optional WHERE filter on the conflict row.
    if let Some(w) = where_ {
        let pred = w.clone();
        let pred = substitute_excluded_refs(pred, &schema_cols, incoming);
        let v = eval::eval_expr(&pred, &existing, &ctx)?;
        if !matches!(v, Value::Bool(true)) {
            return Ok(None);
        }
    }
    // REPLACE INTO lowering — an empty assignment list means
    // "replace the whole row with the incoming one" (MySQL
    // delete+insert semantics; the PG ON CONFLICT grammar never
    // produces an empty list).
    if assignments.is_empty() {
        return Ok(Some(incoming.to_vec()));
    }
    let mut new_values = existing.values.clone();
    for (col_name, expr) in assignments {
        let target_idx = schema_cols
            .iter()
            .position(|c| c.name == *col_name)
            .ok_or_else(|| {
                EngineError::Eval(EvalError::ColumnNotFound {
                    token: spg_sql::ast::SrcToken::NONE,
                    name: col_name.clone(),
                })
            })?;
        let sub = substitute_excluded_refs(expr.clone(), &schema_cols, incoming);
        let v = eval::eval_expr(&sub, &existing, &ctx)?;
        let coerced = coerce_value(v, schema_cols[target_idx].ty, col_name, target_idx)?;
        let coerced = crate::conversions::truncate_to_column_fsp(coerced, &schema_cols[target_idx]);
        let coerced =
            crate::conversions::round_to_column_float_md(coerced, &schema_cols[target_idx])?;
        check_unsigned_range(&coerced, &schema_cols[target_idx], target_idx)?;
        new_values[target_idx] = coerced;
    }
    Ok(Some(new_values))
}

/// v7.9.9 — walk an `Expr` tree replacing any `Column { qualifier:
/// "EXCLUDED", name }` reference with a `Literal` of the matching
/// value from the incoming-row vec. Resolution against the
/// child-table column list (by name).
fn substitute_excluded_refs(
    expr: Expr,
    schema_cols: &[ColumnSchema],
    incoming: &[Value<'static>],
) -> Expr {
    use spg_sql::ast::ColumnName;
    match expr {
        Expr::Column(ColumnName {
            qualifier, name, ..
        }) if qualifier
            .as_deref()
            .is_some_and(|q| q.eq_ignore_ascii_case("excluded")) =>
        {
            let pos = schema_cols.iter().position(|c| c.name == name);
            match pos {
                Some(p) => {
                    let v = incoming.get(p).cloned().unwrap_or(Value::Null);
                    value_to_literal_expr(v)
                        .unwrap_or_else(|_| Expr::Literal(spg_sql::ast::Literal::Null))
                }
                None => Expr::Column(ColumnName {
                    token: spg_sql::ast::SrcToken::NONE,
                    qualifier,
                    name,
                }),
            }
        }
        Expr::Binary { op, lhs, rhs } => Expr::Binary {
            op,
            lhs: Box::new(substitute_excluded_refs(*lhs, schema_cols, incoming)),
            rhs: Box::new(substitute_excluded_refs(*rhs, schema_cols, incoming)),
        },
        Expr::Unary { op, expr } => Expr::Unary {
            op,
            expr: Box::new(substitute_excluded_refs(*expr, schema_cols, incoming)),
        },
        Expr::FunctionCall {
            name, args, syntax, ..
        } => Expr::FunctionCall {
            syntax,
            name,
            args: args
                .into_iter()
                .map(|a| substitute_excluded_refs(a, schema_cols, incoming))
                .collect(),
        },
        // v7.33 (mailrs 7.32.1) — EXCLUDED refs nested inside these
        // value-expression shapes were silently passed through unsubstituted
        // by the old `other => other`, so `display_name = CASE WHEN
        // EXCLUDED.x != '' THEN EXCLUDED.x ELSE … END` reached row eval as a
        // live `excluded.` qualifier and errored. Recurse into every
        // sub-expression an upsert SET RHS can carry.
        Expr::Cast { expr, target } => Expr::Cast {
            expr: Box::new(substitute_excluded_refs(*expr, schema_cols, incoming)),
            target,
        },
        Expr::IsNull { expr, negated } => Expr::IsNull {
            expr: Box::new(substitute_excluded_refs(*expr, schema_cols, incoming)),
            negated,
        },
        Expr::Like {
            expr,
            pattern,
            negated,
            case_insensitive,
        } => Expr::Like {
            expr: Box::new(substitute_excluded_refs(*expr, schema_cols, incoming)),
            pattern: Box::new(substitute_excluded_refs(*pattern, schema_cols, incoming)),
            negated,
            case_insensitive,
        },
        Expr::InList {
            expr,
            list,
            negated,
        } => Expr::InList {
            expr: Box::new(substitute_excluded_refs(*expr, schema_cols, incoming)),
            list: list
                .into_iter()
                .map(|e| substitute_excluded_refs(e, schema_cols, incoming))
                .collect(),
            negated,
        },
        Expr::Case {
            operand,
            branches,
            else_branch,
        } => Expr::Case {
            operand: operand.map(|o| Box::new(substitute_excluded_refs(*o, schema_cols, incoming))),
            branches: branches
                .into_iter()
                .map(|(w, t)| {
                    (
                        substitute_excluded_refs(w, schema_cols, incoming),
                        substitute_excluded_refs(t, schema_cols, incoming),
                    )
                })
                .collect(),
            else_branch: else_branch
                .map(|e| Box::new(substitute_excluded_refs(*e, schema_cols, incoming))),
        },
        // Leaves (Literal / Placeholder / non-excluded Column) and
        // subquery-bearing nodes (a separate scope where `excluded` does not
        // apply) pass through unchanged.
        other => other,
    }
}

/// v7.39 (round 166, write-path attack A1) — column types whose non-NULL
/// values ALWAYS produce an `IndexKey` (`IndexKey::from_value` is total
/// for them), so every live row is guaranteed to be present in a btree
/// over that column. Types outside this list (Float / Numeric / arrays /
/// …) may skip the index and MUST NOT be probed for uniqueness.
fn indexkeyable_type(ty: &spg_storage::DataType) -> bool {
    use spg_storage::DataType as D;
    matches!(
        ty,
        D::SmallInt
            | D::Int
            | D::BigInt
            | D::Text
            | D::Varchar(_)
            | D::Char(_)
            | D::Bool
            | D::Uuid
            | D::Date
            | D::Timestamp
    )
}

/// v7.39 (round 166) — find a btree over `leading_pos` usable as a
/// uniqueness PROBE index (candidate filter only — the caller re-checks
/// candidates with the collated fold, so any plain btree on the leading
/// column works, unique or not). Expression / partial indexes key on
/// something other than the raw column and are skipped.
fn probe_btree(table: &spg_storage::Table, leading_pos: usize) -> Option<&spg_storage::Index> {
    table.indices().iter().find(|i| {
        matches!(i.kind, spg_storage::IndexKind::BTree(_))
            && i.column_position == leading_pos
            && i.expression.is_none()
            && i.partial_predicate.is_none()
    })
}

/// v7.39 (round 166) — can `uc` be enforced by probing a btree instead
/// of folding the whole table into a HashSet (the r164/r165 write-path
/// loss: O(table) per STATEMENT made every single-row write pay ~5-6ms
/// on a 50k-row table)? Requirements, all mirroring the fold semantics:
///  * a plain btree over the leading column exists (candidate source);
///  * `NULLS NOT DISTINCT` is off (NULL keys never enter a btree);
///  * no key column is case-insensitive collated (the btree keys raw
///    values, so a collation-folded duplicate under a DIFFERENT raw
///    key would be missed);
///  * the leading column's type always produces an IndexKey (otherwise
///    rows could be absent from the btree entirely).
/// r1018 — WHICH of the key's columns should the probe descend on, and is
/// descending worth it at all?
///
/// v7.39 took the leading column, on the assumption that it discriminates.
/// A composite UNIQUE whose leading column names a scope — `UNIQUE(mailbox_id,
/// uid)`, `UNIQUE(tenant_id, external_id)`, any (owner, id) pair — breaks that
/// assumption completely: every row shares the leading value, `lookup_eq` hands
/// back the entire table, and the probe walks all of it once per inserted row.
/// That is the O(n²) the probe was introduced to remove, back again on the
/// shape it is most likely to meet. Measured on mailrs's schema (2026-08-13):
/// locators = 500 × rows-already-present per statement, and a 98 MB dump that
/// PostgreSQL 18 loads in 10.9 s had not finished after forty minutes.
///
/// The probe is only a superset filter — every candidate it returns is
/// re-folded and compared on the FULL key by [`probe_key_conflict`] — so any
/// key column carrying a usable btree is equally correct to descend on. This
/// picks the one that actually discriminates, by counting locators against a
/// real row of the batch rather than trusting position.
///
/// It also declines. Probing costs one descent plus `locators` folds for every
/// row in the statement; folding costs one fold per live row, once for the
/// whole statement. When the cheapest candidate loses that comparison the
/// caller takes the fold, which is O(table) per statement rather than per row.
/// No tuning constant: both sides of the inequality are counts of the same
/// unit of work.
fn uc_probe_choice<'t>(
    table: &'t spg_storage::Table,
    columns: &[usize],
    nulls_not_distinct: bool,
    mysql: bool,
    sample: Option<&[Value<'static>]>,
    batch_len: usize,
) -> Option<(usize, &'t spg_storage::Index)> {
    let sample = sample?;
    uc_probe_guards(table, columns, nulls_not_distinct, mysql)?;
    let schema = table.schema();
    let mut best: Option<(usize, usize, &spg_storage::Index)> = None;
    for &col in columns {
        if !schema
            .columns
            .get(col)
            .is_some_and(|c| indexkeyable_type(&c.ty))
        {
            continue;
        }
        let Some(idx) = probe_btree(table, col) else {
            continue;
        };
        // v7.39.4 — a locale-collated tree cannot answer this probe, and
        // answering it wrongly ADMITS A DUPLICATE.
        //
        // Measured on the corpus under the collation the image ships
        // with (`LANG=en_US.utf8`): `code TEXT NOT NULL UNIQUE`, insert
        // `'a'`, insert `'a'` again — accepted, and the table then holds
        // two rows both `'a'` in a column declared UNIQUE. Under byte
        // order the same file rejects the second row, which is why every
        // run of this corpus so far said the constraint held.
        //
        // Such a tree is keyed by ICU sort keys the engine produces, and
        // is EMPTY until a refresh fills it. `lookup_eq` of a RAW value
        // therefore answers "no locators" either way — the chooser reads
        // that as the most selective candidate, takes it, and the
        // conflicting row is never compared. Declining sends the
        // constraint down the whole-table fold, which folds through
        // `collated_key_cell` and is what ran before the probe existed.
        //
        // This is the same rule the read paths already keep in
        // `Table::index_for_column`: an index whose keys cannot answer
        // the question must not stand in for one that can.
        // 9.0.3 — a tree built under a locale collation is probed with
        // the sample's sort key, and only once it is filled
        // (`unique_probe_key`). v7.39.4 declined such a tree outright:
        // probed with the RAW value, an unfilled or sort-keyed tree
        // answers "no locators", the chooser took that as the most
        // selective candidate, and a duplicate `'a'` was admitted.
        let Some(ik) = sample
            .get(col)
            .and_then(|v| unique_probe_key(table, idx, col, mysql, v))
        else {
            continue;
        };
        let n = idx.lookup_eq(&ik).len();
        if best.is_none_or(|(bn, _, _)| n < bn) {
            best = Some((n, col, idx));
        }
        if n == 0 {
            break;
        }
    }
    let (locators, col, idx) = best?;
    if locators.saturating_mul(batch_len) >= table.rows().len().saturating_add(batch_len) {
        crate::bump_counter!(crate::constraints::UNIQ_FOLD_CHOSEN);
        return None;
    }
    Some((col, idx))
}

fn uc_probe_guards(
    table: &spg_storage::Table,
    columns: &[usize],
    nulls_not_distinct: bool,
    mysql: bool,
) -> Option<()> {
    if nulls_not_distinct || columns.is_empty() {
        return None;
    }
    // v7.39 (round 365, M4 P3) — under the folding MySQL dialect the
    // btree probe can't be used: it looks a candidate up by its RAW
    // leading value, so `'a'` and `'A'` (byte-distinct, fold-equal) never
    // meet. Fall to the whole-table fold path, exactly as a
    // CaseInsensitive column already does below.
    let schema = table.schema();
    if mysql {
        // 7.38.1 S7 (tpcc decomposition) — the blanket refusal made
        // EVERY mysql-dialect INSERT fall to the whole-table fold
        // (sampled: Value::clone + format! + HashMap<String> over 30k
        // order_line rows, ~12x per TPC-C transaction). Case folding
        // only ever touches string cells, so all-integer keys (all
        // six TPC-C primary keys) probe the btree safely.
        let any_textual = columns.iter().any(|&i| {
            schema.columns.get(i).is_some_and(|c| {
                matches!(
                    c.ty,
                    spg_storage::DataType::Text
                        | spg_storage::DataType::Varchar(_)
                        | spg_storage::DataType::Char(_)
                        | spg_storage::DataType::Name
                )
            })
        });
        if any_textual {
            return None;
        }
    }
    let collation_ok = columns.iter().all(|&i| {
        schema
            .columns
            .get(i)
            .is_some_and(|c| !matches!(c.collation, spg_storage::Collation::CaseInsensitive))
    });
    if !collation_ok {
        return None;
    }
    // r1018 — the per-column "does this type always produce an IndexKey"
    // check moved to the chooser, which asks it of whichever column it is
    // considering rather than only of the first.
    Some(())
}

/// v7.39 (round 166) — probe `idx` for a live row whose collated key
/// equals `key` (the fold of the row being written). Returns the row
/// position of the first conflicting live row. `fold` recomputes the
/// collated key of a candidate row so collation / bpchar semantics stay
/// byte-identical with the HashSet path; tombstoned rows are skipped the
/// same way; Cold locators are skipped because the fold path only ever
/// scanned hot rows.
/// v7.39 (round 492) — how many locators the uniqueness probe walks, and
/// how many probes there are.
///
/// The round-491 profile of `delete_reinsert_1k` put this function at
/// 8.4 % of the connection thread. A BTree index carries one locator per
/// row VERSION, and this shape deletes and re-inserts the same ids over
/// and over, so the suspicion is that each probe walks every dead version
/// under its key. Round 490 fixed exactly that shape of defect on the
/// seek side — which is why this is a counter and not an assumption.
pub static UNIQ_PROBE_CALLS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
pub static UNIQ_PROBE_LOCATORS: core::sync::atomic::AtomicU64 =
    core::sync::atomic::AtomicU64::new(0);
/// r1018 — statements where [`uc_probe_choice`] declined the btree and took
/// the per-statement fold instead. Without this the two paths are
/// indistinguishable from the outside, and a regression that silently put the
/// unselective probe back would read as a slowdown with no cause attached.
pub static UNIQ_FOLD_CHOSEN: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
/// 9.0.3 — uniqueness checks that folded the WHOLE table, one per
/// constraint per statement. On a shipped image every text UNIQUE and
/// PRIMARY KEY landed here on every INSERT, which is what an INSERT's cost
/// growing with its table looked like from the outside.
pub static UNIQ_TABLE_FOLDS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
/// 9.0.3 — ON CONFLICT lookups that read the rows because no index could
/// answer: the conflict check and the row DO UPDATE rewrites.
pub static ON_CONFLICT_ROW_SCANS: core::sync::atomic::AtomicU64 =
    core::sync::atomic::AtomicU64::new(0);

/// The row already carrying `key` in an expression index, if any.
///
/// No fold: for an index whose B-tree is keyed BY the expression — which
/// is what `Table::expr_index_is_complete` asserts and what every caller
/// here checks first — the stored key already is the whole key, so a hit
/// is a conflict. That is the difference between this and the O(table)
/// pass below: enforcing `UNIQUE (lower(email))` used to re-read every
/// row on every insert, 0.43 ms at 2,000 rows and 3.9 ms at 20,000.
fn probe_expr_key_conflict(
    table: &spg_storage::Table,
    idx: &spg_storage::Index,
    key: &spg_storage::IndexKey,
    live: &spg_storage::snapshot::Snapshot,
) -> Option<usize> {
    for loc in idx.lookup_eq(key) {
        let spg_storage::RowLocator::Hot(ri) = loc else {
            continue;
        };
        if !table.is_row_visible(*ri, live) {
            continue;
        }
        if table.rows().get(*ri).is_some() {
            return Some(*ri);
        }
    }
    None
}

/// 9.0.0 — the live row whose WHOLE key equals `encoded`, found by
/// descending the index on its leading part (`lead`) and comparing each
/// candidate's key through `keyer`. For an index whose B-tree keys on the
/// leading part of a key that has more parts, at least one of them an
/// expression.
pub(crate) fn probe_parts_conflict(
    table: &spg_storage::Table,
    idx: &spg_storage::Index,
    keyer: &UniqueIndexKeyer<'_>,
    lead: &spg_storage::IndexKey,
    encoded: &str,
    live: &spg_storage::snapshot::Snapshot,
) -> Result<Option<usize>, EngineError> {
    for loc in idx.lookup_eq(lead) {
        let spg_storage::RowLocator::Hot(ri) = loc else {
            continue;
        };
        if !table.is_row_visible(*ri, live) {
            continue;
        }
        let Some(row) = table.rows().get(*ri) else {
            continue;
        };
        if aggregate::encode_key(&keyer.key_of(&row.values)?) == encoded {
            return Ok(Some(*ri));
        }
    }
    Ok(None)
}

/// 9.0.3 — the key that finds `value`'s candidates in `idx`, in the
/// index's own key space: the value for a byte-keyed tree, its sort key
/// for a tree built under a locale collation. `None` when the tree
/// cannot be probed at all (not yet filled, or keyed in a space the value
/// cannot be put into), and the caller folds the table instead.
///
/// Uniqueness here only ever uses the tree to find CANDIDATES: each one
/// is compared on its folded key before it counts. A byte-equal value has
/// the same sort key, so a locale-collated tree finds every duplicate.
/// Declining such a tree outright sent every text UNIQUE / PRIMARY KEY on
/// a shipped image — whose database collation is `en_US.utf8` — down the
/// whole-table fold, so each INSERT cost time in proportion to the table:
/// 44 ms for one row into a 100,000-row table (PostgreSQL 18.6: ~1 ms).
fn unique_probe_key(
    table: &spg_storage::Table,
    idx: &spg_storage::Index,
    col: usize,
    mysql: bool,
    value: &Value<'_>,
) -> Option<spg_storage::IndexKey> {
    let column = table.schema().columns.get(col)?;
    let space = crate::index_access::probe_space(table, idx, column, mysql)?;
    crate::index_access::probe_in_space(&space, column, value)
}

fn probe_key_conflict(
    table: &spg_storage::Table,
    idx: &spg_storage::Index,
    ik: &spg_storage::IndexKey,
    key: &[Value<'static>],
    fold: &dyn Fn(&[Value<'static>]) -> Vec<Value<'static>>,
    live: &spg_storage::snapshot::Snapshot,
) -> Option<usize> {
    crate::bump_counter!(crate::constraints::UNIQ_PROBE_CALLS);
    crate::bump_counter!(
        crate::constraints::UNIQ_PROBE_LOCATORS,
        idx.lookup_eq(ik).len() as u64
    );
    for loc in idx.lookup_eq(ik) {
        let spg_storage::RowLocator::Hot(ri) = loc else {
            continue;
        };
        if !table.is_row_visible(*ri, live) {
            continue;
        }
        let Some(prow) = table.rows().get(*ri) else {
            continue;
        };
        if fold(&prow.values) == key {
            return Some(*ri);
        }
    }
    None
}

pub(crate) fn enforce_uniqueness_inserts(
    catalog: &Catalog,
    child_table: &str,
    constraints: &[spg_storage::UniquenessConstraint],
    rows: &[Vec<Value<'static>>],
    mysql: bool,
    live: &spg_storage::snapshot::Snapshot,
) -> Result<(), EngineError> {
    // 9.0.3 — no rows, nothing to check. ON CONFLICT drops the rows that
    // conflicted before this runs, and an empty batch has no sample to
    // choose a probe with, so every `DO NOTHING` that hit folded the
    // whole table for nothing: 38 ms on 100,000 rows.
    if constraints.is_empty() || rows.is_empty() {
        return Ok(());
    }
    let table = catalog.get(child_table).ok_or_else(|| {
        EngineError::Storage(StorageError::TableNotFound {
            name: child_table.into(),
        })
    })?;
    let schema = table.schema();
    // v7.29 (mailrs round-23b) — set-based: ONE O(table) pass folds
    // existing keys into a hash set, then each batch row is a probe
    // + insert. The previous shape scanned the WHOLE table per
    // inserted row (and earlier batch rows per row), which made
    // bulk import O(n²) — a 104 MB dump extrapolated to ~1 hour
    // (PG: 2 min). Collation folding (Phase 3.P0-45) and
    // NULLS [NOT] DISTINCT semantics are unchanged: keys fold via
    // collated_key_cell before encoding, NULL-bearing keys skip the
    // set unless nulls_not_distinct.
    for uc in constraints {
        let fold_key =
            |values: &[Value<'static>]| uniqueness_constraint_fold(uc, schema, mysql, values);
        // v7.39 (round 166, attack A1) — btree probe instead of the
        // per-statement O(table) fold when the constraint qualifies.
        // The implicit PK/UNIQUE leading-column btree (create-table
        // installs it) is maintained incrementally on every write, so
        // a probe is O(log n) per row — this was the 6.3ms/row (94%)
        // component of the r164 write losses.
        // r1018 — the chooser needs a real row to count locators against.
        // Take the first whose folded key carries no NULL, since a
        // NULL-bearing key sits out of the constraint entirely.
        let sample = rows
            .iter()
            .find(|r| !fold_key(r).iter().any(|v| matches!(v, Value::Null)))
            .map(alloc::vec::Vec::as_slice);
        if let Some((probe_col, idx)) = uc_probe_choice(
            table,
            &uc.columns,
            uc.nulls_not_distinct,
            mysql,
            sample,
            rows.len(),
        ) {
            let mut batch_seen: hashbrown::HashSet<String> =
                hashbrown::HashSet::with_capacity(rows.len());
            let mut probe_ok = true;
            for row_values in rows.iter() {
                let key = fold_key(row_values);
                if key.iter().any(|v| matches!(v, Value::Null)) && !uc.nulls_not_distinct {
                    continue;
                }
                let leading = row_values.get(probe_col).cloned().unwrap_or(Value::Null);
                let Some(ik) = unique_probe_key(table, idx, probe_col, mysql, &leading) else {
                    // A value the tree can't key — fall back to the fold.
                    probe_ok = false;
                    break;
                };
                let dup_in_batch = !batch_seen.insert(aggregate::encode_key(&key));
                if dup_in_batch
                    || probe_key_conflict(table, idx, &ik, &key, &fold_key, live).is_some()
                {
                    let conname = crate::system_catalog::pg_unique_conname(table, uc, child_table);
                    return Err(unique_violation(
                        &conname,
                        child_table,
                        &uc.columns
                            .iter()
                            .map(|&i| table.schema().columns[i].name.clone())
                            .collect::<Vec<_>>(),
                        &key,
                        uc.is_primary_key,
                        mysql,
                    ));
                }
            }
            if probe_ok {
                continue;
            }
        }
        crate::bump_counter!(crate::constraints::UNIQ_TABLE_FOLDS);
        let mut seen: hashbrown::HashSet<String> =
            hashbrown::HashSet::with_capacity(table.rows().len() + rows.len());
        for (row_idx, prow) in table.rows().iter().enumerate() {
            // v7.37.15 (Phase C.3) — under the gate-on in-place write
            // path a DELETE tombstones the row (xmax stamped, row kept
            // physically present) instead of removing it. A tombstoned
            // key is freed, so it must NOT count toward the uniqueness
            // set — otherwise re-inserting that key raises a false
            // violation. `is_deleted()` is `xmax != XMAX_ALIVE`; under
            // the default gate (physical delete) no header is ever
            // tombstoned, so this skip is never taken and the gate-off
            // path is byte-for-byte unchanged.
            if !table.is_row_visible(row_idx, live) {
                continue;
            }
            let key = fold_key(&prow.values);
            if key.iter().any(|v| matches!(v, Value::Null)) && !uc.nulls_not_distinct {
                continue;
            }
            seen.insert(aggregate::encode_key(&key));
        }
        for (batch_idx, row_values) in rows.iter().enumerate() {
            let key = fold_key(row_values);
            if key.iter().any(|v| matches!(v, Value::Null)) && !uc.nulls_not_distinct {
                continue;
            }
            if !seen.insert(aggregate::encode_key(&key)) {
                // v7.39 (SQLSTATE fidelity) — PG's exact 23505 phrasing;
                // ORMs regex the constraint name out of this message and
                // the wire layer lifts it into the PG_DIAG fields.
                let conname = crate::system_catalog::pg_unique_conname(table, uc, child_table);
                return Err(unique_violation(
                    &conname,
                    child_table,
                    &uc.columns
                        .iter()
                        .map(|&i| table.schema().columns[i].name.clone())
                        .collect::<Vec<_>>(),
                    &key,
                    uc.is_primary_key,
                    mysql,
                ));
            }
        }
    }
    Ok(())
}

/// v7.39 (round 210) — map an EXCLUDE element's stored operator spelling to
/// its `BinOp`. Only the operators the parser accepts land here.
fn exclude_op_binop(op: &str) -> Option<spg_sql::ast::BinOp> {
    use spg_sql::ast::BinOp;
    Some(match op {
        "&&" => BinOp::InetOverlap,
        "=" => BinOp::Eq,
        "@>" => BinOp::JsonContains,
        "<@" => BinOp::JsonContainedBy,
        "&<" => BinOp::OverLeft,
        "&>" => BinOp::OverRight,
        _ => return None,
    })
}

/// v7.39 (round 210/215) — do two DISTINCT rows conflict under `ex`? True iff
/// EVERY element's operator holds (`new op old`). A NULL in any element column
/// exempts the row (returns false). Shared by the O(n) scan and the O(log n)
/// index probe so both decide identically.
fn excl_rows_conflict(
    ex: &spg_storage::ExclusionConstraint,
    newr: &[Value<'static>],
    oldr: &[Value<'static>],
) -> Result<bool, EngineError> {
    for (pos, op) in &ex.elements {
        let a = newr.get(*pos).cloned().unwrap_or(Value::Null);
        let b = oldr.get(*pos).cloned().unwrap_or(Value::Null);
        if matches!(a, Value::Null) || matches!(b, Value::Null) {
            return Ok(false);
        }
        let binop = exclude_op_binop(op).ok_or_else(|| {
            EngineError::Unsupported(alloc::format!("unsupported EXCLUDE operator {op:?}"))
        })?;
        // `&&` / `@>` / range / geo operators need owned semantics (the by-ref
        // path only answers comparisons); `a`/`b` are already owned clones.
        match eval::apply_binary(binop, a, b)? {
            Value::Bool(true) => {}
            _ => return Ok(false),
        }
    }
    Ok(true)
}

/// v7.39 (round 215) — outcome of probing the range-exclusion index for one
/// candidate against the existing committed rows.
enum ExclProbe {
    /// A live existing row conflicts; carries its values for the DETAIL.
    Conflict(Vec<Value<'static>>),
    /// No existing row overlaps — the candidate is definitively clear (skip
    /// the O(n) scan).
    NoOverlap,
    /// The index couldn't decide (unkeyable candidate, or a probe key whose
    /// only locators are tombstoned under gate-on MVCC) — the caller runs the
    /// exact O(n) scan, which is always correct.
    Inconclusive,
}

/// One map-key probe result.
enum KeyProbe {
    Conflict(Vec<Value<'static>>),
    /// The key has ≥1 live locator, none of which conflict.
    LiveClear,
    /// The key exists but every locator is tombstoned.
    AllDead,
    /// No such key.
    Absent,
}

/// v7.39 (round 215) — O(log n) overlap probe for one candidate against the
/// range-exclusion index on `index_col`. Under a valid `EXCLUDE (col WITH &&)`
/// the stored ranges are pairwise disjoint, so a candidate can overlap only
/// its predecessor (the range whose lower sits just below) or the FIRST
/// successor (the smallest lower ≥ the candidate's): if the first LIVE
/// successor doesn't overlap, its lower is ≥ the candidate's upper and no
/// later one can either. Two `predecessor`/`range` probes, each O(log n). A
/// probe key whose only locators are tombstoned (gate-on) is inconclusive —
/// the real live neighbour may be further out, so fall back to the O(n) scan.
fn excl_probe_existing(
    table: &spg_storage::Table,
    ex: &spg_storage::ExclusionConstraint,
    index_col: usize,
    newr: &[Value<'static>],
    exclude: Option<&hashbrown::HashSet<usize>>,
    live: &spg_storage::snapshot::Snapshot,
) -> Result<ExclProbe, EngineError> {
    let Some(map) = table.excl_range_index(index_col) else {
        return Ok(ExclProbe::Inconclusive);
    };
    let cand = newr.get(index_col).cloned().unwrap_or(Value::Null);
    if matches!(cand, Value::Null) {
        return Ok(ExclProbe::NoOverlap); // NULL range never conflicts (exempt)
    }
    let Some(cand_key) = spg_storage::range_excl_index_key(&cand) else {
        return Ok(ExclProbe::Inconclusive); // unkeyable range → O(n)
    };
    let probe_entry =
        |entry: Option<(&(i128, u8), &spg_storage::PostingList)>| -> Result<KeyProbe, EngineError> {
            let Some((_, locs)) = entry else {
                return Ok(KeyProbe::Absent);
            };
            let mut saw_live = false;
            for loc in locs {
                if locator_is_tombstoned(table, loc, live) {
                    continue;
                }
                let spg_storage::RowLocator::Hot(ri) = loc else {
                    continue; // cold-tier rows aren't in the hot scan either (parity)
                };
                // v7.39 (round 216) — UPDATE excludes each updated row's own
                // pre-image (it is being replaced): skip it like a tombstone, so
                // an all-excluded probe key is inconclusive → the O(n) fallback.
                if exclude.is_some_and(|s| s.contains(ri)) {
                    continue;
                }
                let Some(prow) = table.rows().get(*ri) else {
                    continue;
                };
                saw_live = true;
                if excl_rows_conflict(ex, newr, &prow.values)? {
                    return Ok(KeyProbe::Conflict(prow.values.clone()));
                }
            }
            Ok(if saw_live {
                KeyProbe::LiveClear
            } else {
                KeyProbe::AllDead
            })
        };
    let pred = probe_entry(map.predecessor(&cand_key))?;
    if let KeyProbe::Conflict(old) = pred {
        return Ok(ExclProbe::Conflict(old));
    }
    let succ = probe_entry(
        map.range(
            core::ops::Bound::Included(&cand_key),
            core::ops::Bound::Unbounded,
        )
        .next(),
    )?;
    if let KeyProbe::Conflict(old) = succ {
        return Ok(ExclProbe::Conflict(old));
    }
    if matches!(pred, KeyProbe::AllDead) || matches!(succ, KeyProbe::AllDead) {
        Ok(ExclProbe::Inconclusive)
    } else {
        Ok(ExclProbe::NoOverlap)
    }
}

/// v7.39 (round 210) — enforce `EXCLUDE` constraints for a batch of incoming
/// rows. An exclusion constraint forbids two DISTINCT rows r,s from
/// satisfying `(r.c1 op1 s.c1) AND (r.c2 op2 s.c2) AND …` for every element.
/// A NULL in any element column exempts the row (PG / UNIQUE NULL semantics).
///
/// Enforcement is a full live-row scan re-evaluating each element's operator
/// (an equality index can't answer overlap; a real GiST index that does is a
/// later perf phase), plus an intra-batch pairwise check so two overlapping
/// rows inserted in one statement collide too. PG's exact 23P01 message +
/// the auto-/user-named constraint.
pub(crate) fn enforce_exclusion_inserts(
    catalog: &Catalog,
    child_table: &str,
    constraints: &[spg_storage::ExclusionConstraint],
    rows: &[Vec<Value<'static>>],
    live: &spg_storage::snapshot::Snapshot,
) -> Result<(), EngineError> {
    if constraints.is_empty() {
        return Ok(());
    }
    let table = catalog.get(child_table).ok_or_else(|| {
        EngineError::Storage(StorageError::TableNotFound {
            name: child_table.into(),
        })
    })?;
    let conflicts = excl_rows_conflict;
    for ex in constraints {
        // v7.39 (round 215) — the `&&` element with a range-overlap index, if
        // one was built (single-`&&` / multi-col `=`+`&&` on an integer-keyable
        // range column). Lets each candidate probe O(log n) instead of scanning
        // every existing row (measured O(N²), r213).
        let idx_col = ex
            .elements
            .iter()
            .find(|(pos, op)| op == "&&" && table.excl_range_index(*pos).is_some())
            .map(|(pos, _)| *pos);
        // Each candidate vs the existing committed rows: index probe when
        // possible, exact O(n) scan otherwise.
        for newr in rows.iter() {
            let mut proved_clear = false;
            if let Some(col) = idx_col {
                match excl_probe_existing(table, ex, col, newr, None, live)? {
                    ExclProbe::Conflict(old) => {
                        return Err(exclusion_violation(table, ex, child_table, newr, &old));
                    }
                    ExclProbe::NoOverlap => proved_clear = true,
                    ExclProbe::Inconclusive => {} // fall through to the O(n) scan
                }
            }
            if proved_clear {
                continue;
            }
            // O(n) fallback (no index, unkeyable candidate, or an all-dead
            // probe key under gate-on tombstones — always correct).
            for (row_idx, prow) in table.rows().iter().enumerate() {
                if !table.is_row_visible(row_idx, live) {
                    continue;
                }
                if conflicts(ex, newr, &prow.values)? {
                    return Err(exclusion_violation(
                        table,
                        ex,
                        child_table,
                        newr,
                        &prow.values,
                    ));
                }
            }
        }
        // Intra-batch: two incoming rows that overlap each other.
        // v7.39 (round 214) — the naive pairwise scan is O(N²); a single
        // multi-row INSERT / COPY of a booking table hits it hard (measured
        // O(N²), r213). For the common single-`&&` form the sorted-adjacency
        // test proves disjointness in O(N log N): sort the candidates by
        // range lower bound and check only adjacent pairs (a non-adjacent
        // overlap always implies an adjacent one). When that PROVES no
        // overlap the O(N²) loop is skipped entirely. When it can't (an
        // overlap exists, or a candidate is a kind the fast key doesn't
        // cover), fall through to the exact loop so the error stays
        // byte-identical to PG. This touches no cross-statement state, so it
        // is MVCC-trivially correct — the per-write existing-row scan above
        // (single-row INSERT streams) still needs the persistent index.
        if !(ex.elements.len() == 1
            && ex.elements[0].1 == "&&"
            && intra_batch_proven_disjoint(ex.elements[0].0, rows)?)
        {
            for i in 0..rows.len() {
                for j in (i + 1)..rows.len() {
                    if conflicts(ex, &rows[j], &rows[i])? {
                        return Err(exclusion_violation(
                            table,
                            ex,
                            child_table,
                            &rows[j],
                            &rows[i],
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

/// v7.39 (round 214) — extract a range's lower-bound sort key: the bound as
/// an `i128` (unbounded = i128::MIN, sorting first) plus an inclusivity rank
/// (inclusive lower sorts before exclusive at the same value, `[3` before
/// `(3`). Returns `None` for range kinds whose bound isn't an integer scalar
/// (numrange's numeric/bignum) — the caller then forces the exact O(N²) loop
/// rather than risk an unsound order. Int4/Int8/Date/Ts/TsTz all reduce here.
fn range_lower_sort_key(v: &Value<'_>) -> Option<(i128, u8)> {
    let Value::Range {
        lower,
        lower_inc,
        empty,
        ..
    } = v
    else {
        return None;
    };
    if *empty {
        return None;
    }
    let key = match lower {
        None => i128::MIN,
        Some(b) => match b.as_ref() {
            Value::SmallInt(n) => i128::from(*n),
            Value::Int(n) => i128::from(*n),
            Value::BigInt(n) => i128::from(*n),
            // daterange (days since epoch) + ts/tstzrange (micros since epoch)
            // — both totally ordered as their raw integer.
            Value::Date(n) => i128::from(*n),
            Value::Timestamp(n) => i128::from(*n),
            _ => return None,
        },
    };
    Some((key, u8::from(!*lower_inc)))
}

/// v7.39 (round 214) — PROVE (soundly) that no two candidate rows' ranges at
/// `pos` overlap, in O(N log N). Returns `true` only when disjointness is
/// certain; returns `false` if an overlap exists OR any candidate can't be
/// keyed (non-range, empty handled as exempt, numrange, short row) — in which
/// case the caller runs the exact pairwise loop. NULL and empty ranges never
/// conflict, so they leave the candidate set. The authoritative overlap
/// decision on each adjacent pair delegates to `&&` (`apply_binary`), so the
/// only thing the fast path relies on is the sort order being correct — which
/// the integer key guarantees for the kinds it accepts.
fn intra_batch_proven_disjoint(
    pos: usize,
    rows: &[Vec<Value<'static>>],
) -> Result<bool, EngineError> {
    let mut keyed: Vec<((i128, u8), usize)> = Vec::with_capacity(rows.len());
    for (i, r) in rows.iter().enumerate() {
        match r.get(pos) {
            None => return Ok(false),      // short row — let the exact loop handle it
            Some(Value::Null) => continue, // NULL exempts the row
            Some(v @ Value::Range { empty, .. }) => {
                if *empty {
                    continue; // empty range never overlaps
                }
                match range_lower_sort_key(v) {
                    Some(k) => keyed.push((k, i)),
                    None => return Ok(false), // unkeyable range kind → exact loop
                }
            }
            Some(_) => return Ok(false), // not a range → exact loop
        }
    }
    if keyed.len() < 2 {
        return Ok(true); // 0 or 1 candidate ranges can't overlap each other
    }
    keyed.sort_by_key(|k| k.0);
    for w in keyed.windows(2) {
        let a = rows[w[0].1][pos].clone();
        let b = rows[w[1].1][pos].clone();
        // overlap → let the exact loop produce PG's byte-identical error
        if let Value::Bool(true) = eval::apply_binary(spg_sql::ast::BinOp::InetOverlap, a, b)? {
            return Ok(false);
        }
    }
    Ok(true) // adjacency proved the whole set disjoint
}

/// v7.39 (round 210) — enforce `EXCLUDE` constraints for an UPDATE. Each
/// planned `(row_pos, new_values)` is checked against every live row EXCEPT
/// the rows being updated in this same statement (their pre-images leave the
/// set — otherwise a no-op UPDATE would collide with itself), plus pairwise
/// among the planned new rows.
pub(crate) fn enforce_exclusion_updates(
    catalog: &Catalog,
    table_name: &str,
    constraints: &[spg_storage::ExclusionConstraint],
    planned: &[(usize, Vec<Value<'static>>)],
    live: &spg_storage::snapshot::Snapshot,
) -> Result<(), EngineError> {
    if constraints.is_empty() || planned.is_empty() {
        return Ok(());
    }
    let table = catalog.get(table_name).ok_or_else(|| {
        EngineError::Storage(StorageError::TableNotFound {
            name: table_name.into(),
        })
    })?;
    let updated: hashbrown::HashSet<usize> = planned.iter().map(|(p, _)| *p).collect();
    let conflicts = excl_rows_conflict;
    for ex in constraints {
        // v7.39 (round 216) — the indexed `&&` element, if any: each planned
        // new row probes O(log n) (excluding the rows being updated, whose
        // pre-images are replaced) instead of scanning every existing row.
        let idx_col = ex
            .elements
            .iter()
            .find(|(pos, op)| op == "&&" && table.excl_range_index(*pos).is_some())
            .map(|(pos, _)| *pos);
        for (_pos, newr) in planned {
            let mut proved_clear = false;
            if let Some(col) = idx_col {
                match excl_probe_existing(table, ex, col, newr, Some(&updated), live)? {
                    ExclProbe::Conflict(old) => {
                        return Err(exclusion_violation(table, ex, table_name, newr, &old));
                    }
                    ExclProbe::NoOverlap => proved_clear = true,
                    ExclProbe::Inconclusive => {}
                }
            }
            if proved_clear {
                continue;
            }
            for (row_idx, prow) in table.rows().iter().enumerate() {
                if !table.is_row_visible(row_idx, live) {
                    continue;
                }
                if updated.contains(&row_idx) {
                    continue;
                }
                if conflicts(ex, newr, &prow.values)? {
                    return Err(exclusion_violation(
                        table,
                        ex,
                        table_name,
                        newr,
                        &prow.values,
                    ));
                }
            }
        }
        for i in 0..planned.len() {
            for j in (i + 1)..planned.len() {
                if conflicts(ex, &planned[j].1, &planned[i].1)? {
                    return Err(exclusion_violation(
                        table,
                        ex,
                        table_name,
                        &planned[j].1,
                        &planned[i].1,
                    ));
                }
            }
        }
    }
    Ok(())
}

/// v7.39 (round 210) — PG's 23P01 exclusion-violation error + DETAIL. PG:
/// `conflicting key value violates exclusion constraint "<name>"` with
/// `DETAIL: Key (during)=([3,7)) conflicts with existing key (during)=([1,5)).`
/// The ` on table "…"` suffix mirrors the uniqueness path; the pgwire layer
/// strips it (PG's message has none) and lifts the name into PG_DIAG `n`.
fn exclusion_violation(
    table: &spg_storage::Table,
    ex: &spg_storage::ExclusionConstraint,
    child_table: &str,
    newr: &[Value<'static>],
    oldr: &[Value<'static>],
) -> EngineError {
    let render = |vals: &[Value<'static>]| -> (String, String) {
        let cols = ex
            .elements
            .iter()
            .map(|(p, _)| table.schema().columns[*p].name.clone())
            .collect::<Vec<_>>()
            .join(", ");
        let rendered = ex
            .elements
            .iter()
            .map(|(p, _)| {
                let v = vals.get(*p).cloned().unwrap_or(Value::Null);
                match v {
                    Value::Text(s) => s.to_string(),
                    other => crate::eval::value_to_text(&other),
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        (cols, rendered)
    };
    let (cols, new_vals) = render(newr);
    let (_, old_vals) = render(oldr);
    EngineError::Unsupported(alloc::format!(
        "conflicting key value violates exclusion constraint \"{}\" \
         on table \"{child_table}\" DETAIL: Key ({cols})=({new_vals}) \
         conflicts with existing key ({cols})=({old_vals}).",
        ex.name
    ))
}

/// v7.40.0 — each engine's own sentence for a unique violation.
///
/// PostgreSQL 18.6 names the CONSTRAINT and lists the key columns beside
/// their values; MySQL 9.7.2 names the INDEX and joins the values with
/// `-`, and calls every primary key `PRIMARY` whatever the constraint
/// was declared as:
///
/// ```text
///   PG   duplicate key value violates unique constraint "dk_pkey"
///          on table "dk" DETAIL: Key (a, b)=(1, x) already exists.
///   My   Duplicate entry '1-x' for key 'dk.PRIMARY'
/// ```
///
/// Written here, where `is_primary` is known. The MySQL wire has a
/// parser for the PostgreSQL sentence as well — it covers the paths
/// that reach it from elsewhere — but that parser can only recognise a
/// primary key by SPG's generated `<table>_pkey` spelling, so a key
/// declared `CONSTRAINT pk_dk PRIMARY KEY (a)` needs this.
fn unique_violation(
    conname: &str,
    table: &str,
    cols: &[String],
    key: &[Value<'_>],
    is_primary: bool,
    mysql: bool,
) -> EngineError {
    if mysql {
        let vals = key
            .iter()
            .map(|v| match v {
                Value::Text(s) => s.to_string(),
                Value::Null => alloc::string::String::from("NULL"),
                other => crate::eval::value_to_text(other),
            })
            .collect::<Vec<_>>()
            .join("-");
        let key_name = if is_primary { "PRIMARY" } else { conname };
        return EngineError::Unsupported(alloc::format!(
            "Duplicate entry '{vals}' for key '{table}.{key_name}'"
        ));
    }
    let detail = unique_key_detail(cols, key);
    EngineError::Unsupported(alloc::format!(
        "duplicate key value violates unique constraint \"{conname}\" \
         on table \"{table}\"{detail}"
    ))
}

/// v7.39 (SQLSTATE fidelity) — PG's 23505 DETAIL body:
/// ` DETAIL: Key (a, b)=(1, x) already exists.` Appended to the main
/// message (the engine error is a single string; psql-style separate
/// DETAIL packets are a wire-layer follow-up).
fn unique_key_detail(cols: &[String], key: &[Value<'_>]) -> String {
    let vals = key
        .iter()
        .map(|v| match v {
            Value::Text(s) => s.to_string(),
            // v7.39 (round 473) — PG writes a NULL key part lowercase here:
            // `Key (a, b)=(1, null) already exists.` Measured on PG18.
            Value::Null => alloc::string::String::from("null"),
            other => crate::eval::value_to_text(other),
        })
        .collect::<Vec<_>>()
        .join(", ");
    alloc::format!(
        " DETAIL: Key ({})=({vals}) already exists.",
        cols.join(", ")
    )
}

/// v7.39 (SQLSTATE fidelity) — PG's 23503 phrasing helper: the FK
/// constraint name by PG convention plus the local-column key DETAIL.
fn fk_violation_message(
    child: &spg_storage::Table,
    child_table: &str,
    fk: &spg_storage::ForeignKeyConstraint,
    key_vals: &[&Value<'_>],
) -> String {
    let conname = crate::system_catalog::pg_fk_conname(child, fk, child_table);
    let cols = fk
        .local_columns
        .iter()
        .map(|&p| {
            child
                .schema()
                .columns
                .get(p)
                .map_or_else(|| alloc::format!("col{p}"), |c| c.name.clone())
        })
        .collect::<Vec<_>>()
        .join(", ");
    let vals = key_vals
        .iter()
        .map(|v| match v {
            Value::Text(s) => s.to_string(),
            other => crate::eval::value_to_text(other),
        })
        .collect::<Vec<_>>()
        .join(", ");
    alloc::format!(
        "insert or update on table \"{child_table}\" violates foreign key \
         constraint \"{conname}\" DETAIL: Key ({cols})=({vals}) is not present \
         in table \"{}\".",
        fk.parent_table
    )
}

/// v7.39 (SQLSTATE fidelity) — PG's parent-side 23503 phrasing:
/// `update or delete on table "p" violates foreign key constraint
/// "c_col_fkey" on table "c"` with the still-referenced key DETAIL.
fn fk_restrict_message(
    catalog: &Catalog,
    parent_name: &str,
    child: &spg_storage::Table,
    child_name: &str,
    fk: &spg_storage::ForeignKeyConstraint,
    parent_key: &[&Value<'_>],
    action: spg_storage::FkAction,
) -> String {
    let conname = crate::system_catalog::pg_fk_conname(child, fk, child_name);
    let pcols = match catalog.get(parent_name) {
        Some(parent) => fk
            .parent_columns
            .iter()
            .map(|&p| {
                parent
                    .schema()
                    .columns
                    .get(p)
                    .map_or_else(|| alloc::format!("col{p}"), |c| c.name.clone())
            })
            .collect::<Vec<_>>()
            .join(", "),
        None => "?".into(),
    };
    let vals = parent_key
        .iter()
        .map(|v| match v {
            Value::Text(s) => s.to_string(),
            other => crate::eval::value_to_text(other),
        })
        .collect::<Vec<_>>()
        .join(", ");
    // v7.39 (round 695) — PG18 distinguishes RESTRICT from NO ACTION in
    // BOTH halves of this message, and SPG had been giving NO ACTION's
    // wording for both. Measured:
    //   RESTRICT   `violates RESTRICT setting of foreign key constraint …`
    //              `… is referenced from table "…"`
    //   NO ACTION  `violates foreign key constraint …`
    //              `… is still referenced from table "…"`
    // The distinction is not cosmetic: the two differ in WHEN they fire (a
    // deferred NO ACTION is checked at commit, RESTRICT immediately), so a
    // reader who sees the wrong word draws the wrong conclusion about why.
    if matches!(action, spg_storage::FkAction::Restrict) {
        return alloc::format!(
            "update or delete on table \"{parent_name}\" violates RESTRICT \
             setting of foreign key constraint \"{conname}\" on table \"{child_name}\" \
             DETAIL: Key ({pcols})=({vals}) is referenced from table \"{child_name}\"."
        );
    }
    alloc::format!(
        "update or delete on table \"{parent_name}\" violates foreign key \
         constraint \"{conname}\" on table \"{child_name}\" \
         DETAIL: Key ({pcols})=({vals}) is still referenced from table \"{child_name}\"."
    )
}

/// v7.17.0 Phase 3.P0-45 — return a key cell folded by its column's
/// declared `Collation`. For `CaseInsensitive`, fold Text payloads to
/// ASCII lowercase (matches Phase 2.5's `*_ci` semantics: ASCII case-
/// fold only, non-ASCII bytes stay byte-wise). For `Binary` or non-Text
/// values, the cell passes through unchanged. The caller compares the
/// folded values with `==`.
fn collated_key_cell(
    v: &spg_storage::Value,
    column_position: usize,
    schema: &spg_storage::TableSchema,
    mysql: bool,
) -> spg_storage::Value<'static> {
    // v7.39 (round 364/365, M4 P2/P3) — the MySQL dialect's default
    // collation folds case AND accent, so its UNIQUE / index keys must
    // fold the same way the read path (P2) does, or a value the read
    // path treats as a duplicate could still be inserted. A binary-typed
    // column stores `Bytea`, not `Text`, so it naturally keeps both
    // byte-distinct values — matching MariaDB's VARBINARY UNIQUE.
    // v7.39 (round 370, M4 P4a) — an explicit `COLLATE utf8mb4_bin` text
    // column (stored `Binary`) is byte-wise: its UNIQUE keeps both 'a' and
    // 'A'. The folding default column stores `CaseInsensitive`, so only an
    // explicit binary column is `Binary` here and skips the fold.
    let explicit_binary = schema
        .columns
        .get(column_position)
        .is_some_and(|c| matches!(c.collation, spg_storage::Collation::Binary));
    if mysql && !explicit_binary {
        match v {
            spg_storage::Value::Text(s) => {
                return spg_storage::Value::text(spg_storage::mysql_compare_fold(s));
            }
            spg_storage::Value::BpChar(s) => {
                return spg_storage::Value::text(spg_storage::mysql_ci_fold(
                    s.trim_end_matches(' '),
                ));
            }
            _ => return v.clone().into_owned(),
        }
    }
    match (v, schema.columns.get(column_position).map(|c| c.collation)) {
        (spg_storage::Value::Text(s), Some(spg_storage::Collation::CaseInsensitive)) => {
            spg_storage::Value::text(s.to_ascii_lowercase())
        }
        _ => v.clone().into_owned(),
    }
}

/// v7.9.29 — `true` iff `v` counts as a truthy SQL value for a
/// WHERE-style predicate. NULL → false (three-valued logic
/// collapses to "skip this row" for index inclusion). Numeric
/// non-zero, BIGINT non-zero, TINYINT non-zero, BOOLEAN true → true.
/// Everything else (strings, vectors, JSON, …) is not a valid
/// predicate result and surfaces as `false` so a malformed
/// predicate degrades to "row not in index" rather than panicking.
fn predicate_truthy(v: &spg_storage::Value) -> bool {
    use spg_storage::Value as V;
    match v {
        V::Bool(b) => *b,
        V::Int(n) => *n != 0,
        V::BigInt(n) => *n != 0,
        V::SmallInt(n) => *n != 0,
        _ => false,
    }
}

/// v7.9.29 — at CREATE UNIQUE INDEX time, scan the table's
/// committed rows for pre-existing duplicates. If any pair of rows
/// matches the predicate AND has the same index key, refuse to
/// create the index so the user fixes the data before retrying.
pub(crate) fn check_existing_unique_violation(
    idx: &spg_storage::Index,
    schema: &spg_storage::TableSchema,
    rows: &[spg_storage::Row<'static>],
    mysql: bool,
) -> Result<(), EngineError> {
    let predicate_expr = match idx.partial_predicate.as_deref() {
        Some(s) => Some(spg_sql::parser::parse_expression(s).map_err(|e| {
            EngineError::Unsupported(alloc::format!(
                "stored partial predicate {s:?} failed to re-parse: {e:?}"
            ))
        })?),
        None => None,
    };
    let ctx = eval::EvalContext::new(&schema.columns, None);
    let key_positions = unique_key_positions(idx);
    let mut seen: alloc::vec::Vec<alloc::vec::Vec<spg_storage::Value<'static>>> =
        alloc::vec::Vec::new();
    for row in rows {
        if let Some(expr) = &predicate_expr {
            let v = eval::eval_expr(expr, row, &ctx).map_err(|e| {
                EngineError::Unsupported(alloc::format!(
                    "evaluating UNIQUE INDEX predicate against existing row: {e:?}"
                ))
            })?;
            if !predicate_truthy(&v) {
                continue;
            }
        }
        let key: alloc::vec::Vec<spg_storage::Value<'static>> = key_positions
            .iter()
            .map(|&p| {
                let v = row
                    .values
                    .get(p)
                    .cloned()
                    .unwrap_or(spg_storage::Value::Null);
                collated_key_cell(&v, p, schema, mysql)
            })
            .collect();
        // v7.39 (read01 round 52) — NULLS NOT DISTINCT keeps NULL keys in the
        // check, so CREATE UNIQUE INDEX … NULLS NOT DISTINCT over two all-NULL
        // rows is rejected (PG: "could not create unique index").
        if !idx.nulls_not_distinct && key.iter().any(|v| matches!(v, spg_storage::Value::Null)) {
            continue;
        }
        if seen.iter().any(|other| *other == key) {
            // v7.39 (read01 round 52) — PG wording (23505 at the wire).
            return Err(EngineError::Unsupported(alloc::format!(
                "could not create unique index {:?}",
                idx.name
            )));
        }
        seen.push(key);
    }
    Ok(())
}

/// v7.9.29 — full key tuple for a UNIQUE INDEX (leading +
/// extra positions). For single-column indexes this is just
/// `[column_position]`.
pub(crate) fn unique_key_positions(idx: &spg_storage::Index) -> alloc::vec::Vec<usize> {
    let mut out = alloc::vec::Vec::with_capacity(1 + idx.extra_column_positions.len());
    out.push(idx.column_position);
    out.extend_from_slice(&idx.extra_column_positions);
    out
}

/// v7.9.29 — at INSERT time, walk every `is_unique` index on the
/// target table. For each, eval the index's optional predicate
/// against (a) the candidate row and (b) every committed row plus
/// earlier batch rows; only rows where the predicate is truthy
/// participate. A duplicate key among predicate-matching rows is a
/// uniqueness violation. NULL keys lift the row out of the check
/// (matching PG's "UNIQUE allows multiple NULLs" semantics).
pub(crate) fn enforce_unique_index_inserts(
    catalog: &Catalog,
    table_name: &str,
    rows: &[alloc::vec::Vec<spg_storage::Value<'static>>],
    mysql: bool,
    live: &spg_storage::snapshot::Snapshot,
) -> Result<(), EngineError> {
    // 9.0.3 — see `enforce_uniqueness_inserts`: an empty batch.
    if rows.is_empty() {
        return Ok(());
    }
    let table = catalog.get(table_name).ok_or_else(|| {
        EngineError::Storage(StorageError::TableNotFound {
            name: table_name.into(),
        })
    })?;
    let schema = table.schema();
    let ctx = eval::EvalContext::new(&schema.columns, None);
    for idx in table.indices() {
        if !idx.is_unique {
            continue;
        }
        let keyer = UniqueIndexKeyer::new(idx, schema, mysql)?;
        let expr_key = keyer.expr_key.as_ref();
        let key_col_names = keyer.key_col_names();
        let key_of = |values: &[spg_storage::Value<'static>]| keyer.key_of(values);
        let participates = |values: &[spg_storage::Value<'static>]| keyer.participates(values);
        // v7.38.16 — and so is an expression index, now that its B-tree
        // holds the expression's own values. Same trade as the plain
        // case below: one descent per batch row instead of one pass over
        // the table per batch row.
        if let Some(expr) = expr_key
            && idx.partial_predicate.is_none()
            && !idx.nulls_not_distinct
            && !mysql
            && matches!(idx.kind, spg_storage::IndexKind::BTree(_))
            && table.expr_index_is_complete(&idx.name)
        {
            // Keyed by the encoded value, as the plain path is: `IndexKey`
            // is ordered, not hashed.
            let mut batch_seen: hashbrown::HashSet<alloc::string::String> =
                hashbrown::HashSet::with_capacity(rows.len());
            let mut probe_ok = true;
            for row_values in rows.iter() {
                let tmp_row = spg_storage::Row {
                    values: row_values.clone(),
                };
                let v = eval::eval_expr(expr, &tmp_row, &ctx).map_err(|e| {
                    EngineError::Unsupported(alloc::format!(
                        "UNIQUE INDEX {:?} expression eval: {e:?}",
                        idx.name
                    ))
                })?;
                // A NULL key exempts the row, exactly as a NULL column
                // value does under NULLS DISTINCT.
                if v.is_null() {
                    continue;
                }
                let Some(ik) = spg_storage::IndexKey::from_value(&v) else {
                    // A value with no key cannot be probed for; let the
                    // O(table) pass below settle this index.
                    probe_ok = false;
                    break;
                };
                if !batch_seen.insert(aggregate::encode_key(core::slice::from_ref(&v)))
                    || probe_expr_key_conflict(table, idx, &ik, live).is_some()
                {
                    return Err(unique_violation(
                        &idx.name,
                        table_name,
                        &key_col_names,
                        &[v],
                        false,
                        mysql,
                    ));
                }
            }
            if probe_ok {
                continue;
            }
        }
        // v7.39 (round 166, attack A2) — a plain (non-expression,
        // non-partial) unique index IS its own probe btree: check each
        // batch row via lookup_eq instead of folding the whole table.
        // Same qualification rules as the constraint path (A1).
        // v7.40.10 — and not a locale-collated index.
        //
        // Its B-tree is keyed by ICU sort keys the engine produces, so a
        // probe built from the RAW value asks a question those keys
        // cannot answer, and the empty answer reads as "no conflict".
        // A single-column `CREATE UNIQUE INDEX` on a text column
        // therefore accepted duplicates, silently and persistently, on
        // the collation SPG ships — while `indisunique` read true, the
        // creation-time duplicate check refused, and two duplicates in
        // ONE statement were refused by the batch set beside this probe.
        // Only rows already committed slipped through.
        //
        // 9.0.3 — the question is now asked in the tree's own key space
        // (`unique_probe_key`): the value's sort key, once the tree is
        // filled. That answers it; declining the tree instead sent every
        // text unique index on a shipped image down the O(table) fold
        // below, one whole-table pass per inserted row. The fold remains
        // for a tree that cannot be probed yet.
        if !idx.has_expression_part()
            && idx.partial_predicate.is_none()
            && !idx.nulls_not_distinct
            && matches!(idx.kind, spg_storage::IndexKind::BTree(_))
        {
            let positions = unique_key_positions(idx);
            let schema_ok = !mysql
                && positions.iter().all(|&i| {
                    schema.columns.get(i).is_some_and(|c| {
                        !matches!(c.collation, spg_storage::Collation::CaseInsensitive)
                    })
                })
                && schema
                    .columns
                    .get(idx.column_position)
                    .is_some_and(|c| indexkeyable_type(&c.ty));
            if schema_ok {
                let fold =
                    |values: &[spg_storage::Value<'static>]| -> Vec<spg_storage::Value<'static>> {
                        positions
                            .iter()
                            .map(|&p| {
                                let v = values.get(p).cloned().unwrap_or(spg_storage::Value::Null);
                                collated_key_cell(&v, p, schema, mysql)
                            })
                            .collect()
                    };
                let mut batch_seen: hashbrown::HashSet<String> =
                    hashbrown::HashSet::with_capacity(rows.len());
                let mut probe_ok = true;
                for row_values in rows.iter() {
                    let key = fold(row_values);
                    if key.iter().any(|v| matches!(v, spg_storage::Value::Null)) {
                        continue;
                    }
                    let leading = row_values
                        .get(idx.column_position)
                        .cloned()
                        .unwrap_or(spg_storage::Value::Null);
                    let Some(ik) =
                        unique_probe_key(table, idx, idx.column_position, mysql, &leading)
                    else {
                        probe_ok = false;
                        break;
                    };
                    if !batch_seen.insert(aggregate::encode_key(&key))
                        || probe_key_conflict(table, idx, &ik, &key, &fold, live).is_some()
                    {
                        // v7.39 (round 473) — a unique INDEX is a unique
                        // constraint to a client, and PG gives it the same
                        // DETAIL a table constraint gets. This path had none.
                        return Err(unique_violation(
                            &idx.name,
                            table_name,
                            &key_col_names,
                            &key,
                            false,
                            mysql,
                        ));
                    }
                }
                if probe_ok {
                    continue;
                }
            }
        }
        // 9.0.0 — a key that mixes columns and expressions (`(p, lower(e))`,
        // `(lower(a), b)`). Its B-tree is keyed by the LEADING part only,
        // which makes it a candidate filter: descend on the leading part's
        // value, then compare each live candidate's whole key through the
        // keyer. Without this such an index took the whole-table fold below
        // on every statement.
        if idx.has_expression_part()
            && keyer.expr_key.is_none()
            && idx.partial_predicate.is_none()
            && !idx.nulls_not_distinct
            && !mysql
            && matches!(idx.kind, spg_storage::IndexKind::BTree(_))
            && (idx.expression.is_none() || table.expr_index_is_complete(&idx.name))
            && table.index_collation(idx).is_none()
        {
            let mut batch_seen: hashbrown::HashSet<alloc::string::String> =
                hashbrown::HashSet::with_capacity(rows.len());
            let mut probe_ok = true;
            for row_values in rows.iter() {
                let key = key_of(row_values)?;
                if key.iter().any(|v| matches!(v, spg_storage::Value::Null)) {
                    continue;
                }
                let Some(lead) = spg_storage::IndexKey::from_value(&key[0]) else {
                    probe_ok = false;
                    break;
                };
                let encoded = aggregate::encode_key(&key);
                if !batch_seen.insert(encoded.clone())
                    || probe_parts_conflict(table, idx, &keyer, &lead, &encoded, live)?.is_some()
                {
                    return Err(unique_violation(
                        &idx.name,
                        table_name,
                        &key_col_names,
                        &key,
                        false,
                        mysql,
                    ));
                }
            }
            if probe_ok {
                continue;
            }
        }
        // v7.29 (mailrs round-23b) — set-based: one O(table) pass
        // (predicate evaluated once per existing row instead of once
        // per row PAIR), then probe per batch row. The previous
        // nested scans made bulk import O(n²).
        crate::bump_counter!(crate::constraints::UNIQ_TABLE_FOLDS);
        let mut seen: hashbrown::HashSet<String> =
            hashbrown::HashSet::with_capacity(table.rows().len() + rows.len());
        for (row_idx, prow) in table.rows().iter().enumerate() {
            // v7.37.15 (Phase C.3) — skip gate-on tombstones so a
            // re-insert of a freed key succeeds. See the twin guard in
            // `enforce_uniqueness_inserts`; `is_deleted()` is never true
            // under the default gate (physical delete), so the gate-off
            // path is byte-for-byte unchanged.
            if !table.is_row_visible(row_idx, live) {
                continue;
            }
            if !participates(&prow.values)? {
                continue;
            }
            let key = key_of(&prow.values)?;
            // v7.39 (read01 round 52) — NULLS NOT DISTINCT keeps NULL keys in
            // the uniqueness check (PG 15+); the default exempts them.
            if !idx.nulls_not_distinct && key.iter().any(|v| matches!(v, spg_storage::Value::Null))
            {
                continue;
            }
            seen.insert(aggregate::encode_key(&key));
        }
        for (batch_idx, row_values) in rows.iter().enumerate() {
            if !participates(row_values)? {
                continue;
            }
            let key = key_of(row_values)?;
            if !idx.nulls_not_distinct && key.iter().any(|v| matches!(v, spg_storage::Value::Null))
            {
                continue;
            }
            if !seen.insert(aggregate::encode_key(&key)) {
                // v7.39 (SQLSTATE fidelity) — a unique INDEX is a unique
                // constraint to clients; same PG 23505 phrasing.
                return Err(unique_violation(
                    &idx.name,
                    table_name,
                    &key_col_names,
                    &key,
                    false,
                    mysql,
                ));
            }
        }
    }
    Ok(())
}

/// 8.0.3 — how one unique INDEX turns a row into its key, and whether the
/// row is in the index at all. One implementation, two callers: the
/// statement- and commit-time uniqueness check below, and
/// `unique_wait`, which asks the same question about ANOTHER
/// transaction's uncommitted rows. A second copy of this is how a
/// collated or expression key would come to agree in one place and not
/// the other.
pub(crate) struct UniqueIndexKeyer<'a> {
    idx: &'a spg_storage::Index,
    schema: &'a spg_storage::TableSchema,
    mysql: bool,
    ctx: eval::EvalContext<'a>,
    /// The key when it is exactly ONE expression — the shape whose B-tree
    /// holds the whole key and can answer a probe by itself.
    pub(crate) expr_key: Option<spg_sql::ast::Expr>,
    predicate: Option<spg_sql::ast::Expr>,
    /// 9.0.0 — every key part, leading first.
    parts: alloc::vec::Vec<KeyerPart>,
}

/// 9.0.0 — how one key part is read off a row.
enum KeyerPart {
    Column(usize),
    Expression(spg_sql::ast::Expr, alloc::string::String),
}

impl<'a> UniqueIndexKeyer<'a> {
    pub(crate) fn new(
        idx: &'a spg_storage::Index,
        schema: &'a spg_storage::TableSchema,
        mysql: bool,
    ) -> Result<Self, EngineError> {
        // Re-parse the predicate once per index per batch.
        let predicate = match idx.partial_predicate.as_deref() {
            Some(s) => Some(spg_sql::parser::parse_expression(s).map_err(|e| {
                EngineError::Unsupported(alloc::format!(
                    "UNIQUE INDEX {:?} predicate {s:?} failed to re-parse: {e:?}",
                    idx.name
                ))
            })?),
            None => None,
        };
        // v7.38 (read01 U1) — an expression part carries its key as a
        // parseable expression, not a column position; re-parse once per
        // batch and evaluate per row.
        //
        // 9.0.0 — for EVERY part. Only the leading one was read, so
        // `UNIQUE (lower(a), b)` keyed on `lower(a)` alone: after `('A', 1)`
        // PostgreSQL 18.6 accepts `('a', 2)` and SPG refused it, naming
        // `Key (lower(a))=(a)`.
        let mut parts = alloc::vec::Vec::with_capacity(1 + idx.extra_column_positions.len());
        for part in crate::index_def::key_parts(idx) {
            parts.push(match part {
                crate::index_def::KeyPart::Column(p) => KeyerPart::Column(p),
                crate::index_def::KeyPart::Expression(src) => KeyerPart::Expression(
                    spg_sql::parser::parse_expression(src).map_err(|e| {
                        EngineError::Unsupported(alloc::format!(
                            "UNIQUE INDEX {:?} expression {src:?} failed to re-parse: {e:?}",
                            idx.name
                        ))
                    })?,
                    alloc::string::String::from(src),
                ),
            });
        }
        let expr_key = match parts.as_slice() {
            [KeyerPart::Expression(e, _)] => Some(e.clone()),
            _ => None,
        };
        Ok(Self {
            idx,
            schema,
            mysql,
            ctx: eval::EvalContext::new(&schema.columns, None),
            expr_key,
            predicate,
            parts,
        })
    }

    /// v7.39 (round 473) — the key's part names, for the 23505 DETAIL. An
    /// expression part reports the expression, as PG does:
    /// `Key (lower(a), b)=(a, 1)`.
    pub(crate) fn key_col_names(&self) -> alloc::vec::Vec<alloc::string::String> {
        self.parts
            .iter()
            .map(|part| match part {
                KeyerPart::Column(p) => self
                    .schema
                    .columns
                    .get(*p)
                    .map_or_else(|| alloc::format!("col{p}"), |c| c.name.clone()),
                KeyerPart::Expression(_, src) => src.clone(),
            })
            .collect()
    }

    pub(crate) fn key_of(
        &self,
        values: &[spg_storage::Value<'static>],
    ) -> Result<alloc::vec::Vec<spg_storage::Value<'static>>, EngineError> {
        let mut row: Option<spg_storage::Row<'static>> = None;
        let mut out = alloc::vec::Vec::with_capacity(self.parts.len());
        for part in &self.parts {
            out.push(match part {
                KeyerPart::Column(p) => {
                    let v = values.get(*p).cloned().unwrap_or(spg_storage::Value::Null);
                    collated_key_cell(&v, *p, self.schema, self.mysql)
                }
                KeyerPart::Expression(expr, _) => {
                    let r = row.get_or_insert_with(|| spg_storage::Row {
                        values: values.to_vec(),
                    });
                    eval::eval_expr(expr, r, &self.ctx).map_err(|e| {
                        EngineError::Unsupported(alloc::format!(
                            "UNIQUE INDEX {:?} expression eval: {e:?}",
                            self.idx.name
                        ))
                    })?
                }
            });
        }
        Ok(out)
    }

    pub(crate) fn participates(
        &self,
        values: &[spg_storage::Value<'static>],
    ) -> Result<bool, EngineError> {
        let Some(expr) = &self.predicate else {
            return Ok(true);
        };
        let tmp_row = spg_storage::Row {
            values: values.to_vec(),
        };
        let v = eval::eval_expr(expr, &tmp_row, &self.ctx).map_err(|e| {
            EngineError::Unsupported(alloc::format!(
                "UNIQUE INDEX {:?} predicate eval: {e:?}",
                self.idx.name
            ))
        })?;
        Ok(predicate_truthy(&v))
    }

    /// 9.2.0 — the index this keys, for naming a claim on one of its keys.
    pub(crate) fn index_name(&self) -> &str {
        &self.idx.name
    }

    /// 9.2.0 — can an UPDATE that changed only `changed` move a row's key
    /// in this index, or move a row into it? Conservative: an expression
    /// part or a partial predicate always can.
    pub(crate) fn could_change(&self, changed: &hashbrown::HashSet<usize>) -> bool {
        self.predicate.is_some()
            || self.parts.iter().any(|p| match p {
                KeyerPart::Column(c) => changed.contains(c),
                KeyerPart::Expression(..) => true,
            })
    }

    /// The encoded key this row claims in the index, or `None` when the
    /// row is outside the index or its key sits out of the uniqueness
    /// rule (a NULL under the default NULLS DISTINCT).
    pub(crate) fn claimed_key(
        &self,
        values: &[spg_storage::Value<'static>],
    ) -> Result<Option<alloc::string::String>, EngineError> {
        if !self.participates(values)? {
            return Ok(None);
        }
        let key = self.key_of(values)?;
        if !self.idx.nulls_not_distinct && key.iter().any(|v| matches!(v, spg_storage::Value::Null))
        {
            return Ok(None);
        }
        Ok(Some(aggregate::encode_key(&key)))
    }
}

/// A row's key under a UNIQUE / PRIMARY KEY constraint, each cell folded
/// through the column's collation. The one fold both the uniqueness check
/// and `unique_wait` use.
pub(crate) fn uniqueness_constraint_fold(
    uc: &spg_storage::UniquenessConstraint,
    schema: &spg_storage::TableSchema,
    mysql: bool,
    values: &[Value<'static>],
) -> Vec<Value<'static>> {
    uc.columns
        .iter()
        .map(|&i| {
            let v = values.get(i).cloned().unwrap_or(Value::Null);
            collated_key_cell(&v, i, schema, mysql)
        })
        .collect()
}

/// 8.0.3 — the encoded key a row claims under a UNIQUE / PRIMARY KEY
/// constraint, folded the way `enforce_uniqueness_inserts` folds it, or
/// `None` when a NULL takes the row out of the rule.
pub(crate) fn uniqueness_constraint_claimed_key(
    uc: &spg_storage::UniquenessConstraint,
    schema: &spg_storage::TableSchema,
    mysql: bool,
    values: &[Value<'static>],
) -> Option<alloc::string::String> {
    let key = uniqueness_constraint_fold(uc, schema, mysql, values);
    if key.iter().any(|v| matches!(v, Value::Null)) && !uc.nulls_not_distinct {
        return None;
    }
    Some(aggregate::encode_key(&key))
}

/// v7.38 (read01 U1) — UPDATE-time uniqueness enforcement. INSERT has
/// `enforce_uniqueness_inserts` + `enforce_unique_index_inserts`, but the
/// UPDATE path checked FK / CHECK / NOT NULL and silently skipped every
/// UNIQUE constraint and unique index — so an UPDATE could move a row onto
/// a key another row already holds (`UPDATE t SET x=1 WHERE x=2` with a
/// second row at `x=1`, or `UPDATE t SET email='A' ...` colliding on
/// `lower(email)`). PG rejects these; SPG now does too.
///
/// `planned` is the update batch as `(row_position, new_values)`. The key
/// difference from the INSERT check is that the pre-image of every updated
/// row must be *excluded* from the "existing keys" set — otherwise a row
/// whose key is unchanged would collide with its own old key, and a valid
/// key swap would false-positive. So the existing-key scan skips the
/// updated positions, then the new values probe against the remainder and
/// against each other.
///
/// `changed_cols` is the set of column positions the UPDATE may have
/// altered (SET targets + ON UPDATE overrides + stored-generated columns).
/// A UNIQUE constraint or plain unique index whose key columns are all
/// untouched cannot gain a new duplicate, so it is skipped — this keeps a
/// hot `UPDATE … WHERE id=$1 SET non_key=…` off the O(table) scan.
/// Expression / partial indexes may depend on any column, so they are
/// always checked when present.
///
/// The check models PG's non-deferrable (immediate) semantics: it seeds a
/// key set from every current row, then replays each update as
/// remove-old-key + insert-new-key. Inserting a key that is still present
/// is a violation — so a straight duplicate, a two-row swap
/// (`SET x = CASE …`), and a shift (`SET x = x + 1` over adjacent keys)
/// are all rejected exactly as PG rejects them, while a row whose key is
/// unchanged, or reassigned to a genuinely free value, passes.
///
/// v7.39 (round 166, attack A3) — probe-based twin of the UPDATE
/// `replay` closure: instead of seeding a HashSet from the whole table,
/// membership(k) is modelled as `(table \ removed) ∪ added` with the
/// table part answered by a btree probe. Semantically identical to the
/// fold replay (same key function, same ordering); returns Ok(false)
/// when an unprobeable value forces the caller back onto the fold path.
#[allow(clippy::too_many_lines)]
fn probe_replay(
    table: &spg_storage::Table,
    idx: &spg_storage::Index,
    // r1018 — the key column the caller's chooser settled on. Not
    // necessarily `columns[0]`: see `uc_probe_choice`.
    probe_col: usize,
    columns: &[usize],
    planned: &[(usize, Vec<Value<'static>>)],
    schema: &spg_storage::TableSchema,
    key_str: &KeyStrFn<'_>,
    on_conflict: &dyn Fn(usize) -> EngineError,
    mysql: bool,
    live: &spg_storage::snapshot::Snapshot,
) -> Result<bool, EngineError> {
    let fold = |values: &[Value<'static>]| -> Vec<Value<'static>> {
        columns
            .iter()
            .map(|&i| {
                let v = values.get(i).cloned().unwrap_or(Value::Null);
                collated_key_cell(&v, i, schema, mysql)
            })
            .collect()
    };
    let mut added: hashbrown::HashSet<String> = hashbrown::HashSet::new();
    let mut removed: hashbrown::HashSet<String> = hashbrown::HashSet::new();
    for (pos, new_vals) in planned {
        let old_key = match table.rows().get(*pos) {
            Some(r) => key_str(&r.values)?,
            None => None,
        };
        let new_key = key_str(new_vals)?;
        if old_key == new_key {
            continue;
        }
        if let Some(ok) = old_key {
            if !added.remove(&ok) {
                removed.insert(ok);
            }
        }
        if let Some(nk) = new_key {
            if added.contains(&nk) {
                return Err(on_conflict(*pos));
            }
            if !removed.contains(&nk) {
                let key_vec = fold(new_vals);
                let leading = new_vals.get(probe_col).cloned().unwrap_or(Value::Null);
                let Some(ik) = unique_probe_key(table, idx, probe_col, mysql, &leading) else {
                    return Ok(false);
                };
                if let Some(ri) = probe_key_conflict(table, idx, &ik, &key_vec, &fold, live)
                    && ri != *pos
                {
                    return Err(on_conflict(*pos));
                }
            }
            added.insert(nk);
        }
    }
    Ok(true)
}

pub(crate) fn enforce_unique_updates(
    catalog: &Catalog,
    table_name: &str,
    planned: &[(usize, Vec<Value<'static>>)],
    changed_cols: &hashbrown::HashSet<usize>,
    // Per PK/UNIQUE constraint, in order: deferred right now, so COMMIT
    // checks it instead.
    deferred: &[bool],
    mysql: bool,
    live: &spg_storage::snapshot::Snapshot,
) -> Result<(), EngineError> {
    if planned.is_empty() {
        return Ok(());
    }
    let table = catalog.get(table_name).ok_or_else(|| {
        EngineError::Storage(StorageError::TableNotFound {
            name: table_name.into(),
        })
    })?;
    let schema = table.schema();

    // Seed the key set from all current rows, then replay each update as
    // remove-old + insert-new; `key_str` returns None for a row that isn't
    // in the index (NULL key, or partial-predicate false) so it neither
    // seeds nor conflicts.
    let replay = |key_str: &KeyStrFn<'_>,
                  on_conflict: &dyn Fn(usize) -> EngineError|
     -> Result<(), EngineError> {
        let mut index: hashbrown::HashSet<String> =
            hashbrown::HashSet::with_capacity(table.rows().len());
        for (row_idx, prow) in table.rows().iter().enumerate() {
            if !table.is_row_visible(row_idx, live) {
                continue;
            }
            if let Some(k) = key_str(&prow.values)? {
                index.insert(k);
            }
        }
        for (pos, new_vals) in planned {
            let old_key = match table.rows().get(*pos) {
                Some(r) => key_str(&r.values)?,
                None => None,
            };
            let new_key = key_str(new_vals)?;
            if old_key == new_key {
                continue; // key unchanged (incl. both absent) — no effect
            }
            if let Some(ok) = &old_key {
                index.remove(ok);
            }
            if let Some(nk) = new_key
                && !index.insert(nk)
            {
                return Err(on_conflict(*pos));
            }
        }
        Ok(())
    };

    // ── composite / column UNIQUE + PRIMARY KEY constraints ──
    for (ui, uc) in schema.uniqueness_constraints.iter().enumerate() {
        if !uc.columns.iter().any(|c| changed_cols.contains(c))
            || deferred.get(ui).copied().unwrap_or(false)
        {
            continue;
        }
        let key_str = |values: &[Value<'static>]| -> Result<Option<String>, EngineError> {
            let key: Vec<Value<'static>> = uc
                .columns
                .iter()
                .map(|&i| {
                    let v = values.get(i).cloned().unwrap_or(Value::Null);
                    collated_key_cell(&v, i, schema, mysql)
                })
                .collect();
            if key.iter().any(|v| matches!(v, Value::Null)) && !uc.nulls_not_distinct {
                return Ok(None);
            }
            Ok(Some(aggregate::encode_key(&key)))
        };
        let on_conflict = |pos: usize| -> EngineError {
            // v7.39 (SQLSTATE fidelity) — PG's 23505 phrasing (see the
            // INSERT-path twin above).
            // 9.2.0 — the constraint's own name: a declared one was
            // reported as the synthesised `<table>_<cols>_key`.
            let conname = crate::system_catalog::pg_unique_conname(table, uc, table_name);
            // 8.0.2 — it DOES have a key DETAIL to give.
            //
            // `pos` is the row being updated and `planned` carries its
            // new values, so both halves of PostgreSQL's sentence are
            // in scope here. They were passed as two empty slices, and
            // the shared helper renders that as:
            //
            //   PG 18.6    DETAIL:  Key (k)=(a) already exists.
            //   SPG 8.0.1  DETAIL:  Key ()=() already exists.
            //
            // Which names neither the column that collided nor the
            // value that collided with it. Found by diffing an
            // UPDATE-onto-an-existing-key case against PG 18.6 while
            // sweeping for sentori's §3.22 siblings; they did not
            // report it.
            //
            // The RAW new values, not the collation-folded ones: PG
            // reports what the statement asked to store.
            let names: Vec<String> = uc
                .columns
                .iter()
                .filter_map(|&i| schema.columns.get(i).map(|c| c.name.clone()))
                .collect();
            let key: Vec<Value<'static>> = planned
                .iter()
                .find(|(p, _)| *p == pos)
                .map(|(_, v)| {
                    uc.columns
                        .iter()
                        .map(|&i| v.get(i).cloned().unwrap_or(Value::Null))
                        .collect()
                })
                .unwrap_or_default();
            unique_violation(&conname, table_name, &names, &key, uc.is_primary_key, mysql)
        };
        // v7.39 (round 166, attack A3) — probe path first.
        // r1018 — same chooser as the insert path: the probe descends on
        // whichever key column discriminates, and declines to the fold when
        // none of them beats it.
        let sample = planned.iter().map(|(_, v)| v.as_slice()).find(|v| {
            !uc.columns
                .iter()
                .any(|&i| matches!(v.get(i), Some(Value::Null) | None))
        });
        if let Some((probe_col, pidx)) = uc_probe_choice(
            table,
            &uc.columns,
            uc.nulls_not_distinct,
            mysql,
            sample,
            planned.len(),
        ) && probe_replay(
            table,
            pidx,
            probe_col,
            &uc.columns,
            planned,
            schema,
            &key_str,
            &on_conflict,
            mysql,
            live,
        )? {
            continue;
        }
        replay(&key_str, &on_conflict)?;
    }

    // ── CREATE UNIQUE INDEX (incl. expression / partial) ──
    let ctx = eval::EvalContext::new(&schema.columns, None);
    for idx in table.indices() {
        if !idx.is_unique {
            continue;
        }
        let is_expr_or_partial = idx.expression.is_some() || idx.partial_predicate.is_some();
        let key_positions = unique_key_positions(idx);
        // A plain unique index whose key columns are untouched can't gain
        // a duplicate; an expression/partial index may read any column.
        if !is_expr_or_partial && !key_positions.iter().any(|c| changed_cols.contains(c)) {
            continue;
        }
        // 8.0.3 — the shared keyer, not a third copy of it. The copy that
        // stood here also dropped a NULL-bearing key under NULLS NOT
        // DISTINCT, which the insert path does not.
        let keyer = UniqueIndexKeyer::new(idx, schema, mysql)?;
        let key_str = |values: &[Value<'static>]| keyer.claimed_key(values);
        // 8.0.3 — PostgreSQL's 23505 for a unique INDEX, as the insert path
        // and the constraint section above already give. This read
        // `UNIQUE INDEX "i" violation on "t": UPDATE of row #1 duplicates
        // an existing key`, which named a row number no client can use and
        // neither the key nor its value.
        let key_names = keyer.key_col_names();
        let on_conflict = |pos: usize| -> EngineError {
            let key = planned
                .iter()
                .find(|(p, _)| *p == pos)
                .and_then(|(_, v)| keyer.key_of(v).ok())
                .unwrap_or_default();
            unique_violation(&idx.name, table_name, &key_names, &key, false, mysql)
        };
        // v7.39 (round 166, attack A3) — a plain unique index probes its
        // own btree (expression / partial / NULLS-NOT-DISTINCT / collated
        // shapes stay on the fold replay).
        // r1018 — this used to descend on `idx.column_position`, the index's
        // own leading column, which has the same blind spot the insert path
        // had: a unique index over (scope, id) probes the scope and walks
        // every row sharing it. The chooser subsumes the dialect, collation,
        // NULLS-NOT-DISTINCT and indexkeyable guards that stood here, and
        // adds the two this path was missing — pick the key column that
        // discriminates, and decline to the fold when none does.
        let sample = planned.iter().map(|(_, v)| v.as_slice()).find(|v| {
            !key_positions
                .iter()
                .any(|&i| matches!(v.get(i), Some(Value::Null) | None))
        });
        if !is_expr_or_partial
            && matches!(idx.kind, spg_storage::IndexKind::BTree(_))
            && let Some((probe_col, pidx)) = uc_probe_choice(
                table,
                &key_positions,
                idx.nulls_not_distinct,
                mysql,
                sample,
                planned.len(),
            )
            && probe_replay(
                table,
                pidx,
                probe_col,
                &key_positions,
                planned,
                schema,
                &key_str,
                &on_conflict,
                mysql,
                live,
            )?
        {
            continue;
        }
        replay(&key_str, &on_conflict)?;
    }
    Ok(())
}

/// v7.13.0 — `UPDATE OF cols` filter helper (mailrs round-5 G7).
/// Returns `true` when at least one of `filter_cols` has a
/// different value in `new_row` vs `old_row`. Column lookup is
/// case-insensitive against `schema_cols`; unknown filter columns
/// are treated as "not changed" (the trigger therefore won't
/// fire on them — surfacing a parse-time error would be too
/// strict for catalog reloads where the schema may have drifted).
pub(crate) fn any_column_changed(
    filter_cols: &[String],
    schema_cols: &[ColumnSchema],
    old_row: &Row<'static>,
    new_row: &Row<'static>,
) -> bool {
    for col_name in filter_cols {
        let Some(pos) = schema_cols
            .iter()
            .position(|c| c.name.eq_ignore_ascii_case(col_name))
        else {
            continue;
        };
        let old_v = old_row.values.get(pos);
        let new_v = new_row.values.get(pos);
        if old_v != new_v {
            return true;
        }
    }
    false
}

/// v7.39 (read01 round 117) — PG's "Failing row contains (...)" tuple text,
/// shared by the 23514 (CHECK) and 23502 (NOT NULL) DETAIL lines. Each cell is
/// rendered as PG prints it in a row constructor: a JSON `null` → `null`, text
/// verbatim (unquoted, commas and all), everything else via `value_to_text`.
pub(crate) fn format_failing_row(row_values: &[Value<'static>]) -> String {
    row_values
        .iter()
        .map(|v| match v {
            Value::Null => "null".to_string(),
            Value::Text(s) => s.to_string(),
            other => crate::eval::value_to_text(other),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// v7.39 (read01 round 117) — PG's 23502 NOT NULL check over a batch of
/// fully-assembled rows (defaults / generated columns already applied).
/// Raised PRE-WRITE alongside the FK / CHECK guards, so a violating row aborts
/// the whole statement before any row is written (no partial rows) and carries
/// PG's `DETAIL: Failing row contains (...)`. Nullability is the schema's own
/// per-column flag — the same one the storage insert path checks — so this is a
/// pre-write mirror with the row context, not a second policy.
pub(crate) fn enforce_not_null(
    catalog: &Catalog,
    table_name: &str,
    rows: &[alloc::vec::Vec<Value<'static>>],
) -> Result<(), EngineError> {
    let table = catalog.get(table_name).ok_or_else(|| {
        EngineError::Storage(StorageError::TableNotFound {
            name: table_name.into(),
        })
    })?;
    let cols = &table.schema().columns;
    for row in rows {
        for (val, col) in row.iter().zip(cols) {
            if val.is_null() && !col.nullable {
                // v7.39 (round 220) — a NOT NULL that comes from the
                // column's DOMAIN reports PG's domain wording, not the
                // column-level 23502 form.
                if let Some(dname) = &col.user_domain_type
                    && catalog
                        .domain_types()
                        .get(dname)
                        .is_some_and(|d| !d.nullable)
                {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "domain {dname} does not allow null values"
                    )));
                }
                return Err(EngineError::Unsupported(alloc::format!(
                    "null value in column \"{}\" of relation \"{table_name}\" \
                     violates not-null constraint DETAIL: Failing row contains ({}).",
                    col.name,
                    format_failing_row(row)
                )));
            }
        }
    }
    Ok(())
}

/// v7.13.0 — evaluate every CHECK predicate on the schema against
/// each candidate row. Mirrors PG semantics: a `false` result
/// rejects the mutation; a NULL result *passes* (CHECK rejects
/// only on definite-false, not on unknown). mailrs round-5 G3.
/// 9.1.1 — a CHECK's source text, parsed once per thread.
///
/// `enforce_check_constraints` re-parsed every CHECK of the table — and
/// of every domain its columns use — from its SQL text on every INSERT
/// and UPDATE, before evaluating a single row. A parse is a pure
/// function of the text, so the text is the whole key: nothing about a
/// cached entry can go stale, and an `ALTER` that changes a constraint
/// changes its text and therefore misses. Bounded, and cleared whole
/// when full — the population is the CHECK texts in use, which is small.
#[cfg(feature = "std")]
fn parse_check_cached(src: &str) -> Result<alloc::rc::Rc<Expr>, spg_sql::parser::ParseError> {
    extern crate std;
    std::thread_local! {
        static PARSED: core::cell::RefCell<alloc::collections::BTreeMap<String, alloc::rc::Rc<Expr>>> =
            const { core::cell::RefCell::new(alloc::collections::BTreeMap::new()) };
    }
    const CAP: usize = 512;
    if let Some(hit) = PARSED.with(|m| m.borrow().get(src).cloned()) {
        return Ok(hit);
    }
    let expr = alloc::rc::Rc::new(spg_sql::parser::parse_expression(src)?);
    PARSED.with(|m| {
        let mut m = m.borrow_mut();
        if m.len() >= CAP {
            m.clear();
        }
        m.insert(String::from(src), alloc::rc::Rc::clone(&expr));
    });
    Ok(expr)
}

/// The embedded (no_std) build is single-threaded and keeps no cache.
#[cfg(not(feature = "std"))]
fn parse_check_cached(src: &str) -> Result<alloc::rc::Rc<Expr>, spg_sql::parser::ParseError> {
    spg_sql::parser::parse_expression(src).map(alloc::rc::Rc::new)
}

pub(crate) fn enforce_check_constraints(
    catalog: &Catalog,
    table_name: &str,
    rows: &[alloc::vec::Vec<spg_storage::Value<'static>>],
    // v7.39 (round 525) — the session. A CHECK may name a session
    // setting, and PG evaluates it in the session that is writing;
    // without it `CHECK (a = current_setting('app.tenant'))` failed the
    // INSERT outright with "unrecognized configuration parameter".
    sess: Option<&crate::eval::DmlSession>,
) -> Result<(), EngineError> {
    let table = catalog.get(table_name).ok_or_else(|| {
        EngineError::Storage(StorageError::TableNotFound {
            name: table_name.into(),
        })
    })?;
    let schema = table.schema();
    // v7.17.0 Phase 1.5 — domain-level CHECKs are enforced in
    // parallel with table-level CHECKs. Collect both lists up
    // front; if neither exists we early-out.
    // v7.39 (round 260) — each parsed CHECK carries its constraint name.
    let mut domain_checks_per_col: alloc::vec::Vec<(
        usize,
        String,
        alloc::vec::Vec<(String, alloc::rc::Rc<Expr>)>,
    )> = alloc::vec::Vec::new();
    for (idx, col) in schema.columns.iter().enumerate() {
        let Some(dname) = &col.user_domain_type else {
            continue;
        };
        let Some(dom) = catalog.domain_types().get(dname) else {
            continue;
        };
        // v7.39 (round 260) — carry each CHECK's NAME so the violation
        // message can report the constraint that actually failed rather
        // than the auto-name of the domain itself (they differ once a
        // domain has more than one check, or an ALTER-added named one).
        let mut parsed_for_col: alloc::vec::Vec<(alloc::string::String, alloc::rc::Rc<Expr>)> =
            alloc::vec::Vec::with_capacity(dom.checks.len());
        for chk in &dom.checks {
            let src = &chk.expr;
            let expr = parse_check_cached(src).map_err(|e| {
                EngineError::Unsupported(alloc::format!(
                    "DOMAIN {dname:?} CHECK ({src:?}) on column {:?}: re-parse failed: {e:?}",
                    col.name
                ))
            })?;
            parsed_for_col.push((chk.name.clone(), expr));
        }
        if !parsed_for_col.is_empty() {
            domain_checks_per_col.push((idx, dname.clone(), parsed_for_col));
        }
    }
    if schema.checks.is_empty() && domain_checks_per_col.is_empty() {
        return Ok(());
    }
    let mut ctx = eval::EvalContext::new(&schema.columns, None);
    if let Some(s) = sess {
        ctx = ctx.with_session(s);
    }
    let mut parsed: alloc::vec::Vec<(usize, alloc::rc::Rc<Expr>)> = alloc::vec::Vec::new();
    for (i, src) in schema.checks.iter().enumerate() {
        let expr = parse_check_cached(&src.expr).map_err(|e| {
            let pred = &src.expr;
            EngineError::Unsupported(alloc::format!(
                "CHECK constraint #{i} on {table_name:?} ({pred:?}) failed to re-parse: {e:?}"
            ))
        })?;
        parsed.push((i, expr));
    }
    for (batch_idx, row_values) in rows.iter().enumerate() {
        let tmp_row = spg_storage::Row {
            values: row_values.clone(),
        };
        for (i, expr) in &parsed {
            let v = eval::eval_expr(expr, &tmp_row, &ctx).map_err(|e| {
                EngineError::Unsupported(alloc::format!(
                    "CHECK constraint #{i} on {table_name:?} eval at row #{batch_idx}: {e:?}"
                ))
            })?;
            // PG: NULL passes (CHECK rejects on definite-false only).
            if matches!(v, spg_storage::Value::Bool(false)) {
                // v7.39 (SQLSTATE fidelity) — PG's exact 23514 phrasing.
                let names =
                    crate::system_catalog::pg_check_connames(table, table_name, &schema.checks);
                let conname = names
                    .get(*i)
                    .cloned()
                    .unwrap_or_else(|| alloc::format!("{table_name}_check"));
                let failing = format_failing_row(row_values);
                return Err(EngineError::Unsupported(alloc::format!(
                    "new row for relation \"{table_name}\" violates check constraint \
                     \"{conname}\" DETAIL: Failing row contains ({failing})."
                )));
            }
        }
        // v7.17.0 Phase 1.5 — domain-level CHECKs. Each CHECK
        // expression references VALUE as a column-name; we
        // substitute the per-row cell into the eval context by
        // synthesising a single-column row of just that value
        // under a temporary `value` column schema.
        for (col_idx, dname, checks) in &domain_checks_per_col {
            let cell = row_values
                .get(*col_idx)
                .cloned()
                .unwrap_or(spg_storage::Value::Null);
            let synth_cols = alloc::vec![spg_storage::ColumnSchema::new(
                "value",
                schema.columns[*col_idx].ty,
                schema.columns[*col_idx].nullable,
            )];
            let mut synth_ctx = eval::EvalContext::new(&synth_cols, None);
            if let Some(s) = sess {
                synth_ctx = synth_ctx.with_session(s);
            }
            let synth_row = spg_storage::Row {
                values: alloc::vec![cell],
            };
            for (ci, (cname, expr)) in checks.iter().enumerate() {
                let v = eval::eval_expr(expr, &synth_row, &synth_ctx).map_err(|e| {
                    EngineError::Unsupported(alloc::format!(
                        "DOMAIN CHECK #{ci} on column {:?} eval at row #{batch_idx}: {e:?}",
                        schema.columns[*col_idx].name
                    ))
                })?;
                if matches!(v, spg_storage::Value::Bool(false)) {
                    // v7.39 (round 220) — PG's exact 23514 domain phrasing
                    // (constraint auto-name `<domain>_check`), as a cast says.
                    return Err(EngineError::Unsupported(alloc::format!(
                        "value for domain {} violates check constraint \"{cname}\"",
                        spg_sql::namespace::display_key(dname)
                    )));
                }
            }
        }
    }
    Ok(())
}

/// v7.36 — enumerate cold-tier rows of `parent` for FK / UNIQUE
/// validation paths that can't reach `Engine::iter_cold_rows_of_table`
/// (free-function callers with a `&Catalog` instead of `&Engine`).
/// Same shape: PK-backed BTree iteration + `resolve_cold_locator`
/// per cold locator, no dedup state because the PK uniqueness
/// contract gives per-row uniqueness.
pub(crate) fn iter_cold_rows_of_parent(
    catalog: &Catalog,
    parent: &spg_storage::Table,
) -> Vec<Row<'static>> {
    let schema = parent.schema();
    let Some(pk_col_pos) = schema
        .uniqueness_constraints
        .iter()
        .find(|u| u.is_primary_key && u.columns.len() == 1)
        .map(|u| u.columns[0])
    else {
        return Vec::new();
    };
    let Some(idx) = parent.indices().iter().find(|i| {
        i.column_position == pk_col_pos && matches!(i.kind, spg_storage::IndexKind::BTree(_))
    }) else {
        return Vec::new();
    };
    let table_name = schema.name.as_str();
    let mut out = Vec::new();
    for (key, locators) in idx.iter_asc() {
        for loc in locators {
            if let spg_storage::RowLocator::Cold { segment_id, .. } = loc
                && let Some(row) = catalog.resolve_cold_locator(table_name, *segment_id, key)
            {
                out.push(row);
            }
        }
    }
    out
}

/// v7.36 — companion to `iter_cold_rows_of_parent` that also
/// surfaces the PK key alongside each cold-tier row. Used by
/// UPDATE / DELETE non-PK WHERE paths to promote / shadow each
/// matching cold-tier row by its PK key (the only key
/// `Catalog::promote_cold_row` and `shadow_cold_row` accept).
/// v7.36 — companion to `iter_cold_rows_of_parent` that also
/// builds a `(segment_id, page_offset) → cold_offset` map for the
/// INL probe. Walking the PK BTree yields one cold row per
/// uniquely-identified locator (the PK uniqueness contract gives
/// per-row dedup), so the offset assigned during materialisation
/// is the row's index in the returned Vec. The map is then used
/// by `JoinSrc::Mixed::cold_locator_offset` to translate a Cold
/// locator coming from ANY index on the same table — locators
/// across indices share the same `(segment_id, page_offset)` for
/// the same row.
pub(crate) fn iter_cold_rows_with_locator_map(
    catalog: &Catalog,
    table: &spg_storage::Table,
) -> (Vec<Row<'static>>, hashbrown::HashMap<i64, usize>) {
    let schema = table.schema();
    let Some(pk_col_pos) = schema
        .uniqueness_constraints
        .iter()
        .find(|u| u.is_primary_key && u.columns.len() == 1)
        .map(|u| u.columns[0])
    else {
        return (Vec::new(), hashbrown::HashMap::new());
    };
    let Some(idx) = table.indices().iter().find(|i| {
        i.column_position == pk_col_pos && matches!(i.kind, spg_storage::IndexKind::BTree(_))
    }) else {
        return (Vec::new(), hashbrown::HashMap::new());
    };
    let table_name = schema.name.as_str();
    let mut rows = Vec::new();
    let mut map: hashbrown::HashMap<i64, usize> = hashbrown::HashMap::new();
    for (key, locators) in idx.iter_asc() {
        // Keyed by the integer PK value — the cold-tier architecture
        // already requires an integer PK (`index_key_as_u64` is what
        // `resolve_cold_locator` calls), so locators whose
        // `IndexKey` isn't `Int` never resolve and are skipped.
        let spg_storage::IndexKey::Int(pk_value) = key else {
            continue;
        };
        for loc in locators {
            if let spg_storage::RowLocator::Cold { segment_id, .. } = loc
                && let Some(row) = catalog.resolve_cold_locator(table_name, *segment_id, key)
            {
                let offset = rows.len();
                rows.push(row);
                map.insert(*pk_value, offset);
            }
        }
    }
    (rows, map)
}

pub(crate) fn iter_cold_rows_with_pk_key(
    catalog: &Catalog,
    table: &spg_storage::Table,
) -> Vec<(spg_storage::IndexKey, Row<'static>)> {
    let schema = table.schema();
    let Some(pk_col_pos) = schema
        .uniqueness_constraints
        .iter()
        .find(|u| u.is_primary_key && u.columns.len() == 1)
        .map(|u| u.columns[0])
    else {
        return Vec::new();
    };
    let Some(idx) = table.indices().iter().find(|i| {
        i.column_position == pk_col_pos && matches!(i.kind, spg_storage::IndexKind::BTree(_))
    }) else {
        return Vec::new();
    };
    let table_name = schema.name.as_str();
    let mut out = Vec::new();
    for (key, locators) in idx.iter_asc() {
        for loc in locators {
            if let spg_storage::RowLocator::Cold { segment_id, .. } = loc
                && let Some(row) = catalog.resolve_cold_locator(table_name, *segment_id, key)
            {
                out.push((key.clone(), row));
            }
        }
    }
    out
}

/// v7.36 — name of the PK BTree index on `table` if there's a
/// single-column PRIMARY KEY. Used by UPDATE / DELETE cold-tier
/// fixup paths to thread the PK index name into
/// `Catalog::promote_cold_row` / `shadow_cold_row`.
pub(crate) fn pk_btree_index_name(table: &spg_storage::Table) -> Option<String> {
    let schema = table.schema();
    let pk_col_pos = schema
        .uniqueness_constraints
        .iter()
        .find(|u| u.is_primary_key && u.columns.len() == 1)
        .map(|u| u.columns[0])?;
    table.indices().iter().find_map(|i| {
        if i.column_position == pk_col_pos && matches!(i.kind, spg_storage::IndexKind::BTree(_)) {
            Some(i.name.clone())
        } else {
            None
        }
    })
}

pub(crate) fn enforce_fk_inserts(
    catalog: &Catalog,
    child_table: &str,
    fks: &[spg_storage::ForeignKeyConstraint],
    rows: &[Vec<Value<'static>>],
    mysql: bool,
    live: &spg_storage::snapshot::Snapshot,
) -> Result<FkFound, EngineError> {
    let mut pending = InFlight::default();
    let mut relies_on = Vec::new();
    for fk in fks {
        let parent_is_self = fk.parent_table == child_table;
        let parent = if parent_is_self {
            // Self-ref: read the current state of the same table.
            // The mut borrow on child has been dropped by the caller.
            catalog.get(child_table).ok_or_else(|| {
                EngineError::Storage(StorageError::TableNotFound {
                    name: child_table.into(),
                })
            })?
        } else {
            catalog.get(&fk.parent_table).ok_or_else(|| {
                EngineError::Storage(StorageError::TableNotFound {
                    name: fk.parent_table.clone(),
                })
            })?
        };
        // v7.36 (cold-tier coverage) — composite FK check walks
        // `parent.rows().iter()` looking for a tuple match. That
        // skipped cold-tier parent rows, so a child INSERT whose
        // matching parent had been frozen to cold raised
        // `FOREIGN KEY violation: no parent row` falsely. Materialise
        // the cold parent rows ONCE per FK (the composite path only
        // — single-column FKs already ride `idx.lookup_eq` which
        // surfaces both tiers).
        // v7.40.11 — which index, if any, can answer the single-column
        // fast path, and in what space its entries live. Decided once
        // per FK rather than once per row.
        //
        // The probe was built straight from the value, so on a database
        // with a locale collation — every shipped image — the parent's
        // B-tree held ICU sort keys and this looked for raw text in it.
        // A text FOREIGN KEY was therefore unusable: an INSERT naming a
        // parent that exists was refused with
        // `Key (pk)=(a) is not present in table "fk_p"`. Measured on
        // 7.40.10 under `en_US.utf8`; correct under `C`, which is what
        // every fixture in this tree runs.
        //
        // When no index can be probed correctly the FK is checked by the
        // same row comparison the composite form uses — slower, and it
        // compares VALUES, which is the answer.
        let single_probe: Option<(&spg_storage::Index, crate::index_access::ProbeSpace<'_>)> =
            if fk.local_columns.len() == 1 {
                let parent_col = fk.parent_columns[0];
                parent.schema().columns.get(parent_col).and_then(|col| {
                    parent
                        .indices()
                        .iter()
                        .filter(|idx| {
                            matches!(idx.kind, spg_storage::IndexKind::BTree(_))
                                && idx.column_position == parent_col
                                && idx.partial_predicate.is_none()
                                // 8.0.3 — the same omission as the ON
                                // CONFLICT probe, and here it INVERTS the
                                // constraint. An expression index on the
                                // parent column is picked when it comes
                                // first in the index list, and then the
                                // probe asks a `lower(k)` tree about `k`:
                                //
                                //   parent holds 'A'
                                //   child 'A'   PG accepts   SPG REFUSES
                                //   child 'a'   PG refuses   SPG ACCEPTS
                                //
                                // A legitimate child is rejected and an
                                // orphan is let in. Both tables end with
                                // one row, so a count agrees while the
                                // surviving row is the wrong one.
                                && idx.expression.is_none()
                        })
                        .find_map(|idx| {
                            crate::index_access::probe_space(parent, idx, col, mysql)
                                .map(|space| (idx, space))
                        })
                })
            } else {
                None
            };
        let takes_fast_path = fk.local_columns.len() == 1 && single_probe.is_some();
        let cold_parent_rows: alloc::vec::Vec<Row<'static>> = if takes_fast_path {
            Vec::new()
        } else {
            iter_cold_rows_of_parent(catalog, parent)
        };
        for (batch_idx, row_values) in rows.iter().enumerate() {
            // Single-column FK fast path: try the parent's BTree
            // index for an O(log n) lookup. Composite FKs fall back
            // to a parent-row scan.
            if let Some((idx, space)) = &single_probe {
                let v = &row_values[fk.local_columns[0]];
                if matches!(v, Value::Null) {
                    continue;
                }
                let parent_col = fk.parent_columns[0];
                let col = parent.schema().columns.get(parent_col).ok_or_else(|| {
                    EngineError::Storage(StorageError::TableNotFound {
                        name: fk.parent_table.clone(),
                    })
                })?;
                let key = crate::index_access::probe_in_space(space, col, v).ok_or_else(|| {
                    EngineError::Unsupported(alloc::format!(
                        "FOREIGN KEY column value of type {} is not index-eligible",
                        crate::conversions::pg_type_name_for_error_opt(v.data_type())
                    ))
                })?;
                // v7.37.15 (Phase C.3) — a tombstoned parent index
                // hit means the parent was DELETE-tombstoned under
                // the gate-on in-place path; the parent is gone, so
                // the child FK insert must FAIL "no parent" (PG
                // agrees — a deleted parent violates the FK). Gate-off
                // has no tombstones → every locator counts → unchanged.
                // 9.2.0 — every version holding the key, judged by what it
                // will be once the transactions still running end (see
                // `parent_key_stands`); a cold row is committed.
                let locators = idx.lookup_eq(&key);
                let hot: Vec<usize> = locators
                    .iter()
                    .filter_map(spg_storage::RowLocator::as_hot)
                    .collect();
                // v7.6.7 self-ref widening: also accept a match
                // against earlier rows in this same batch when the
                // FK points at the table being inserted into.
                let present_in_batch = parent_is_self
                    && rows[..batch_idx]
                        .iter()
                        .any(|earlier| earlier.get(parent_col) == Some(v));
                let there = if present_in_batch || locators.iter().any(|loc| loc.as_hot().is_none())
                {
                    KeyThere::Yes(None)
                } else {
                    parent_key_stands(parent, &hot, live, &mut pending)
                };
                if let KeyThere::Yes(Some(p)) = there
                    && let Some(prow) = parent.rows().get(p)
                {
                    relies_on.push(crate::fk_claims::ref_key(
                        parent,
                        &fk.parent_columns,
                        &prow.values,
                    ));
                }
                if there == KeyThere::No {
                    // v7.39 (SQLSTATE fidelity) — PG's exact 23503 phrasing.
                    let child = catalog.get(child_table).ok_or_else(|| {
                        EngineError::Storage(StorageError::TableNotFound {
                            name: child_table.into(),
                        })
                    })?;
                    return Err(EngineError::Unsupported(fk_violation_message(
                        child,
                        child_table,
                        fk,
                        &[v],
                    )));
                }
            } else {
                // Composite FK: scan parent rows. v7.6.7 also
                // accepts a match against earlier rows in the same
                // batch (self-ref bulk-loading of hierarchies).
                // v7.38 (read01, T29) — MATCH SIMPLE skips the check when ANY
                // referencing column is NULL; MATCH FULL skips only when they
                // are ALL NULL, and a mixed-NULL key is an error.
                let null_cnt = fk
                    .local_columns
                    .iter()
                    .filter(|&&i| matches!(row_values.get(i), Some(Value::Null)))
                    .count();
                match fk.match_type {
                    spg_storage::MatchType::Simple => {
                        if null_cnt > 0 {
                            continue;
                        }
                    }
                    spg_storage::MatchType::Full => {
                        if null_cnt == fk.local_columns.len() {
                            continue;
                        }
                        if null_cnt > 0 {
                            return Err(EngineError::Unsupported(
                                "insert or update violates foreign key constraint: MATCH FULL \
                                 does not allow mixing of null and nonnull key values"
                                    .into(),
                            ));
                        }
                    }
                }
                let local: Vec<&Value> = fk.local_columns.iter().map(|&i| &row_values[i]).collect();
                let matches_parent_row = |prow: &Row<'static>| {
                    fk.parent_columns
                        .iter()
                        .enumerate()
                        .all(|(i, &pi)| prow.values.get(pi) == Some(local[i]))
                };
                // v7.37.15 (Phase C.3) — a gate-on DELETE-tombstoned hot
                // parent row is gone, so it must not satisfy the composite
                // FK (mirror of the single-column fast path above). Cold
                // parent rows cannot be tombstoned in place. `is_deleted()`
                // is never true under the default gate → gate-off unchanged.
                // 9.2.0 — every version holding the key; see
                // `parent_key_stands`.
                let holding: Vec<usize> = parent
                    .rows()
                    .iter()
                    .enumerate()
                    .filter(|(_, prow)| matches_parent_row(prow))
                    .map(|(row_idx, _)| row_idx)
                    .collect();

                let parent_match_in_batch = parent_is_self
                    && rows[..batch_idx].iter().any(|earlier| {
                        fk.parent_columns
                            .iter()
                            .enumerate()
                            .all(|(i, &pi)| earlier.get(pi) == Some(local[i]))
                    });
                let there =
                    if parent_match_in_batch || cold_parent_rows.iter().any(&matches_parent_row) {
                        KeyThere::Yes(None)
                    } else {
                        parent_key_stands(parent, &holding, live, &mut pending)
                    };
                if let KeyThere::Yes(Some(p)) = there
                    && let Some(prow) = parent.rows().get(p)
                {
                    relies_on.push(crate::fk_claims::ref_key(
                        parent,
                        &fk.parent_columns,
                        &prow.values,
                    ));
                }
                if there == KeyThere::No {
                    let child = catalog.get(child_table).ok_or_else(|| {
                        EngineError::Storage(StorageError::TableNotFound {
                            name: child_table.into(),
                        })
                    })?;
                    return Err(EngineError::Unsupported(fk_violation_message(
                        child,
                        child_table,
                        fk,
                        &local,
                    )));
                }
            }
        }
    }
    Ok(FkFound {
        waits: pending,
        relies_on,
    })
}

/// v7.6.4 / v7.6.5 — one step of the FK action plan computed for a
/// DELETE on a parent. The plan is a list of these steps, stacked
/// across the FK graph by `plan_fk_parent_deletions`.
#[derive(Debug, Clone)]
pub(crate) struct FkChildStep {
    child_table: String,
    action: FkChildAction,
}

#[derive(Debug, Clone)]
pub(crate) enum FkChildAction {
    /// CASCADE — remove these rows. Sorted, deduplicated positions.
    Delete { positions: Vec<usize> },
    /// SET NULL — for each (row, column) in the flat list, write
    /// NULL into that child cell. Multiple FKs on the same row may
    /// produce overlapping entries (deduped at plan time).
    SetNull {
        positions: Vec<usize>,
        columns: Vec<usize>,
    },
    /// SET DEFAULT — same shape as SetNull but writes the column's
    /// declared DEFAULT value (resolved at plan time). Columns
    /// without a DEFAULT raise an error during planning.
    SetDefault {
        positions: Vec<usize>,
        columns: Vec<usize>,
        defaults: Vec<Value<'static>>,
    },
}

/// v7.6.3 → v7.6.5 — plan FK fallout for a DELETE on a parent table.
///
/// Walks every table in the catalog looking for FKs whose
/// `parent_table` is `parent_table_name`. For each such FK + each
/// to-be-deleted parent row:
///
///   - RESTRICT / NoAction → error, no plan returned
///   - CASCADE → child rows get scheduled for deletion; recursive
///   - SetNull → child FK column(s) scheduled to be NULL-ed.
///     Verified NULL-able at plan time.
///   - SetDefault → child FK column(s) scheduled to be reset to
///     their declared DEFAULT. Columns without a DEFAULT raise.
///
/// SET NULL / SET DEFAULT do NOT cascade further — the child row
/// stays; only one of its columns mutates.
/// v7.37.16 — does ANY table in the catalog declare a foreign key whose
/// parent is `table_name`? Cheap per-statement pre-check that lets the
/// DELETE path skip snapshotting old-row values when no FK enforcement
/// (and no trigger / RETURNING) will ever read them.
pub(crate) fn any_fk_child_references(catalog: &Catalog, table_name: &str) -> bool {
    catalog.table_names().into_iter().any(|child_name| {
        catalog.get(&child_name).is_some_and(|c| {
            c.schema()
                .foreign_keys
                .iter()
                .any(|fk| fk.parent_table == table_name)
        })
    })
}

/// 9.2.0 — what a parent's DELETE or key UPDATE does to the rows that
/// reference it: the steps its actions take, or — when a referencing row
/// is being inserted or removed by a transaction still running — the
/// transactions to wait for first.
pub(crate) enum ChildPlan {
    /// The steps, and the referenced keys the write removes (to claim,
    /// see [`crate::fk_claims`]).
    Steps(Vec<FkChildStep>, Vec<crate::fk_claims::RefKey>),
    Wait(InFlight),
}

impl ChildPlan {
    fn of(
        steps: Vec<FkChildStep>,
        removes: Vec<crate::fk_claims::RefKey>,
        waits: InFlight,
    ) -> Self {
        if waits.0.is_empty() {
            Self::Steps(steps, removes)
        } else {
            Self::Wait(waits)
        }
    }
}

pub(crate) fn plan_fk_parent_deletions(
    catalog: &Catalog,
    parent_table_name: &str,
    to_delete_positions: &[usize],
    to_delete_rows: &[Vec<Value<'static>>],
    live: &spg_storage::snapshot::Snapshot,
) -> Result<ChildPlan, EngineError> {
    use alloc::collections::{BTreeMap, BTreeSet};
    if to_delete_rows.is_empty() {
        return Ok(ChildPlan::Steps(Vec::new(), Vec::new()));
    }
    let mut waits = InFlight::default();
    let mut removes = Vec::new();
    let mut delete_plan: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
    // setnull / setdefault keyed by child_table → (row_idx, col_idx) → optional default
    let mut setnull_plan: BTreeMap<String, BTreeSet<(usize, usize)>> = BTreeMap::new();
    let mut setdefault_plan: BTreeMap<String, BTreeMap<(usize, usize), Value>> = BTreeMap::new();
    let mut visited: BTreeSet<(String, usize)> = BTreeSet::new();
    for &p in to_delete_positions {
        visited.insert((parent_table_name.to_string(), p));
    }
    let mut work: Vec<(String, Vec<Value<'static>>)> = to_delete_rows
        .iter()
        .map(|r| (parent_table_name.to_string(), r.clone()))
        .collect();
    while let Some((cur_parent, parent_row)) = work.pop() {
        // 9.1.1 — see `plan_fk_parent_updates`: once per deleted row,
        // so the name list was an allocation and a resolution per table
        // per row.
        for child in catalog.iter_tables() {
            if !child
                .schema()
                .foreign_keys
                .iter()
                .any(|fk| fk.parent_table == cur_parent)
            {
                continue;
            }
            let child_name = child.schema().name.clone();
            for fk in &child.schema().foreign_keys {
                if fk.parent_table != cur_parent {
                    continue;
                }
                let parent_key: Vec<&Value> = fk
                    .parent_columns
                    .iter()
                    .map(|&pi| &parent_row[pi])
                    .collect();
                if parent_key.iter().any(|v| matches!(v, Value::Null)) {
                    continue;
                }
                if let Some(parent) = catalog.get(&cur_parent) {
                    removes.push(crate::fk_claims::ref_key(
                        parent,
                        &fk.parent_columns,
                        &parent_row,
                    ));
                }
                // v7.36 (cold-tier coverage) — DELETE-cascade FK
                // planner walked `child.rows()` only. Any cold-tier
                // child referencing the doomed parent was silently
                // skipped: with RESTRICT/NoAction the violation went
                // undetected (lost integrity); with Cascade/SetNull/
                // SetDefault the child row was orphaned (cold rows
                // can't be mutated in-place by this planner). Raise
                // explicitly when a cold child reference exists so
                // the operator sees the architectural gap rather than
                // silent corruption.
                if iter_cold_rows_of_parent(catalog, child).iter().any(|crow| {
                    fk.local_columns
                        .iter()
                        .enumerate()
                        .all(|(i, &li)| crow.values.get(li) == Some(parent_key[i]))
                }) {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "DELETE on {cur_parent:?}: cold-tier child row in {child_name:?} \
                         references the doomed parent key; cold-tier mutation by this \
                         FK action is a v7.37 candidate. Run COMPACT or move the cold \
                         rows back to the hot tier and retry."
                    )));
                }
                for (child_row_idx, child_row) in child.rows().iter().enumerate() {
                    if child_name == cur_parent
                        && visited.contains(&(child_name.clone(), child_row_idx))
                    {
                        continue;
                    }
                    let matches_key = fk
                        .local_columns
                        .iter()
                        .enumerate()
                        .all(|(i, &li)| child_row.values.get(li) == Some(parent_key[i]));
                    if !matches_key {
                        continue;
                    }
                    // 9.2.0 — only a row that is there counts; one a
                    // transaction still running inserts or removes
                    // decides nothing until it ends. (Every version used
                    // to count, the dead ones included: a parent whose
                    // child had been deleted could not be deleted.)
                    match row_fate(child, child_row_idx, live) {
                        RowFate::Live => {}
                        RowFate::Leaving(x) | RowFate::Arriving(x) => {
                            waits.add(x);
                            continue;
                        }
                        RowFate::Dead => continue,
                    }
                    match fk.on_delete {
                        spg_storage::FkAction::Restrict | spg_storage::FkAction::NoAction => {
                            // v7.39 (SQLSTATE fidelity) — PG's exact phrasing.
                            return Err(EngineError::Unsupported(fk_restrict_message(
                                catalog,
                                &cur_parent,
                                child,
                                &child_name,
                                fk,
                                &parent_key,
                                fk.on_delete,
                            )));
                        }
                        spg_storage::FkAction::Cascade => {
                            if visited.insert((child_name.clone(), child_row_idx)) {
                                delete_plan
                                    .entry(child_name.clone())
                                    .or_default()
                                    .insert(child_row_idx);
                                work.push((child_name.clone(), child_row.values.clone()));
                            }
                        }
                        spg_storage::FkAction::SetNull => {
                            // Verify every local FK column is NULL-able.
                            for &li in &fk.local_columns {
                                let col = child.schema().columns.get(li).ok_or_else(|| {
                                    EngineError::Unsupported(alloc::format!(
                                        "FK local column {li} missing in {child_name:?}"
                                    ))
                                })?;
                                if !col.nullable {
                                    return Err(EngineError::Unsupported(alloc::format!(
                                        "FOREIGN KEY ON DELETE SET NULL: column \
                                         {child_name:?}.{:?} is NOT NULL — cannot SET NULL",
                                        col.name,
                                    )));
                                }
                            }
                            let entry = setnull_plan.entry(child_name.clone()).or_default();
                            for &li in &fk.local_columns {
                                entry.insert((child_row_idx, li));
                            }
                        }
                        spg_storage::FkAction::SetDefault => {
                            // Resolve the DEFAULT for every local FK col.
                            let entry = setdefault_plan.entry(child_name.clone()).or_default();
                            for &li in &fk.local_columns {
                                let col = child.schema().columns.get(li).ok_or_else(|| {
                                    EngineError::Unsupported(alloc::format!(
                                        "FK local column {li} missing in {child_name:?}"
                                    ))
                                })?;
                                let default = col.default.clone().ok_or_else(|| {
                                    EngineError::Unsupported(alloc::format!(
                                        "FOREIGN KEY ON DELETE SET DEFAULT: column \
                                         {child_name:?}.{:?} has no DEFAULT declared",
                                        col.name,
                                    ))
                                })?;
                                entry.insert((child_row_idx, li), default);
                            }
                        }
                    }
                }
            }
        }
    }
    // Flatten the three plans into the ordered `FkChildStep` list.
    // Deletes are applied last per child (after any null/default
    // re-writes on the same child) so a child row that's both
    // re-written and then cascade-deleted only ends up deleted —
    // but in v7.6.5 SetNull/Cascade never overlap on the same row
    // (a single FK chooses exactly one action), so the order is
    // mostly a precaution.
    let mut steps: Vec<FkChildStep> = Vec::new();
    for (child_table, entries) in setnull_plan {
        let (positions, columns): (Vec<usize>, Vec<usize>) = entries.into_iter().unzip();
        steps.push(FkChildStep {
            child_table,
            action: FkChildAction::SetNull { positions, columns },
        });
    }
    for (child_table, entries) in setdefault_plan {
        let mut positions = Vec::with_capacity(entries.len());
        let mut columns = Vec::with_capacity(entries.len());
        let mut defaults = Vec::with_capacity(entries.len());
        for ((p, c), v) in entries {
            positions.push(p);
            columns.push(c);
            defaults.push(v);
        }
        steps.push(FkChildStep {
            child_table,
            action: FkChildAction::SetDefault {
                positions,
                columns,
                defaults,
            },
        });
    }
    for (child_table, positions) in delete_plan {
        steps.push(FkChildStep {
            child_table,
            action: FkChildAction::Delete {
                positions: positions.into_iter().collect(),
            },
        });
    }
    Ok(ChildPlan::of(steps, removes, waits))
}

/// v7.6.6 — plan FK fallout for an UPDATE that mutates parent-side
/// PK/UNIQUE columns. Walks every other table whose FK references
/// `parent_table_name`; for each FK whose parent_columns overlap a
/// mutated column, decides the action by `fk.on_update`.
///
///   - RESTRICT / NoAction → error if any child references the OLD
///     value
///   - CASCADE → child FK columns get rewritten to the NEW parent
///     value (a SetNull-style update step with the new value)
///   - SetNull → child FK columns set to NULL
///   - SetDefault → child FK columns set to declared default
///
/// `plan_with_old` is `(row_position, old_values, new_values)` so
/// the planner can detect "did this row's parent key actually
/// change?" — only rows where at least one referenced parent
/// column moved trigger inbound work.
pub(crate) fn plan_fk_parent_updates(
    catalog: &Catalog,
    parent_table_name: &str,
    plan_with_old: &[(usize, Vec<Value<'static>>, Vec<Value<'static>>)],
    live: &spg_storage::snapshot::Snapshot,
) -> Result<ChildPlan, EngineError> {
    use alloc::collections::BTreeMap;
    if plan_with_old.is_empty() {
        return Ok(ChildPlan::Steps(Vec::new(), Vec::new()));
    }
    let mut waits = InFlight::default();
    let mut removes = Vec::new();
    // For each child table we may touch, build per-child step
    // lists. UPDATE never deletes children — `delete_plan` stays
    // empty here but is kept structurally aligned with
    // `plan_fk_parent_deletions` for future use.
    let delete_plan: BTreeMap<String, alloc::collections::BTreeSet<usize>> = BTreeMap::new();
    let mut setnull_plan: BTreeMap<String, alloc::collections::BTreeSet<(usize, usize)>> =
        BTreeMap::new();
    let mut setdefault_plan: BTreeMap<String, BTreeMap<(usize, usize), Value>> = BTreeMap::new();
    // Cascade-update plan: child_table → row_idx → col_idx → new_value
    let mut cascade_plan: BTreeMap<String, BTreeMap<(usize, usize), Value>> = BTreeMap::new();

    // 9.1.1 — the tables themselves, not their names: this runs for
    // every UPDATE of a table other tables reference, and the name list
    // cost an allocation and a namespace resolution per table in the
    // database before the first foreign key was even looked at. Only a
    // table that does reference this parent has its name taken.
    for child in catalog.iter_tables() {
        if !child
            .schema()
            .foreign_keys
            .iter()
            .any(|fk| fk.parent_table == parent_table_name)
        {
            continue;
        }
        let child_name = child.schema().name.clone();
        for fk in &child.schema().foreign_keys {
            if fk.parent_table != parent_table_name {
                continue;
            }
            for (_pos, old_row, new_row) in plan_with_old {
                // Did any parent FK column change?
                let key_changed = fk
                    .parent_columns
                    .iter()
                    .any(|&pi| old_row.get(pi) != new_row.get(pi));
                if !key_changed {
                    continue;
                }
                // The OLD parent key — used to find referring children.
                let old_key: Vec<&Value> =
                    fk.parent_columns.iter().map(|&pi| &old_row[pi]).collect();
                if old_key.iter().any(|v| matches!(v, Value::Null)) {
                    // NULL parent has no children — skip.
                    continue;
                }
                if let Some(parent) = catalog.get(parent_table_name) {
                    removes.push(crate::fk_claims::ref_key(
                        parent,
                        &fk.parent_columns,
                        old_row,
                    ));
                }
                let new_key: Vec<&Value> =
                    fk.parent_columns.iter().map(|&pi| &new_row[pi]).collect();
                // v7.36 (cold-tier coverage) — UPDATE-cascade FK
                // planner mirrors DELETE: any cold child referencing
                // the OLD parent key would be silently skipped, so
                // RESTRICT misses violations and Cascade/SetNull/
                // SetDefault orphans the cold child. Raise explicitly.
                if iter_cold_rows_of_parent(catalog, child).iter().any(|crow| {
                    fk.local_columns
                        .iter()
                        .enumerate()
                        .all(|(i, &li)| crow.values.get(li) == Some(old_key[i]))
                }) {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "UPDATE on {parent_table_name:?}: cold-tier child row in \
                         {child_name:?} references the changing parent key; cold-tier \
                         mutation by this FK action is a v7.37 candidate. Run COMPACT \
                         or move the cold rows back to the hot tier and retry."
                    )));
                }
                for (child_row_idx, child_row) in child.rows().iter().enumerate() {
                    // Self-ref same-row updates: a row updating its
                    // own PK doesn't restrict itself.
                    if child_name == parent_table_name
                        && plan_with_old.iter().any(|(p, _, _)| *p == child_row_idx)
                    {
                        continue;
                    }
                    let matches_key = fk
                        .local_columns
                        .iter()
                        .enumerate()
                        .all(|(i, &li)| child_row.values.get(li) == Some(old_key[i]));
                    if !matches_key {
                        continue;
                    }
                    // 9.2.0 — only a row that is there counts; one a
                    // transaction still running inserts or removes
                    // decides nothing until it ends. (Every version used
                    // to count, the dead ones included: a parent whose
                    // child had been deleted could not be deleted.)
                    match row_fate(child, child_row_idx, live) {
                        RowFate::Live => {}
                        RowFate::Leaving(x) | RowFate::Arriving(x) => {
                            waits.add(x);
                            continue;
                        }
                        RowFate::Dead => continue,
                    }
                    match fk.on_update {
                        spg_storage::FkAction::Restrict | spg_storage::FkAction::NoAction => {
                            return Err(EngineError::Unsupported(fk_restrict_message(
                                catalog,
                                parent_table_name,
                                child,
                                &child_name,
                                fk,
                                &old_key,
                                fk.on_update,
                            )));
                        }
                        spg_storage::FkAction::Cascade => {
                            // Rewrite child FK columns to new key.
                            let entry = cascade_plan.entry(child_name.clone()).or_default();
                            for (i, &li) in fk.local_columns.iter().enumerate() {
                                entry.insert((child_row_idx, li), new_key[i].clone());
                            }
                        }
                        spg_storage::FkAction::SetNull => {
                            for &li in &fk.local_columns {
                                let col = child.schema().columns.get(li).ok_or_else(|| {
                                    EngineError::Unsupported(alloc::format!(
                                        "FK local column {li} missing in {child_name:?}"
                                    ))
                                })?;
                                if !col.nullable {
                                    return Err(EngineError::Unsupported(alloc::format!(
                                        "FOREIGN KEY ON UPDATE SET NULL: column \
                                         {child_name:?}.{:?} is NOT NULL",
                                        col.name,
                                    )));
                                }
                            }
                            let entry = setnull_plan.entry(child_name.clone()).or_default();
                            for &li in &fk.local_columns {
                                entry.insert((child_row_idx, li));
                            }
                        }
                        spg_storage::FkAction::SetDefault => {
                            let entry = setdefault_plan.entry(child_name.clone()).or_default();
                            for &li in &fk.local_columns {
                                let col = child.schema().columns.get(li).ok_or_else(|| {
                                    EngineError::Unsupported(alloc::format!(
                                        "FK local column {li} missing in {child_name:?}"
                                    ))
                                })?;
                                let default = col.default.clone().ok_or_else(|| {
                                    EngineError::Unsupported(alloc::format!(
                                        "FOREIGN KEY ON UPDATE SET DEFAULT: column \
                                         {child_name:?}.{:?} has no DEFAULT",
                                        col.name,
                                    ))
                                })?;
                                entry.insert((child_row_idx, li), default);
                            }
                        }
                    }
                }
            }
        }
    }
    // Flatten into FkChildStep list. UPDATE doesn't produce
    // DeleteSteps (CASCADE on UPDATE just rewrites FK values).
    let mut steps: Vec<FkChildStep> = Vec::new();
    for (child_table, entries) in cascade_plan {
        let mut positions = Vec::with_capacity(entries.len());
        let mut columns = Vec::with_capacity(entries.len());
        let mut defaults = Vec::with_capacity(entries.len());
        for ((p, c), v) in entries {
            positions.push(p);
            columns.push(c);
            defaults.push(v);
        }
        // We reuse `FkChildAction::SetDefault` for cascade-update:
        // both shapes are "write a known value into specific cells"
        // — `apply_per_cell_writes` doesn't care whether the value
        // came from a DEFAULT declaration or a new parent key.
        steps.push(FkChildStep {
            child_table,
            action: FkChildAction::SetDefault {
                positions,
                columns,
                defaults,
            },
        });
    }
    for (child_table, entries) in setnull_plan {
        let (positions, columns): (Vec<usize>, Vec<usize>) = entries.into_iter().unzip();
        steps.push(FkChildStep {
            child_table,
            action: FkChildAction::SetNull { positions, columns },
        });
    }
    for (child_table, entries) in setdefault_plan {
        let mut positions = Vec::with_capacity(entries.len());
        let mut columns = Vec::with_capacity(entries.len());
        let mut defaults = Vec::with_capacity(entries.len());
        for ((p, c), v) in entries {
            positions.push(p);
            columns.push(c);
            defaults.push(v);
        }
        steps.push(FkChildStep {
            child_table,
            action: FkChildAction::SetDefault {
                positions,
                columns,
                defaults,
            },
        });
    }
    let _ = delete_plan; // UPDATE never deletes children.
    Ok(ChildPlan::of(steps, removes, waits))
}

/// v7.6.5 — apply one FK child step to the catalog. Encapsulates
/// the three action variants so the DELETE executor stays a
/// simple loop over the planned steps.
pub(crate) fn apply_fk_child_step(
    catalog: &mut Catalog,
    step: &FkChildStep,
) -> Result<(), EngineError> {
    let child = catalog.get_mut(&step.child_table).ok_or_else(|| {
        EngineError::Storage(StorageError::TableNotFound {
            name: step.child_table.clone(),
        })
    })?;
    match &step.action {
        FkChildAction::Delete { positions } => {
            let _ = child.delete_rows(positions);
        }
        FkChildAction::SetNull { positions, columns } => {
            apply_per_cell_writes(child, positions, columns, |_| Value::Null)?;
        }
        FkChildAction::SetDefault {
            positions,
            columns,
            defaults,
        } => {
            apply_per_cell_writes(child, positions, columns, |i| defaults[i].clone())?;
        }
    }
    Ok(())
}

/// v7.6.5 — write new values into selected child cells via
/// `Table::update_row` (the catalog's existing UPDATE entry).
/// Groups writes by row position so multi-column updates on the
/// same row only call `update_row` once. `value_for(i)` produces
/// the new value for the i-th (position, column) entry.
fn apply_per_cell_writes(
    child: &mut spg_storage::Table,
    positions: &[usize],
    columns: &[usize],
    mut value_for: impl FnMut(usize) -> Value<'static>,
) -> Result<(), EngineError> {
    use alloc::collections::BTreeMap;
    let mut by_row: BTreeMap<usize, Vec<(usize, Value<'static>)>> = BTreeMap::new();
    for i in 0..positions.len() {
        by_row
            .entry(positions[i])
            .or_default()
            .push((columns[i], value_for(i)));
    }
    for (pos, mutations) in by_row {
        let mut new_values = child.rows()[pos].values.clone();
        for (col, v) in mutations {
            if let Some(slot) = new_values.get_mut(col) {
                *slot = v;
            }
        }
        child
            .update_row(pos, new_values)
            .map_err(EngineError::Storage)?;
    }
    Ok(())
}

fn fk_action_sql_to_storage(a: spg_sql::ast::FkAction) -> spg_storage::FkAction {
    match a {
        spg_sql::ast::FkAction::Restrict => spg_storage::FkAction::Restrict,
        spg_sql::ast::FkAction::Cascade => spg_storage::FkAction::Cascade,
        spg_sql::ast::FkAction::SetNull => spg_storage::FkAction::SetNull,
        spg_sql::ast::FkAction::SetDefault => spg_storage::FkAction::SetDefault,
        spg_sql::ast::FkAction::NoAction => spg_storage::FkAction::NoAction,
    }
}

impl Engine {
    /// v7.14.0 — resolve every queued FK whose installation was
    /// deferred (`SET FOREIGN_KEY_CHECKS=0` window). Called by
    /// `set_session_param` when checks flip back on and by the
    /// drop-import release gate. Each FK is resolved against the
    /// current catalog; remaining missing-parent errors propagate
    /// up so the caller knows the import was incomplete.
    pub(crate) fn drain_pending_foreign_keys(&mut self) -> Result<(), EngineError> {
        let pending = core::mem::take(&mut self.sess_mut().pending_foreign_keys);
        for (child, fk) in pending {
            // Resolve against the current catalog. Skip silently
            // when the child table itself was dropped between
            // queue + drain.
            let cols_snapshot = match self.active_catalog().get(&child) {
                Some(t) => t.schema().columns.clone(),
                None => continue,
            };
            let storage_fk =
                resolve_foreign_key(&child, &cols_snapshot, fk, self.active_catalog())?;
            let table = self
                .active_catalog_mut()
                .get_mut(&child)
                .expect("checked above");
            table.schema_mut().foreign_keys.push(storage_fk);
        }
        Ok(())
    }
}

impl Engine {
    /// v7.39 (round 288) — is this constraint deferred for the
    /// transaction currently running?
    ///
    /// A constraint must be DEFERRABLE to be deferred at all; among
    /// those, `SET CONSTRAINTS` overrides the declared timing for the
    /// rest of the transaction. Outside a transaction nothing can be
    /// deferred — there is no later point to check at.
    pub(crate) fn fk_is_deferred_now(&self, fk: &spg_storage::ForeignKeyConstraint) -> bool {
        if !fk.deferrable {
            return false;
        }
        let Some(tx_id) = self.current_tx else {
            return false;
        };
        let Some(st) = self.tx_catalogs.get(&tx_id) else {
            return false;
        };
        fk_deferred_in(st, fk)
    }

    /// The FKs of `table` that must be checked at THIS statement.
    pub(crate) fn immediate_fks(
        &self,
        fks: &[spg_storage::ForeignKeyConstraint],
    ) -> alloc::vec::Vec<spg_storage::ForeignKeyConstraint> {
        fks.iter()
            .filter(|fk| !self.fk_is_deferred_now(fk))
            .cloned()
            .collect()
    }

    /// 9.2.0 — `rows` of `table` were just written: for each of `fks`
    /// deferred right now, remember the keys they carry, for COMMIT.
    pub(crate) fn note_deferred_fk_rows(
        &mut self,
        table: &str,
        fks: &[spg_storage::ForeignKeyConstraint],
        rows: &[alloc::vec::Vec<Value<'static>>],
    ) {
        if rows.is_empty() {
            return;
        }
        let deferred: alloc::vec::Vec<alloc::vec::Vec<usize>> = fks
            .iter()
            .filter(|fk| self.fk_is_deferred_now(fk))
            .map(|fk| fk.local_columns.clone())
            .collect();
        if deferred.is_empty() {
            return;
        }
        let Some(st) = self.current_tx.and_then(|tx| self.tx_catalogs.get_mut(&tx)) else {
            return;
        };
        for cols in deferred {
            let keys = st
                .deferred_fk_keys
                .entry((alloc::string::String::from(table), cols.clone()))
                .or_default();
            for r in rows {
                keys.insert(fk_key(r, &cols));
            }
        }
    }

    /// 9.2.0 — for each PK/UNIQUE constraint of `table`, in order: is it
    /// deferred right now? A statement writing the table then leaves it to
    /// COMMIT, which is told the table.
    pub(crate) fn uniques_deferred_now(&mut self, table: &str) -> alloc::vec::Vec<bool> {
        let deferred: alloc::vec::Vec<bool> = {
            let Some(t) = self.active_catalog().get(table) else {
                return alloc::vec::Vec::new();
            };
            let ucs = &t.schema().uniqueness_constraints;
            match self.current_tx.and_then(|tx| self.tx_catalogs.get(&tx)) {
                Some(st) => ucs
                    .iter()
                    .map(|uc| {
                        uc.deferrable
                            && uc_deferred_in(
                                st,
                                uc,
                                &crate::system_catalog::pg_unique_conname(t, uc, table),
                            )
                    })
                    .collect(),
                None => alloc::vec![false; ucs.len()],
            }
        };
        if deferred.iter().any(|d| *d)
            && let Some(st) = self.current_tx.and_then(|tx| self.tx_catalogs.get_mut(&tx))
        {
            st.deferred_uc_tables
                .insert(alloc::string::String::from(table));
        }
        deferred
    }

    /// v7.39 (round 288) — run every deferred FK check that this
    /// transaction has postponed. Called at COMMIT, and by
    /// `SET CONSTRAINTS … IMMEDIATE`, which is where PG runs them too.
    ///
    /// The rows checked are this transaction's, as they are now: those it
    /// wrote that are still live, whose key is one it inserted or changed
    /// (see `deferred_fk_keys`). Not a queue of copies — a row inserted
    /// early can be updated or deleted later in the same transaction — and
    /// not the whole table, which checked rows the transaction never
    /// touched: every COMMIT read every row, and one old row that broke a
    /// key added NOT VALID failed every later COMMIT, where PostgreSQL 18
    /// commits.
    pub(crate) fn run_deferred_fk_checks(&mut self) -> Result<(), EngineError> {
        self.run_deferred_fk_checks_inner(None)
    }

    /// v7.39 (round 308, V29) — the same sweep, narrowed to the
    /// constraints a NAMED `SET CONSTRAINTS … IMMEDIATE` listed. The
    /// ones it did not name stay queued for COMMIT, which is what PG
    /// does: draining everything would report a violation the statement
    /// never asked about.
    pub(crate) fn run_deferred_fk_checks_for(
        &mut self,
        names: &[String],
    ) -> Result<(), EngineError> {
        self.run_deferred_fk_checks_inner(Some(names))
    }

    fn run_deferred_fk_checks_inner(&mut self, only: Option<&[String]>) -> Result<(), EngineError> {
        let Some(tx_id) = self.current_tx else {
            return Ok(());
        };
        let live = &self.check_snapshot();
        // Transactions still running that a deferred check depends on; the
        // statement waits for them once the checks are done.
        let mut waiting: alloc::vec::Vec<u64> = alloc::vec::Vec::new();
        let Some(st) = self.tx_catalogs.get(&tx_id) else {
            return Ok(());
        };
        // 9.2.0 (N4) — an in-place transaction's rows are in the committed
        // tables.
        let cat = if st.in_place {
            &self.world.catalog
        } else {
            &st.catalog
        };
        let tables: alloc::vec::Vec<String> = st.touched_tables.iter().cloned().collect();
        // The versions this transaction's rows carry: its own, and its
        // savepoints'.
        let own: alloc::vec::Vec<u64> = self
            .tx_writer_versions
            .get(&tx_id)
            .copied()
            .into_iter()
            .chain(st.place_savepoints.iter().map(|(_, v)| *v))
            .collect();
        let deferred_now = |fk: &spg_storage::ForeignKeyConstraint| {
            if let Some(names) = only
                && !fk
                    .name
                    .as_deref()
                    .is_some_and(|n| names.iter().any(|w| w == n))
            {
                return false;
            }
            fk.deferrable && fk_deferred_in(st, fk)
        };
        // The tables whose rows took a deferred key — not `touched_tables`,
        // which leaves MERGE out (its write-set is not replayable), so a
        // MERGE's rows were never checked at COMMIT.
        let fk_tables: alloc::collections::BTreeSet<String> =
            st.deferred_fk_keys.keys().map(|(t, _)| t.clone()).collect();
        for tname in &fk_tables {
            let Some(t) = cat.get(tname) else {
                continue;
            };
            let fks: alloc::vec::Vec<_> = t
                .schema()
                .foreign_keys
                .iter()
                .filter(|f| deferred_now(f))
                .cloned()
                .collect();
            if fks.is_empty() {
                continue;
            }
            for fk in &fks {
                let Some(keys) = st
                    .deferred_fk_keys
                    .get(&(tname.clone(), fk.local_columns.clone()))
                else {
                    continue;
                };
                // `rows()` includes MVCC tombstones. A row inserted and then
                // deleted inside this same transaction must NOT be checked —
                // PG commits that cleanly — so skip the dead ones, the way
                // the rest of this module already does.
                let headers = t.headers();
                let rows: alloc::vec::Vec<alloc::vec::Vec<Value<'static>>> = t
                    .rows()
                    .iter()
                    .enumerate()
                    .filter(|(i, r)| {
                        t.is_row_visible(*i, live)
                            && headers.get(*i).is_some_and(|h| own.contains(&h.xmin))
                            && keys.contains(&fk_key(&r.values, &fk.local_columns))
                    })
                    .map(|(_, r)| r.values.clone())
                    .collect();
                if rows.is_empty() {
                    continue;
                }
                let waits = enforce_fk_inserts(
                    cat,
                    tname,
                    core::slice::from_ref(fk),
                    &rows,
                    self.sess().speaks_mysql,
                    &self.check_snapshot(),
                )?;
                waiting.extend(waits.waits.0);
            }
        }
        // v7.39 (round 712) — and the deferred PK/UNIQUE constraints,
        // through the whole-table validator (the rows are already in the
        // table at this point; see its doc for why the insert-time probe
        // cannot be reused).
        let uc_tables: alloc::collections::BTreeSet<String> = tables
            .iter()
            .cloned()
            .chain(st.deferred_uc_tables.iter().cloned())
            .collect();
        for tname in &uc_tables {
            let Some(t) = cat.get(tname) else {
                continue;
            };
            let deferred_ucs: alloc::vec::Vec<(
                spg_storage::UniquenessConstraint,
                alloc::string::String,
            )> = t
                .schema()
                .uniqueness_constraints
                .iter()
                .filter(|uc| uc.deferrable)
                .map(|uc| {
                    let conname = crate::system_catalog::pg_unique_conname(t, uc, tname);
                    (uc.clone(), conname)
                })
                .filter(|(uc, conname)| {
                    if let Some(names) = only
                        && !names.iter().any(|w| w == conname)
                    {
                        return false;
                    }
                    uc_deferred_in(st, uc, conname)
                })
                .collect();
            for (uc, _) in &deferred_ucs {
                validate_uniqueness_whole_table(
                    cat,
                    tname,
                    uc,
                    self.sess().speaks_mysql,
                    &self.check_snapshot(),
                )?;
            }
        }
        self.wait_for_versions(&waiting)
    }
}

/// v7.39 (round 308, V29) — is this FK deferred right now, per the
/// transaction's `SET CONSTRAINTS` state?
///
/// A NAMED setting wins over the blanket one, so `ALL DEFERRED` followed
/// by `fk_a IMMEDIATE` leaves fk_a immediate and the rest deferred; with
/// neither, the constraint's own declared timing decides. A constraint
/// the catalog holds without a name is reachable only by the blanket
/// form, which is also true in PG for a constraint nobody named.
///
/// One function, because the COMMIT-time sweep and the per-statement
/// check both ask — and the pair drifting apart is exactly how a
/// deferred violation would slip through a successful COMMIT.
/// Answers the timing question only; `deferrable` is the caller's gate.
/// v7.39 (round 712) — the PK/UNIQUE twin of [`fk_deferred_in`], now that
/// round 711 stores the flags. `conname` is the RESOLVED name (stored, or
/// the `<table>_pkey` form `pg_unique_conname` synthesises) so that
/// `SET CONSTRAINTS d711_pkey …` reaches an unnamed constraint the same
/// way it does in PG.
pub(crate) fn uc_deferred_in(
    st: &crate::TxState,
    uc: &spg_storage::UniquenessConstraint,
    conname: &str,
) -> bool {
    if let Some(explicit) = st.constraints_deferred_by_name.get(conname) {
        return *explicit;
    }
    st.constraints_deferred.unwrap_or(uc.initially_deferred)
}

/// v7.39 (round 712) — whole-table uniqueness validation, for the COMMIT
/// sweep. `enforce_uniqueness_inserts` probes NEW rows against the table;
/// at COMMIT the rows are already IN the table, so probing them there
/// would collide with themselves. This walks the live rows once per
/// constraint and asks the only question left: do two of them share a key?
pub(crate) fn validate_uniqueness_whole_table(
    catalog: &Catalog,
    tname: &str,
    uc: &spg_storage::UniquenessConstraint,
    mysql: bool,
    live: &spg_storage::snapshot::Snapshot,
) -> Result<(), EngineError> {
    match first_duplicate_key(catalog, tname, uc, mysql, live) {
        None => Ok(()),
        Some(dup) => Err(unique_violation(
            &dup.conname,
            tname,
            &dup.columns,
            &dup.key,
            uc.is_primary_key,
            mysql,
        )),
    }
}

/// The first key two live rows share, or `None` when they all differ.
///
/// 9.0.0 — split out of [`validate_uniqueness_whole_table`] because
/// `ATTACH PARTITION` asks the same question and PostgreSQL 18.6 answers
/// it in a different sentence: the COMMIT sweep says `duplicate key value
/// violates unique constraint …`, and attaching a child that already
/// holds a duplicate says `could not create unique index "rc2_pkey" /
/// Key (id)=(105) is duplicated.` One detector, two sentences — a second
/// scan would be a second place for the NULL rule to drift.
pub(crate) struct DuplicateKey {
    /// The RESOLVED constraint name, as `pg_unique_conname` gives it.
    pub conname: alloc::string::String,
    /// The constrained column names, in constraint order.
    pub columns: Vec<alloc::string::String>,
    /// The shared key, collated as the enforcement path collates it.
    pub key: Vec<Value<'static>>,
}

pub(crate) fn first_duplicate_key(
    catalog: &Catalog,
    tname: &str,
    uc: &spg_storage::UniquenessConstraint,
    mysql: bool,
    live: &spg_storage::snapshot::Snapshot,
) -> Option<DuplicateKey> {
    let table = catalog.get(tname)?;
    let schema = table.schema();
    let mut seen: hashbrown::HashSet<alloc::string::String> = hashbrown::HashSet::new();
    for (i, row) in table.rows().iter().enumerate() {
        if !table.is_row_visible(i, live) {
            continue;
        }
        let key: Vec<Value<'static>> = uc
            .columns
            .iter()
            .map(|&ci| {
                let v = row.values.get(ci).cloned().unwrap_or(Value::Null);
                collated_key_cell(&v, ci, schema, mysql)
            })
            .collect();
        // NULL keys pass each other unless NULLS NOT DISTINCT — the same
        // rule the statement-time check applies.
        if !uc.nulls_not_distinct && key.iter().any(Value::is_null) {
            continue;
        }
        let encoded = alloc::format!("{key:?}");
        if !seen.insert(encoded) {
            return Some(DuplicateKey {
                conname: crate::system_catalog::pg_unique_conname(table, uc, tname),
                columns: uc
                    .columns
                    .iter()
                    .map(|&ci| schema.columns[ci].name.clone())
                    .collect(),
                key,
            });
        }
    }
    None
}

/// A row's key under a foreign key's columns, as the deferred-check
/// record spells it.
fn fk_key(row: &[Value<'static>], cols: &[usize]) -> alloc::string::String {
    let key: alloc::vec::Vec<Value<'static>> = cols
        .iter()
        .map(|&c| row.get(c).cloned().unwrap_or(Value::Null))
        .collect();
    crate::aggregate::encode_key(&key)
}

pub(crate) fn fk_deferred_in(st: &crate::TxState, fk: &spg_storage::ForeignKeyConstraint) -> bool {
    if let Some(name) = fk.name.as_deref()
        && let Some(explicit) = st.constraints_deferred_by_name.get(name)
    {
        return *explicit;
    }
    st.constraints_deferred.unwrap_or(fk.initially_deferred)
}

impl crate::Engine {
    /// v7.39 (round 308, V29) — `SET CONSTRAINTS { ALL | name [, …] }
    /// { DEFERRED | IMMEDIATE }`.
    ///
    /// The named form used to be parsed as if it said ALL, so
    /// `SET CONSTRAINTS fk_a DEFERRED` deferred every deferrable
    /// constraint in the transaction — a violation on some OTHER table
    /// then sailed past the statement that caused it. Measured against
    /// PG 18.4: naming a constraint affects only that one, an unknown
    /// name is an error, and naming a constraint that is not deferrable
    /// is a different error.
    pub(crate) fn exec_set_constraints(
        &mut self,
        names: &[alloc::string::String],
        deferred: bool,
    ) -> Result<crate::QueryResult, EngineError> {
        // v7.39 (round 318, V41) — outside a transaction block the command
        // succeeds but cannot do anything: the setting dies with the
        // implicit single-statement transaction it was made in. PG says so
        // and still reports SET CONSTRAINTS; SPG used to succeed silently.
        // Per-SLOT, not the global flag: another connection's open block
        // must not make this one look like it is inside one.
        if !self.current_tx.is_some_and(|tx| self.is_tx_open(tx)) {
            self.warning(alloc::string::String::from(
                "SET CONSTRAINTS can only be used in transaction blocks",
            ));
        }
        // Validate every name BEFORE anything changes, so a list with a
        // bad entry leaves the transaction's timing untouched.
        for n in names {
            match self.find_fk_by_name(n) {
                Some(fk) if fk.deferrable => {}
                Some(_) => {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "constraint \"{n}\" is not deferrable"
                    )));
                }
                // v7.39 (round 712) — a PK/UNIQUE constraint answers to
                // SET CONSTRAINTS too, by stored or synthesised name.
                None => match self.find_uc_by_name(n) {
                    Some(uc) if uc.deferrable => {}
                    Some(_) => {
                        return Err(EngineError::Unsupported(alloc::format!(
                            "constraint \"{n}\" is not deferrable"
                        )));
                    }
                    None => {
                        return Err(EngineError::Unsupported(alloc::format!(
                            "constraint \"{n}\" does not exist"
                        )));
                    }
                },
            }
        }
        // Order matters: run what is CURRENTLY deferred first, then
        // change the mode. Flipping to immediate first empties the set
        // the check walks, so the pending violation sailed through to a
        // successful COMMIT (round 288's lesson). With names, only the
        // named constraints are drained — the others stay queued.
        if !deferred {
            if names.is_empty() {
                self.run_deferred_fk_checks()?;
            } else {
                self.run_deferred_fk_checks_for(names)?;
            }
        }
        if let Some(tx_id) = self.current_tx
            && let Some(st) = self.tx_catalogs.get_mut(&tx_id)
        {
            if names.is_empty() {
                // A blanket setting replaces the whole picture, so the
                // per-name overrides go with it — that is what lets a
                // later `ALL DEFERRED` win over an earlier named one.
                st.constraints_deferred = Some(deferred);
                st.constraints_deferred_by_name.clear();
            } else {
                for n in names {
                    st.constraints_deferred_by_name.insert(n.clone(), deferred);
                }
            }
        }
        Ok(crate::QueryResult::CommandOk {
            affected: 0,
            modified_catalog: false,
        })
    }

    /// The FK carrying this constraint name, from anywhere in the active
    /// catalog. PG resolves a bare name across the search path and does
    /// not complain when two tables share one — every match is affected —
    /// so this only has to answer whether SOME constraint owns the name,
    /// and what its deferrability is.
    /// v7.39 (round 712) — the PK/UNIQUE twin, matching the stored name or
    /// the synthesised `<table>_pkey` / `<table>_<col>_key` form.
    fn find_uc_by_name(&self, name: &str) -> Option<spg_storage::UniquenessConstraint> {
        let cat = self.active_catalog();
        cat.table_names().into_iter().find_map(|tname| {
            let t = cat.get(&tname)?;
            t.schema()
                .uniqueness_constraints
                .iter()
                .find(|uc| crate::system_catalog::pg_unique_conname(t, uc, &tname) == name)
                .cloned()
        })
    }

    fn find_fk_by_name(&self, name: &str) -> Option<spg_storage::ForeignKeyConstraint> {
        let cat = self.active_catalog();
        cat.table_names().into_iter().find_map(|t| {
            cat.get(&t).and_then(|tbl| {
                tbl.schema()
                    .foreign_keys
                    .iter()
                    .find(|fk| fk.name.as_deref() == Some(name))
                    .cloned()
            })
        })
    }
}

/// v7.39 (round 652) — scan the rows already in `table` against one CHECK
/// predicate, the way PG does when `ALTER TABLE … ADD CONSTRAINT … CHECK`
/// arrives without `NOT VALID` (and when `VALIDATE CONSTRAINT` runs later).
///
/// Returns `Ok(())` when every live row satisfies it. A row that evaluates
/// to definite-false gets PG's 23514 wording for this case, which is NOT
/// the per-row INSERT wording: PG names the relation and says "is violated
/// by some row" without quoting the row.
///
/// Tombstoned rows are skipped. They are physically present until vacuum,
/// and a row someone already deleted must not be able to refuse a
/// constraint the visible table satisfies.
pub fn validate_check_against_existing_rows(
    table: &spg_storage::Table,
    table_name: &str,
    conname: &str,
    expr_src: &str,
) -> Result<(), EngineError> {
    let expr = spg_sql::parser::parse_expression(expr_src).map_err(|e| {
        EngineError::Unsupported(alloc::format!(
            "CHECK constraint {conname:?} on {table_name:?} ({expr_src:?}) failed to parse: {e:?}"
        ))
    })?;
    let schema = table.schema();
    let ctx = eval::EvalContext::new(&schema.columns, None);
    let headers = table.headers();
    for (i, row) in table.rows().iter().enumerate() {
        if headers
            .get(i)
            .is_some_and(|h| h.xmax != spg_storage::row_header::XMAX_ALIVE)
        {
            continue;
        }
        let v = eval::eval_expr(&expr, row, &ctx).map_err(|e| {
            EngineError::Unsupported(alloc::format!(
                "CHECK constraint {conname:?} on {table_name:?} eval at row #{i}: {e:?}"
            ))
        })?;
        // As on the INSERT path: NULL passes, only definite-false refuses.
        if matches!(v, spg_storage::Value::Bool(false)) {
            return Err(EngineError::Unsupported(alloc::format!(
                "check constraint \"{conname}\" of relation \"{table_name}\" \
                 is violated by some row"
            )));
        }
    }
    Ok(())
}
