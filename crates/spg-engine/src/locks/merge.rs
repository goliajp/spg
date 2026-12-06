//! MERGE: a locking USING subquery and correlated locking subqueries in
//! its WHEN clauses.
//!
//! PostgreSQL 18.6 reads MERGE as a join of the source and the target —
//! inner when every clause is WHEN MATCHED, outer on the side a NOT MATCHED
//! clause keeps. A USING subquery that locks locks what a derived table in
//! that join would (`ON t.id = s.id AND s.id = 1` with only WHEN MATCHED
//! locks one source row); a subquery in a WHEN clause runs for the rows
//! that clause is about.

use alloc::vec::Vec;

use spg_sql::ast::{
    FromJoin, JoinKind, MergeAction, MergeMatched, MergeStatement, SelectItem, SelectStatement,
};

use super::correlated::take_locking_correlated;
use super::relations::parse_select;
use crate::{Engine, EngineError};

impl Engine {
    pub(super) fn lock_merge(&mut self, m: &mut MergeStatement) -> Result<(), EngineError> {
        let mut joined = self.merge_join_input(m)?;
        if joined
            .from
            .as_ref()
            .and_then(|f| f.primary.lateral_subquery.as_deref())
            .is_some_and(|s| s.locking.is_some())
        {
            self.lock_locking_derived(&mut joined)?;
            if let Some(src) = m.source_select.as_deref_mut() {
                src.locking = None;
            }
        }
        let ctes: Vec<_> = m.ctes.iter().map(|c| c.name.clone()).collect();
        let (mut matched, mut source_only, mut target_only) = (Vec::new(), Vec::new(), Vec::new());
        for c in &mut m.clauses {
            let mut found = Vec::new();
            if let Some(cond) = c.condition.as_mut() {
                found.extend(take_locking_correlated(cond));
            }
            match &mut c.action {
                MergeAction::Insert { values, .. } => {
                    for v in values {
                        found.extend(take_locking_correlated(v));
                    }
                }
                MergeAction::Update { assignments } => {
                    for (_, v) in assignments {
                        found.extend(take_locking_correlated(v));
                    }
                }
                _ => {}
            }
            match c.matched {
                MergeMatched::Matched => matched.extend(found),
                MergeMatched::NotMatched => source_only.extend(found),
                MergeMatched::NotMatchedBySource => target_only.extend(found),
            }
        }
        for it in m.returning.iter_mut().flatten() {
            if let SelectItem::Expr { expr, .. } = it {
                matched.extend(take_locking_correlated(expr));
            }
        }
        let pairs = self.merge_join(m, JoinKind::Inner)?;
        self.lock_runs(matched, &pairs, &ctes)?;
        let Some(f) = pairs.from.as_ref() else {
            return Ok(());
        };
        let (src, tgt) = (f.primary.clone(), f.joins[0].table.clone());
        let unmatched = |keep: spg_sql::ast::TableRef, other: spg_sql::ast::TableRef| {
            // `keep`'s rows for which no row of `other` meets ON.
            let mut rows = pairs.clone();
            let mut none = parse_select("SELECT 1 FROM (SELECT 1) x")?;
            if let (Some(r), Some(n)) = (rows.from.as_mut(), none.from.as_mut()) {
                r.primary = keep;
                r.joins.clear();
                n.primary = other;
            }
            none.where_ = Some(m.on.clone());
            rows.where_ = Some(spg_sql::ast::Expr::Exists {
                subquery: alloc::boxed::Box::new(none),
                negated: true,
            });
            Ok::<_, EngineError>(rows)
        };
        let source = unmatched(src.clone(), tgt.clone())?;
        self.lock_runs(source_only, &source, &ctes)?;
        let target = unmatched(tgt, src)?;
        self.lock_runs(target_only, &target, &ctes)
    }

    pub(crate) fn merge_join_input(
        &self,
        m: &MergeStatement,
    ) -> Result<SelectStatement, EngineError> {
        let keeps_source = m
            .clauses
            .iter()
            .any(|c| c.matched == MergeMatched::NotMatched);
        let keeps_target = m
            .clauses
            .iter()
            .any(|c| c.matched == MergeMatched::NotMatchedBySource);
        let kind = match (keeps_source, keeps_target) {
            (false, false) => JoinKind::Inner,
            (true, false) => JoinKind::Left,
            (false, true) => JoinKind::Right,
            (true, true) => JoinKind::FullOuter,
        };
        self.merge_join(m, kind)
    }

    /// `SELECT 1 FROM source s <kind> JOIN target t ON <on>`.
    fn merge_join(
        &self,
        m: &MergeStatement,
        kind: JoinKind,
    ) -> Result<SelectStatement, EngineError> {
        let name = |key: &str, alias: Option<&str>| {
            let alias = alias.map_or_else(alloc::string::String::new, |a| {
                alloc::format!(" AS \"{}\"", a.replace('"', "\"\""))
            });
            let written =
                spg_sql::namespace::written_sql(key, spg_sql::namespace::is_qualified(key));
            alloc::format!("{written}{alias}")
        };
        // a subquery source has no name; it is put in place below
        let source = if m.source_select.is_some() {
            "subquery"
        } else {
            &m.source
        };
        let mut sel = parse_select(&alloc::format!(
            "SELECT 1 FROM {} CROSS JOIN {}",
            name(source, m.source_alias.as_deref()),
            name(&m.target, m.target_alias.as_deref())
        ))?;
        sel.ctes = m.ctes.clone();
        if let Some(f) = sel.from.as_mut() {
            if let Some(src) = &m.source_select {
                f.primary.lateral_subquery = Some(src.clone());
                f.primary.unnest_column_aliases = m.source_column_aliases.clone();
                f.primary.name = alloc::string::String::from("subquery");
                f.primary.qualified = false;
            }
            if let Some(j) = f.joins.first_mut() {
                *j = FromJoin {
                    kind,
                    table: j.table.clone(),
                    on: Some(m.on.clone()),
                    using_cols: None,
                    natural: false,
                    comma: false,
                };
            }
        }
        Ok(sel)
    }
}
