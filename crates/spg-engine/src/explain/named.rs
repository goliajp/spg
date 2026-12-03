//! The relation a plan's node names, shown without its schema, as PG18
//! does, and read as a name each lookup takes to it.

use alloc::string::String;

use spg_sql::ast::Expr;

use super::{PlanNode, scan_node};
use crate::Engine;

/// The head of a write's node.
pub(super) fn on_relation(verb: &str, table: &str) -> String {
    alloc::format!("{verb} on {}", spg_sql::namespace::bare_of(table))
}

/// The relation a plan scans.
pub(super) fn reached(engine: &Engine, name: &str, qualified: bool) -> String {
    crate::bind_names::shadowed_target(engine.active_catalog(), name, qualified)
        .unwrap_or_else(|| String::from(name))
}

/// The scan under an UPDATE or a DELETE.
pub(super) fn write_scan(
    engine: &Engine,
    table: &str,
    qualified: bool,
    where_: Option<&Expr>,
) -> PlanNode {
    let name = reached(engine, table, qualified);
    scan_node(engine, &name, None, where_, &[], false, true)
}
