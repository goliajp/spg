use alloc::string::String;

use spg_sql::ast::{JoinKind, MergeStatement, Statement};

use super::{JoinPlan, PlanNode, build_plan_tree_with_join, named};
use crate::dml::merge_stats::{MergeStage, MergeStageKind, MergeStats};
use crate::{Engine, EngineError};

pub(super) fn apply_merge_stats(root: &mut PlanNode, stats: MergeStats) {
    if let Some(stages) = &stats.stages {
        let mut group = PlanNode::new(String::from("Merge Stages"));
        group.actual = stats.candidates.map(|n| (None, n as u64));
        group.children = stages.iter().map(stage_plan).collect();
        root.children = alloc::vec![group];
        root.cost = None;
    } else {
        annotate_merge_join(&mut root.children[0], &stats);
    }
    root.merge_stats = Some(stats);
}

fn stage_plan(stage: &MergeStage) -> PlanNode {
    let join_type = match (&stage.kind, stage.keeps_unmatched) {
        (_, false) => "Inner",
        (MergeStageKind::Member, true) => "Right",
        (MergeStageKind::Unmatched, true) => "Left",
    };
    let head = match join_type {
        "Inner" => String::from("Nested Loop"),
        _ => alloc::format!("Nested Loop {join_type} Join"),
    };
    let mut join = measured(head, stage.candidates);
    join.join_type = Some(join_type);
    join.attrs
        .push(alloc::format!("Join Filter: {}", stage.join_filter));
    let source = match stage.kind {
        MergeStageKind::Member => "Merge Source",
        MergeStageKind::Unmatched => "Materialized Unmatched Source",
    };
    let mut source = measured(String::from(source), stage.inputs.source_rows);
    if !stage.inputs.source_member_names.is_empty() {
        source.head = String::from("Append");
        source.children = stage
            .inputs
            .source_member_names
            .iter()
            .zip(&stage.inputs.source_member_rows)
            .map(|(name, &rows)| measured(named::on_relation("Merge Source Scan", name), rows))
            .collect();
    }
    join.children.push(source);
    join.children.push(measured(
        named::on_relation("Seq Scan", &stage.target),
        stage.inputs.target_rows,
    ));
    join
}

fn measured(head: String, rows: usize) -> PlanNode {
    let mut node = PlanNode::new(head);
    node.actual = Some((None, rows as u64));
    node
}

fn annotate_merge_join(join: &mut PlanNode, stats: &MergeStats) {
    if let Some(candidates) = stats.candidates {
        join.actual = Some((None, candidates as u64));
    }
    let Some(inputs) = &stats.inputs else {
        return;
    };
    let mut sides = join.children.iter_mut().filter(|child| !child.no_arrow);
    if let Some(source) = sides.next() {
        source.actual = Some((None, inputs.source_rows as u64));
        if source.head == "Append" && source.children.len() == inputs.source_member_rows.len() {
            for (member, &count) in source.children.iter_mut().zip(&inputs.source_member_rows) {
                member.actual = Some((None, count as u64));
            }
        }
    }
    if let Some(target) = sides.next() {
        // the join illustration may contain a Hash wrapper; the scan supplied the measured input
        let scanned = if target.head == "Hash" {
            &mut target.children[0]
        } else {
            target
        };
        scanned.actual = Some((None, inputs.target_rows as u64));
    }
}

impl Engine {
    pub(super) fn merge_plan_tree(&self, merge: &MergeStatement) -> Result<PlanNode, EngineError> {
        if let Some(source) = &merge.source_select {
            if merge.ctes.is_empty() {
                self.acl_check_select(source)?;
            } else {
                let mut scoped = (**source).clone();
                scoped.ctes.splice(..0, merge.ctes.iter().cloned());
                self.acl_check_select(&scoped)?;
            }
        }
        let joined = Statement::Select(self.merge_join_input(merge)?);
        self.describe_prepared_checked(&joined)?;
        let Statement::Select(joined) = joined else {
            unreachable!()
        };
        let target = self.relation_key(&merge.target);
        let catalog = self.active_catalog();
        let plan = if crate::partition::is_partition_parent(catalog, &target)
            || crate::partition::has_inheritance_children(catalog, &target)
        {
            JoinPlan::Select
        } else {
            JoinPlan::MergePairs
        };
        let mut child = build_plan_tree_with_join(&joined, self, plan);
        let kind = joined.from.as_ref().expect("MERGE has a join").joins[0].kind;
        child.join_type = Some(match kind {
            JoinKind::Inner => "Inner",
            JoinKind::Left => "Left",
            JoinKind::Right => "Right",
            JoinKind::FullOuter => "Full",
            _ => unreachable!("MERGE has an inner or outer join"),
        });
        let name = spg_sql::namespace::bare_of(&merge.target);
        let mut root = PlanNode::new(named::on_relation("Merge", &merge.target));
        if merge.target_name() != name {
            root.head.push(' ');
            root.head.push_str(merge.target_name());
        }
        root.merge_target = Some((String::from(name), String::from(merge.target_name())));
        root.cost = child.cost.map(|(cs, ct, _, _)| (cs, ct, 0, 0));
        root.children.push(child);
        Ok(root)
    }
}
