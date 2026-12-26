use alloc::string::String;

use spg_sql::ast::Expr;
use spg_sql::namespace;
use spg_storage::ColumnSchema;

use super::{
    BuiltPlan, PlanNode, TargetDisplay, conjoined, est_scan_rows, est_width, index_name_for_cond,
    named, pg_cond, real_range_rows, split_index_cond, unqualified,
};
use crate::{Engine, index_access};

pub(super) struct Scan<'a> {
    pub(super) name: &'a str,
    pub(super) alias: Option<&'a str>,
    pub(super) where_: Option<&'a Expr>,
    pub(super) cte_names: &'a [String],
    pub(super) index_only: bool,
    pub(super) only: bool,
    pub(super) target_display: TargetDisplay,
}

pub(super) fn scan_node(engine: &Engine, scan: Scan<'_>) -> BuiltPlan {
    let Scan {
        name,
        alias,
        where_,
        cte_names,
        only,
        target_display,
        ..
    } = scan;
    let shown = namespace::bare_of(name);
    let alias_suffix = named::alias_suffix(shown, name, alias);
    if cte_names.iter().any(|c| c == name) {
        let mut n = PlanNode::new(alloc::format!(
            "CTE Scan on {}{alias_suffix}",
            crate::dml::statement_names::written(name)
        ));
        if let Some(w) = where_ {
            n.attrs
                .push(alloc::format!("Filter: {}", pg_cond(&unqualified(w))));
        }
        return n.into();
    }
    // a partitioned table scans its surviving leaves, and an inheritance
    // parent scans itself and its descendants
    let cat = engine.active_catalog();
    let cols = cat
        .get(name)
        .map(|t| t.schema().columns.clone())
        .unwrap_or_default();
    let key = &engine.relation_key(name);
    let members = if crate::partition::is_partition_parent(cat, key) {
        crate::partition_prune::kept_leaves(cat, key, where_)
    } else if !only && crate::partition::has_inheritance_children(cat, key) {
        let mut m = alloc::vec![key.clone()];
        m.extend(crate::partition::inheritance_descendants(cat, key));
        Some(m)
    } else {
        None
    };
    if let Some(members) = members {
        let label = alias.unwrap_or(namespace::relname(name));
        let typed = |w: &Expr| crate::explain_typed::cond(engine, &cols, w);
        return named::hierarchy_scan(members, label, where_, typed, target_display);
    }
    ordinary_scan(engine, &scan, &cols, shown, &alias_suffix).into()
}

struct OrdinaryScan<'a> {
    engine: &'a Engine,
    scan: &'a Scan<'a>,
    cols: &'a [ColumnSchema],
    shown: &'a str,
    alias_suffix: &'a str,
    table_rows: u64,
    width: u64,
}

fn ordinary_scan(
    engine: &Engine,
    scan: &Scan<'_>,
    cols: &[ColumnSchema],
    shown: &str,
    alias_suffix: &str,
) -> PlanNode {
    let seek = scan
        .where_
        .is_some_and(|w| uses_index_seek(engine, scan, w));
    let table = engine.active_catalog().get(scan.name);
    let options = OrdinaryScan {
        engine,
        scan,
        cols,
        shown,
        alias_suffix,
        table_rows: table.map_or(0, |t| t.rows().len() as u64),
        width: table.map_or(8, |t| est_width(&t.schema().columns)),
    };
    // an index-only walk can serve a range wider than the seek's selectivity ceiling
    let mut node = if seek || scan.index_only {
        options.index_scan()
    } else {
        options.seq_scan()
    };
    node.scan_alias = scan.alias.map(String::from);
    node
}

fn uses_index_seek(engine: &Engine, scan: &Scan<'_>, where_: &Expr) -> bool {
    let Some(table) = engine.active_catalog().get(scan.name) else {
        return false;
    };
    let cols = &table.schema().columns;
    let alias = scan.alias.unwrap_or(scan.name);
    let snap = engine.current_snapshot();
    // the full-text GIN seek also needs an EvalContext this planner does not build
    index_access::try_index_seek(
        where_,
        cols,
        engine.active_catalog(),
        table,
        alias,
        &snap,
        engine.sess().speaks_mysql,
    )
    .is_some()
        || index_access::try_gin_jsonb_seek(where_, cols, table, alias, &snap).is_some()
}

impl OrdinaryScan<'_> {
    fn index_scan(&self) -> PlanNode {
        let Scan {
            name,
            alias,
            where_,
            index_only,
            ..
        } = *self.scan;
        let label = alias.unwrap_or(name);
        let split = where_.map(|w| split_index_cond(self.engine, name, label, w));
        let seek_cond = split.as_ref().and_then(|(cond, _)| *cond).or(where_);
        let index = self.index_name(label, seek_cond);
        let verb = if index_only {
            "Index Only Scan using"
        } else {
            "Index Scan using"
        };
        let index = namespace::bare_of(&index);
        let mut node = PlanNode::new(alloc::format!(
            "{verb} {index} on {}{}",
            self.shown,
            self.alias_suffix
        ));
        if let Some((Some(cond), residual)) = split {
            node.attrs.push(alloc::format!(
                "Index Cond: {}",
                crate::explain_typed::index_cond(self.engine, self.cols, &unqualified(cond))
            ));
            if !residual.is_empty() {
                let shown: alloc::vec::Vec<_> = residual.iter().map(|e| self.filter(e)).collect();
                node.attrs
                    .push(alloc::format!("Filter: {}", conjoined(&shown)));
            }
        } else if let Some(w) = where_ {
            node.attrs.push(alloc::format!(
                "Index Cond: {}",
                crate::explain_typed::index_cond(self.engine, self.cols, w)
            ));
        }
        // estimate the conjunct the scan seeks, excluding its residual filter
        let rows = real_range_rows(self.engine, name, alias, seek_cond)
            .unwrap_or_else(|| est_scan_rows(self.table_rows, where_, true));
        node.cost = Some((0.15, 0.15 + 8.0 + rows as f64 * 0.01, rows, self.width));
        node
    }

    fn index_name(&self, label: &str, seek_cond: Option<&Expr>) -> String {
        let name = self.scan.name;
        seek_cond
            .and_then(|c| index_name_for_cond(self.engine, name, label, c))
            .or_else(|| {
                self.engine.active_catalog().get(name).and_then(|t| {
                    t.indices()
                        .iter()
                        .find(|i| {
                            matches!(
                                i.kind,
                                spg_storage::IndexKind::BTree(_)
                                    | spg_storage::IndexKind::BTreeMulti(_)
                            )
                        })
                        .map(|i| i.name.clone())
                })
            })
            .unwrap_or_else(|| alloc::format!("{name}_idx"))
    }

    fn filter(&self, expr: &Expr) -> String {
        crate::explain_typed::cond(self.engine, self.cols, &unqualified(expr))
    }

    fn seq_scan(&self) -> PlanNode {
        let Scan {
            name,
            alias,
            where_,
            ..
        } = *self.scan;
        let mut node = PlanNode::new(alloc::format!(
            "Seq Scan on {}{}",
            self.shown,
            self.alias_suffix
        ));
        if let Some(w) = where_ {
            node.attrs
                .push(alloc::format!("Filter: {}", self.filter(w)));
        }
        let rows = real_range_rows(self.engine, name, alias, where_)
            .unwrap_or_else(|| est_scan_rows(self.table_rows, where_, false));
        let filter_cost = if where_.is_some() {
            self.table_rows as f64 * 0.0025
        } else {
            0.0
        };
        let total = 1.0 + self.table_rows as f64 * 0.01 + filter_cost;
        node.cost = Some((0.0, total, rows, self.width));
        node
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_members_follow_partition_pruning() {
        let mut engine = Engine::new();
        for sql in [
            "CREATE TABLE part (id int) PARTITION BY RANGE (id)",
            "CREATE TABLE hi PARTITION OF part FOR VALUES FROM (10) TO (20)",
            "CREATE TABLE lo PARTITION OF part FOR VALUES FROM (0) TO (10)",
        ] {
            engine.execute(sql).unwrap();
        }
        let plan = |filter: &Expr| {
            scan_node(
                &engine,
                Scan {
                    name: "part",
                    alias: Some("t"),
                    where_: Some(filter),
                    cte_names: &[],
                    index_only: false,
                    only: false,
                    target_display: TargetDisplay::Members,
                },
            )
        };
        let only_lo = spg_sql::parser::parse_expression("id = 2").unwrap();
        let one = plan(&only_lo);
        assert_eq!(one.node.head, "Seq Scan on lo t");
        assert_eq!(one.node.scan_alias.as_deref(), Some("t"));
        let [member] = one.members.as_slice() else {
            panic!("expected only the surviving member");
        };
        assert_eq!(member.relation(), "lo");
        assert_eq!(member.alias, "t");

        let outside_all = spg_sql::parser::parse_expression("id = 99").unwrap();
        let none = plan(&outside_all);
        assert_eq!(none.node.head, "Result");
        assert_eq!(none.node.attrs, ["One-Time Filter: false"]);
        assert_eq!(none.members.first().map(|member| member.relation()), None);
    }
}
