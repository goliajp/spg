//! The relation a plan's node names, shown without its schema, as PG18
//! does, and read as a name each lookup takes to it.

use alloc::string::String;

use spg_sql::ast::Expr;

use super::{
    BuiltPlan, PlanNode, Scan, TargetDisplay, TargetMember, current_of_scan, scan_node, unqualified,
};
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

/// ` <alias>` after a relation's name; an alias that only repeats the
/// name, bare or with its schema, is left out, as PG18 leaves it out.
pub(super) fn alias_suffix(shown: &str, name: &str, alias: Option<&str>) -> String {
    match alias {
        Some(a) if a != name && a != shown => alloc::format!(" {a}"),
        _ => String::new(),
    }
}

pub(super) fn hierarchy_scan(
    keys: alloc::vec::Vec<String>,
    label: &str,
    where_: Option<&Expr>,
    typed: impl Fn(&Expr) -> String,
    target_display: TargetDisplay,
) -> BuiltPlan {
    let mut members = alloc::vec::Vec::new();
    let mut scan = |key: String, alias: String| {
        let relation = spg_sql::namespace::relname(&key);
        let suffix = alias_suffix(relation, relation, Some(&alias));
        let mut node = PlanNode::new(alloc::format!("Seq Scan on {relation}{suffix}"));
        if target_display == TargetDisplay::Members {
            members.push(TargetMember {
                key,
                alias: alias.clone(),
            });
        }
        node.scan_alias = Some(alias);
        if let Some(w) = where_ {
            node.attrs
                .push(alloc::format!("Filter: {}", typed(&unqualified(w))));
        }
        node
    };
    let mut keys = keys.into_iter();
    let node = match keys.next() {
        None => {
            let mut node = PlanNode::new(String::from("Result"));
            node.attrs.push(String::from("One-Time Filter: false"));
            node
        }
        Some(one) if keys.as_slice().is_empty() => scan(one, String::from(label)),
        Some(first) => {
            let mut node = PlanNode::new(String::from("Append"));
            for (i, key) in core::iter::once(first).chain(keys).enumerate() {
                node.children
                    .push(scan(key, alloc::format!("{label}_{}", i + 1)));
            }
            node
        }
    };
    BuiltPlan { node, members }
}

/// An UPDATE's or a DELETE's plan: the write over the scan of its relation,
/// both under the statement's alias.
pub(super) fn write_plan(
    engine: &Engine,
    verb: &str,
    table: &str,
    qualified: bool,
    alias: Option<&str>,
    where_: Option<&Expr>,
) -> PlanNode {
    let shown = spg_sql::namespace::bare_of(table);
    let head = alloc::format!("{verb} on {shown}{}", alias_suffix(shown, table, alias));
    let name = reached(engine, table, qualified);
    let mut scan = scan_node(
        engine,
        Scan {
            name: &name,
            alias,
            where_,
            cte_names: &[],
            index_only: false,
            only: true,
            target_display: TargetDisplay::Ordinary,
        },
    )
    .node;
    current_of_scan(&mut scan, where_);
    let mut root = PlanNode::new(head);
    root.cost = scan.cost.map(|(cs, ct, _, _)| (cs, ct, 0, 0));
    root.children.push(scan);
    root
}
