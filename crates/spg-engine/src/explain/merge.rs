use alloc::string::String;

use spg_sql::ast::{MergeStatement, Statement};

use super::{PlanNode, build_plan_tree, named};
use crate::{Engine, EngineError};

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
        let child = build_plan_tree(&joined, self);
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
