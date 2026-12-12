//! Keys for indexes that key on an expression.
//!
//! `CREATE INDEX ON t (lower(s))` names a key that is not in the row, and the storage crate has
//! no expression evaluator. This module parses each index's stored expression once per
//! statement, evaluates it per row, and hands the keys to storage, which owns the invariant that
//! a map and its completeness flag move together.

use crate::EngineError;
use crate::eval;
use alloc::string::String;
use alloc::vec::Vec;
use spg_storage::{Table, Value};

mod hot;
mod scope;
pub(crate) use hot::{heap_only, indexed_columns};
pub(crate) use scope::{function_scope, new_index_scope, refuse_reading_its_table};

/// What a new row version must carry for each entry of `table.indices()`,
/// slot by slot. `None` from [`ExprKeyPlan::for_table`] when no slot needs
/// a supplied key.
pub(crate) struct ExprKeyPlan {
    slots: Vec<KeySlot>,
    // the database's, which a key's text comparisons are made under as a query's are
    collation: String,
}

/// One index's supplied key.
enum KeySlot {
    /// The index keys on a column of its own; storage derives the key.
    Column,
    /// v7.38.18 (S0) — the index keys on a column that collates by a
    /// locale: the key is the column's value as an ICU sort key, which is
    /// what makes the byte-ordered B-tree order it by the locale.
    ///
    /// 9.2.0 — the collator is resolved once, with the plan. It was
    /// resolved per ROW, and resolving builds an ICU collator.
    /// `None` when this build cannot perform the collation, which enters
    /// no key.
    Collated {
        column: usize,
        collated: Option<alloc::sync::Arc<crate::collate::Collated>>,
    },
    /// An expression index: the key is the expression's value.
    Expr(spg_sql::ast::Expr),
}

impl ExprKeyPlan {
    /// `None` when the table has no expression index — the ordinary case,
    /// and the one that must stay free.
    pub(crate) fn for_table(table: &Table) -> Result<Option<Self>, EngineError> {
        // A locale-collated column index and an expression are exclusive by construction:
        // `Table::index_collation` answers `None` for an index that has an expression.
        if !table
            .indices()
            .iter()
            .any(|i| i.expression.is_some() || table.index_collation(i).is_some())
        {
            return Ok(None);
        }
        let mut slots = Vec::with_capacity(table.indices().len());
        for idx in table.indices() {
            let slot = if let Some(src) = &idx.expression {
                KeySlot::Expr(spg_sql::parser::parse_expression(src).map_err(|e| {
                    EngineError::Unsupported(alloc::format!(
                        "index {:?} expression {src:?} failed to re-parse: {e:?}",
                        idx.name
                    ))
                })?)
            } else if let Some(coll) = table.index_collation(idx) {
                KeySlot::Collated {
                    column: idx.column_position,
                    collated: crate::collate::Collated::shared(coll),
                }
            } else {
                KeySlot::Column
            };
            slots.push(slot);
        }
        Ok(Some(Self {
            slots,
            collation: table.db_collation().into(),
        }))
    }

    /// 9.0.3 — [`Self::keys_for`] with its evaluation context built from
    /// the table's columns and the statement's function scope: the keys a
    /// new row VERSION must carry.
    ///
    /// Under in-place MVCC an UPDATE (and an ON CONFLICT DO UPDATE, and
    /// MERGE's update) appends the new version as an insert. Those
    /// inserts carried no keys, so every expression index and every
    /// locale-collated column index — which is every text index on a
    /// shipped image — dropped out of service on the table's first
    /// UPDATE, and the statement's end rebuilt it from every row. One
    /// `UPDATE … SET hit_count = hit_count + 1 WHERE pk = …` on a
    /// 100,000-row table cost 85 ms, nearly all of it re-deriving ICU
    /// sort keys for rows it did not touch.
    pub(crate) fn row_keys(
        &self,
        columns: &[spg_storage::ColumnSchema],
        values: &[Value<'static>],
        functions: Option<&spg_storage::Catalog>,
    ) -> Result<Vec<Option<Value<'static>>>, EngineError> {
        let mut ctx = eval::EvalContext::new(columns, None);
        ctx.catalog = functions;
        ctx.db_collation = Some(&self.collation);
        self.keys_for(values, &ctx)
    }

    /// The expression values for one row, slot-parallel to `table.indices()`.
    ///
    /// A slot is `None` when the index keys on a column, and also when
    /// the expression evaluated to NULL — a NULL enters no entry, which
    /// is what a NULL column value does too.
    pub(crate) fn keys_for(
        &self,
        values: &[Value<'static>],
        ctx: &eval::EvalContext<'_>,
    ) -> Result<Vec<Option<Value<'static>>>, EngineError> {
        // Only an expression reads the row as a `Row`; copy it once, and only when a slot needs it.
        let mut row: Option<spg_storage::Row<'static>> = None;
        let _keys = crate::replay_mode::this_release();
        let mut out = Vec::with_capacity(self.slots.len());
        for slot in &self.slots {
            out.push(match slot {
                KeySlot::Column => None,
                KeySlot::Collated { column, collated } => collated
                    .as_ref()
                    .and_then(|c| collated_key(c, values.get(*column))),
                KeySlot::Expr(e) => {
                    let row = row.get_or_insert_with(|| spg_storage::Row {
                        values: values.to_vec(),
                    });
                    let v = eval::eval_expr(e, row, ctx).map_err(EngineError::Eval)?;
                    (!v.is_null()).then_some(v)
                }
            });
        }
        Ok(out)
    }
}

/// v7.38.18 (S0) — one collated index key: the ICU sort key of a text
/// value under `coll`, as `Value::Bytes`, which storage turns into
/// `IndexKey::Bytes` and its B-tree then orders by the locale.
///
/// `None` for NULL (a NULL enters no entry), for a non-text value, and
/// for a collation this build cannot perform — the last of which retires
/// the index rather than filling it with keys of the wrong shape, which
/// is the same choice the expression path makes.
/// v7.38.19 — takes the RESOLVED collation, not its name.
///
/// It took a `&str` and called `collate::sort_key`, which parses the
/// locale and builds a whole ICU collator on every call. Both callers
/// run it per ROW — one builds an index entry for every stored row, the
/// other every key of a rebuild — so a collated index cost one collator
/// construction per row. Same defect the scan filter had, in two more
/// paths that were never connected to `Collated`.
fn collated_key(
    c: &crate::collate::Collated,
    v: Option<&Value<'static>>,
) -> Option<Value<'static>> {
    let text = match v? {
        Value::Text(t) => t.as_ref(),
        // a char(n) entry keys by its trimmed text, as the byte space does
        Value::BpChar(t) => t.trim_end_matches(' '),
        _ => return None,
    };
    Some(Value::Bytes(alloc::borrow::Cow::Owned(key_bytes(c, text))))
}

/// One entry's bytes under `c`: its ICU sort key, or the text itself under
/// a byte-order collation (a key `COLLATE "C"` on a locale-collated column).
pub(crate) fn key_bytes(c: &crate::collate::Collated, text: &str) -> Vec<u8> {
    c.sort_key_of(text)
        .unwrap_or_else(|| text.as_bytes().to_vec())
}

/// 9.0.0 — a key part stored as an "expression" that is only its own
/// column becomes the column again.
///
/// Before 9.0.0 the parser sent a bare column followed by an ordering
/// clause or COLLATE through the expression parser, so `CREATE INDEX i ON t
/// (a DESC)` was recorded as an expression index on `a`. It answered the
/// same, but `pg_index.indkey` reports an expression part as 0 and
/// `indexprs` lists it, where PostgreSQL reports the column — and a key
/// that looks like an expression takes the slower keyed paths. Data
/// directories written by those versions are read back through this.
fn unwrap_bare_column_keys(cat: &mut spg_storage::Catalog) {
    for name in cat.table_names() {
        let Some(table) = cat.get_by_key_mut(&name) else {
            continue;
        };
        let columns: Vec<alloc::string::String> = table
            .schema()
            .columns
            .iter()
            .map(|c| c.name.clone())
            .collect();
        let bare = |src: &str, pos: usize| {
            matches!(
                spg_sql::parser::parse_expression(src),
                Ok(spg_sql::ast::Expr::Column(c))
                    if c.qualifier.is_none() && columns.get(pos).is_some_and(|n| *n == c.name)
            )
        };
        for idx in table.indices_mut() {
            if !matches!(
                idx.kind,
                spg_storage::IndexKind::BTree(_) | spg_storage::IndexKind::BTreeMulti(_)
            ) {
                continue;
            }
            if idx
                .expression
                .as_deref()
                .is_some_and(|s| bare(s, idx.column_position))
            {
                idx.expression = None;
            }
            for i in 0..idx.extra_expressions.len() {
                let pos = idx
                    .extra_column_positions
                    .get(i)
                    .copied()
                    .unwrap_or(usize::MAX);
                if idx.extra_expressions[i]
                    .as_deref()
                    .is_some_and(|s| bare(s, pos))
                {
                    idx.extra_expressions[i] = None;
                }
            }
        }
    }
}

/// Whole-index rebuilds of an expression or locale-collated index; a write carrying its keys needs none.
pub static INDEX_REBUILDS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Bring every unusable expression index on `table` back into service by
/// evaluating its expression over every stored row.
///
/// Called where a statement is about to depend on one. Cheap to call when
/// there is nothing to do: the common table reports no stale index and
/// this returns without touching a row.
pub(crate) fn refresh(
    table: &mut Table,
    functions: Option<&spg_storage::Catalog>,
) -> Result<(), EngineError> {
    refresh_seen(table, functions, None)
}

/// [`refresh`] for a building transaction whose snapshot is `seen`: a
/// version it replaced by UPDATE enters no entry, its new version does.
pub(crate) fn refresh_seen(
    table: &mut Table,
    functions: Option<&spg_storage::Catalog>,
    seen: Option<&spg_storage::snapshot::Snapshot>,
) -> Result<(), EngineError> {
    // v7.38.18 (S0) — the collated column indexes first: they are the
    // same mechanism, and `add_index` deliberately leaves theirs empty
    // because this crate is the only one that can encode their keys.
    for (name, pos, coll) in table.stale_collated_indices() {
        // Resolved ONCE for the whole rebuild rather than once per row.
        let Some(resolved) = crate::collate::Collated::resolve(&coll) else {
            continue;
        };
        let mut keys: Vec<Option<Value<'static>>> = Vec::with_capacity(table.stored_row_count());
        for i in 0..table.stored_row_count() {
            let Some(values) = table.row_values_at(i) else {
                return Ok(());
            };
            keys.push(collated_key(&resolved, values.get(pos)));
        }
        table
            .rebuild_expression_index(&name, &keys)
            .inspect(|_| crate::bump_counter!(crate::expr_index::INDEX_REBUILDS))
            .map_err(EngineError::Storage)?;
    }
    let stale = table.stale_expression_indices();
    if stale.is_empty() {
        return Ok(());
    }
    let schema = table.schema().clone();
    let collation = String::from(table.db_collation());
    let mut ctx = eval::EvalContext::new(&schema.columns, None);
    ctx.catalog = functions;
    ctx.db_collation = Some(&collation);
    let _keys = crate::replay_mode::this_release();
    for (name, src) in stale {
        let expr = spg_sql::parser::parse_expression(&src).map_err(|e| {
            EngineError::Unsupported(alloc::format!(
                "index {name:?} expression {src:?} failed to re-parse: {e:?}"
            ))
        })?;
        let mut keys: Vec<Option<Value<'static>>> = Vec::with_capacity(table.stored_row_count());
        for i in 0..table.stored_row_count() {
            let Some(values) = table.row_values_at(i) else {
                return Ok(());
            };
            if table.dead_to_all(i) || seen.is_some_and(|s| table.hot_updated_by(i, s)) {
                keys.push(None);
                continue;
            }
            let row = spg_storage::Row {
                values: values.to_vec(),
            };
            let v = eval::eval_expr(&expr, &row, &ctx).map_err(EngineError::Eval)?;
            keys.push((!v.is_null()).then_some(v));
        }
        table
            .rebuild_expression_index(&name, &keys)
            .inspect(|_| crate::bump_counter!(crate::expr_index::INDEX_REBUILDS))
            .map_err(EngineError::Storage)?;
    }
    Ok(())
}

/// The name of a usable index on `table` whose key is exactly `expr`, if one exists.
///
/// Matching is on the canonical Display form, which is what `CREATE INDEX`
/// stored (with its text search configurations and the user functions it
/// calls bound), so `lower(s)` finds an index written `LOWER(s)`, and
/// `f(s)` one made with the `f` the path reaches now.
pub(crate) fn index_for_expression(
    cat: &spg_storage::Catalog,
    table: &Table,
    expr: &spg_sql::ast::Expr,
) -> Option<String> {
    let wanted = alloc::format!("{expr}");
    let bound = crate::ddl::ts_config_binding::bound_on_path(expr).map(|e| alloc::format!("{e}"));
    let mut named = expr.clone();
    // a call by a built-in's name the path answers with a user function
    // was stored bound to it
    crate::ddl::stored_names::bind_shadowing_expr(&mut named, &table.schema().columns, cat);
    crate::ddl::stored_names::bind_expr(&mut named, cat);
    let named = alloc::format!("{named}");
    let fits = |k: &String| *k == wanted || *k == named || bound.as_ref() == Some(k);
    let mut found = table.indices().iter();
    found
        .find(|i| i.expression.as_ref().is_some_and(fits) && readable(table, &i.name))
        .map(|i| i.name.clone())
}

/// May the statement running now compare values with this expression index's keys?
///
/// Keys are always computed as this release reads the expression, while a statement an older
/// release logged evaluates its own values by that release's rules (a julian day cut at scale
/// 20), so such a statement reads the rows instead and matches what it matched when logged.
pub(crate) fn readable(table: &Table, name: &str) -> bool {
    table.expr_index_is_complete(name) && !crate::replay_mode::older_release()
}

/// Bring back into service every expression index on `name`, if the relation exists and has one.
///
/// Called at the end of a write statement that could not maintain them incrementally: UPDATE
/// and DELETE rewrite `rows` wholesale, which moves the positions the index stores, so storage
/// marks them unusable. Without this the first UPDATE would retire the index permanently.
pub(crate) fn refresh_named(
    engine_catalog: &mut spg_storage::Catalog,
    name: &str,
) -> Result<(), EngineError> {
    let functions = function_scope(engine_catalog, name);
    let Some(table) = engine_catalog.get_mut(name) else {
        return Ok(());
    };
    // v7.38.18 (S0) — a stale COLLATED index counts as stale too, or it stays empty after the
    // UPDATE that retired it and every seek against it answers no rows.
    if table.stale_expression_indices().is_empty() && table.stale_collated_indices().is_empty() {
        return Ok(());
    }
    refresh(table, functions.as_ref())
}

/// Refill every expression index in a catalog just read off disk.
///
/// The completeness flag is not persisted on purpose: a catalog an earlier
/// version wrote may hold the wrong keys, so a restored table starts
/// unusable until this refills it.
///
/// A table whose expression fails to parse or to evaluate is left alone
/// rather than failing the restore: an unusable index costs a scan, and a
/// database that will not open costs everything.
pub(crate) fn rebuild_all(cat: &mut spg_storage::Catalog) {
    unwrap_bare_column_keys(cat);
    let names: Vec<alloc::string::String> = cat
        .table_names()
        .into_iter()
        .filter(|n| {
            cat.get(n).is_some_and(|t| {
                // v7.38.18 (S0) — the collated column indexes rebuild at open for the same reason
                // the expression ones do: the completeness flag is not persisted, deliberately,
                // because a catalog written by any earlier version holds keys of the wrong kind
                // under this name.
                !t.stale_expression_indices().is_empty() || !t.stale_collated_indices().is_empty()
            })
        })
        .collect();
    for name in names {
        let functions = function_scope(cat, &name);
        if let Some(table) = cat.get_mut(&name) {
            let _ = refresh(table, functions.as_ref());
        }
    }
}
