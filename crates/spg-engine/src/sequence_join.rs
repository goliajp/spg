//! A sequence among several FROM items (`FROM s, t`, `FROM s JOIN t ON …`).
//!
//! PostgreSQL reads a sequence as a one-row relation wherever a relation
//! may stand. The one-relation SELECT answers it directly; the join
//! executor only knows tables, so each sequence item becomes the derived
//! table `(SELECT * FROM s) s`, which that one-relation path answers.

use alloc::boxed::Box;
use alloc::vec::Vec;

use spg_sql::ast::{FromClause, SelectItem, SelectStatement, TableRef};

impl crate::Engine {
    /// `stmt` with every sequence item of its FROM list made a derived
    /// table; `None` when it names no sequence.
    pub(crate) fn sequences_as_derived(&self, stmt: &SelectStatement) -> Option<SelectStatement> {
        let from = stmt.from.as_ref()?;
        let is_sequence = |t: &TableRef| self.names_sequence(t);
        if !is_sequence(&from.primary) && !from.joins.iter().any(|j| is_sequence(&j.table)) {
            return None;
        }
        let mut out = stmt.clone();
        let from = out.from.as_mut()?;
        if is_sequence(&from.primary) {
            from.primary = derived(from.primary.clone());
        }
        for join in &mut from.joins {
            if is_sequence(&join.table) {
                join.table = derived(join.table.clone());
            }
        }
        Some(out)
    }

    /// `t` is a plain relation name that reaches a sequence and no table.
    fn names_sequence(&self, t: &TableRef) -> bool {
        let plain = t.lateral_subquery.is_none()
            && t.unnest_expr.is_none()
            && t.generate_series_args.is_none()
            && t.jsonb_each_text_arg.is_none()
            && t.table_fn_call.is_none()
            && t.rows_from.is_none()
            && t.json_table.is_none()
            && t.xml_table.is_none();
        plain
            && self
                .active_catalog()
                .get_written(&t.name, t.qualified)
                .is_none()
            && self.active_catalog().sequence(&t.name).is_some()
    }
}

/// `(SELECT * FROM t) alias`, the alias being the one written or else the
/// sequence's key, which qualified column references were bound to.
fn derived(t: TableRef) -> TableRef {
    let alias = t.alias.clone().unwrap_or_else(|| t.name.clone());
    let relation = TableRef { alias: None, ..t };
    let body = SelectStatement {
        items: alloc::vec![SelectItem::Wildcard],
        from: Some(FromClause {
            primary: relation,
            joins: Vec::new(),
        }),
        ..Default::default()
    };
    TableRef {
        name: alias.clone(),
        alias: Some(alias),
        lateral_subquery: Some(Box::new(body)),
        ..Default::default()
    }
}
