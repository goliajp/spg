//! Whether a single-column ON CONFLICT key is already held: through the
//! B-tree on the column when it can answer, by reading the rows when a
//! unique index on the column exists but cannot be probed.

use spg_storage::{Catalog, Value};

use super::{collated_key_cell, locator_is_tombstoned, unique_probe_key};

/// v7.9.8 — check whether the BTree index on `column_pos` of
/// `table_name` already has a row with this key.
pub(super) fn on_conflict_key_exists(
    catalog: &Catalog,
    table_name: &str,
    column_pos: usize,
    key: &Value,
    live: &spg_storage::snapshot::Snapshot,
) -> bool {
    let Some(table) = catalog.get_by_key(table_name) else {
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
            // `CREATE UNIQUE INDEX ON t (LOWER(a))` records `column_position` = a's position and an
            // `expression`. Every other filter in this file excludes it; this one did not, so a
            // tree keyed by `lower(a)` answered a question about `a`. Probed with the RAW value it
            // hits whenever the value is already lower-case:
            //
            //   one row ('X'), INSERT ('x') ON CONFLICT (a) DO NOTHING
            //     PG 18.6   ERROR: there is no unique or exclusion
            //               constraint matching the ON CONFLICT
            //               specification
            //     SPG       INSERT 0 0        -- the row is GONE
            //
            // `SELECT count(*) FROM t WHERE a = 'x'` is 0 on both engines, so nothing about the
            // data said they should collide. The recorded divergence above says SPG's laxness "only
            // ACCEPTS more"; here it accepted the statement and then silently dropped the row,
            // which is the opposite.
            && idx.expression.is_none()
            // v7.40.11 / 9.0.3 — asked in the tree's own key space: a locale-collated tree is keyed
            // by sort keys, and `lookup_eq` of the RAW value answered "no locators" whatever was
            // stored. `unique_probe_key` declines a tree it cannot ask. v7.37.15 (Phase C.3) — a
            // tombstoned index hit is not a live conflict: the key was freed by a gate-on DELETE,
            // so re-inserting it must NOT trip ON CONFLICT. Gate-off has no tombstones → every
            // locator counts → unchanged.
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
    // 7.40.10 taught the INSERT-time uniqueness check to decline a locale-collated index and fold
    // the table; this arbiter kept probing, found nothing, and let the row through to be refused by
    // the check that had just been fixed:
    //
    //   INSERT … ON CONFLICT (email) DO UPDATE …
    //     ERROR:  duplicate key value violates unique constraint
    //
    // Caught by the drop-in panel against the published 7.40.10 image.
    // Before that release the second row was simply stored, so the case
    // passed for the wrong reason and neither half was visible.
    //
    // Only when a unique index on this column exists but could not be probed — an unindexed column
    // has no arbiter and no conflict, and must keep answering false. 8.0.2 — a PRIMARY KEY and a
    // UNIQUE constraint are uniqueness rules too, and their index does not carry `is_unique`.
    //
    // Both install an implicit B-tree on the leading column (`ddl.rs`, the two `add_index` sites)
    // and record the rule as a `UniquenessConstraint`; only `CREATE UNIQUE INDEX` sets the flag on
    // the index itself. So this test found nothing for the two ways a schema usually declares
    // uniqueness, the fallback below never ran, the arbiter answered "no such key", and the row
    // went on to be refused by the uniqueness check — the exact failure v7.40.11 wrote this
    // fallback to stop, still open for `PRIMARY KEY` and `UNIQUE`.
    //
    // Measured on the candidate image under `en_US.utf8`, one row
    // present, `INSERT … ON CONFLICT (k) DO NOTHING`:
    //
    //   k text PRIMARY KEY        ERROR: duplicate key value …
    //   k text UNIQUE             ERROR: duplicate key value …
    //   CREATE UNIQUE INDEX (k)   INSERT 0 0
    //
    // Three spellings of one rule, and only the third worked. PG answers `INSERT 0 0` to all three.
    // Reported by sentori as §3.22 at a fifth site; this is what made that site different from the
    // four v8.0.1 taught. 9.0.3 — "could not be probed" means exactly that: a collated tree that
    // `unique_probe_key` can ask has answered above, and reading every row after a miss made each
    // non-conflicting insert O(table).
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
    let want = collated_key_cell(key, column_pos, schema, false, Some(catalog));
    table.rows().iter().enumerate().any(|(row_idx, r)| {
        table.is_row_visible(row_idx, live)
            && r.values.get(column_pos).is_some_and(|v| {
                collated_key_cell(v, column_pos, schema, false, Some(catalog)) == want
            })
    })
}
