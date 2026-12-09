//! The columns of a joined row, each qualified by its item's alias.

use alloc::vec::Vec;

use spg_sql::ast::JoinKind;
use spg_storage::ColumnSchema;

use super::JoinedPeer;

/// The primary's columns, then each peer's, as `alias.column`. A side an
/// outer join null-extends holds NULLs whatever its item declares: the
/// peer of a LEFT or FULL join, and every item before a RIGHT or FULL one.
pub(super) fn build(
    primary_alias: &str,
    primary_cols: &[ColumnSchema],
    joined: &[JoinedPeer<'_>],
) -> Vec<ColumnSchema> {
    // the qualified copy carries every field: a dropped collation sorted a
    // join by bytes, a dropped enum switched the dialect fold off (an empty
    // result), a dropped scalar-function marker made a whole row a record
    let carry = |alias: &str, col: &ColumnSchema, nulled: bool| {
        let mut c = col.clone();
        c.name = alloc::format!("{alias}.{}", c.name);
        c.nullable |= nulled;
        c
    };
    let extends_before = |at: usize| {
        (joined[at..].iter()).any(|p| matches!(p.kind, JoinKind::Right | JoinKind::FullOuter))
    };
    let mut combined: Vec<ColumnSchema> = (primary_cols.iter())
        .map(|c| carry(primary_alias, c, extends_before(0)))
        .collect();
    for (i, peer) in joined.iter().enumerate() {
        let nulled =
            matches!(peer.kind, JoinKind::Left | JoinKind::FullOuter) || extends_before(i + 1);
        combined.extend(peer.cols.iter().map(|c| carry(&peer.alias, c, nulled)));
    }
    combined
}
