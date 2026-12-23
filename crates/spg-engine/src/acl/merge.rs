use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    Expr, FromClause, FromJoin, JoinKind, MergeAction, MergeStatement, SelectItem, SelectStatement,
};
use spg_storage::priv_bits;

use crate::bind_names::BaseOrder;
use crate::{Engine, EngineError};

use super::bare_table_ref;

impl Engine {
    pub(crate) fn acl_check_merge(&self, m: &MergeStatement) -> Result<(), EngineError> {
        if self.is_superuser() {
            return Ok(());
        }
        let mut items = Vec::new();
        let mut read_expr = |e: &Expr| {
            items.push(SelectItem::Expr {
                expr: e.clone(),
                alias: None,
            });
        };
        for clause in &m.clauses {
            clause.condition.iter().for_each(&mut read_expr);
            let (wanted, columns) = match &clause.action {
                MergeAction::Insert {
                    columns, values, ..
                } => {
                    values.iter().for_each(&mut read_expr);
                    (priv_bits::INSERT, columns.clone())
                }
                MergeAction::Update { assignments } => {
                    for (_, value) in assignments {
                        read_expr(value);
                    }
                    (
                        priv_bits::UPDATE,
                        assignments.iter().map(|(name, _)| name.clone()).collect(),
                    )
                }
                MergeAction::Delete => (priv_bits::DELETE, Vec::new()),
                MergeAction::DoNothing => continue,
            };
            if self.view_oid(&m.target).is_some() {
                self.require_view_write(&m.target, wanted, self.base_order(BaseOrder::TableFirst))?;
            } else if wanted == priv_bits::DELETE {
                self.acl_require(&m.target, wanted)?;
            } else {
                self.acl_require_write_columns(&m.target, &columns, wanted)?;
            }
        }
        read_expr(&m.on);
        let mut primary = bare_table_ref(m.target.clone());
        primary.alias = Some(String::from(m.target_name()));
        let mut joins = Vec::new();
        let reads_source = m.source_select.is_none() && !m.ctes.iter().any(|c| c.name == m.source);
        if reads_source {
            let mut table = bare_table_ref(m.source.clone());
            table.alias = Some(String::from(m.source_name()));
            joins.push(FromJoin {
                kind: JoinKind::Cross,
                table,
                on: None,
                using_cols: None,
                natural: false,
                comma: false,
            });
        }
        let image = |q: &str| matches!(q, "old" | "new") && q != m.source_name();
        let mut target_star = false;
        let mut source_star = false;
        for it in m.returning.iter().flatten() {
            match it {
                SelectItem::Wildcard => {
                    target_star = true;
                    source_star = true;
                }
                SelectItem::QualifiedWildcard(q) => {
                    target_star |= q == m.target_name() || image(q);
                    source_star |= q == m.source_name();
                }
                other => {
                    let mut item = other.clone();
                    if let SelectItem::Expr { expr, .. } = &mut item {
                        crate::dml::view_refs::each_column(expr, &mut |c| {
                            if c.qualifier.as_deref().is_some_and(image) {
                                c.qualifier = Some(String::from(m.target_name()));
                            }
                        });
                    }
                    items.push(item);
                }
            }
        }
        let sub = SelectStatement {
            from: Some(FromClause { primary, joins }),
            items,
            ..SelectStatement::default()
        };
        self.acl_require_calls(&sub)?;
        let mut reads = BTreeMap::new();
        self.collect_select_reads(&sub, &mut reads);
        if target_star {
            reads.entry(m.target.clone()).or_default().all = true;
        }
        if source_star && reads_source {
            reads.entry(m.source.clone()).or_default().all = true;
        }
        if reads
            .get(&m.target)
            .is_some_and(|r| !r.all && r.cols.is_empty())
        {
            reads.remove(&m.target);
        }
        for (table, read) in &reads {
            self.acl_require_read(table, read)?;
        }
        Ok(())
    }
}
