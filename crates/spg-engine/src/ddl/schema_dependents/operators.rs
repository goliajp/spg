use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::OperatorKey;

use crate::Engine;

impl Engine {
    pub(super) fn schema_operator_views(
        &self,
        listed: &[(String, &'static str, String)],
        operators: &BTreeMap<String, OperatorKey>,
    ) -> BTreeMap<usize, Vec<(String, String)>> {
        let mut owners = BTreeMap::new();
        for (at, (id, kind, _)) in listed.iter().enumerate() {
            if *kind == "operator" {
                for (view, _, _) in self.views_using_operator(&operators[id], None) {
                    // a view using several of the dropped operators follows the last one
                    owners.insert(view, at);
                }
            }
        }
        let cat = self.active_catalog();
        let oid = |view: &str| crate::system_catalog::relation_oid(cat, view);
        let mut direct: Vec<_> = owners.iter().collect();
        direct.sort_by_key(|(view, _)| oid(view));
        let mut grouped = BTreeMap::<_, Vec<_>>::new();
        let mut seen = BTreeSet::new();
        for (view, &at) in direct {
            let key = &listed[at].0;
            let mut dependencies = BTreeMap::<_, Vec<_>>::new();
            for (child, parent) in self.dependent_views(view) {
                dependencies.entry(parent).or_default().push(child);
            }
            let mut pending = alloc::vec![(view.clone(), key.clone())];
            while let Some((view, parent)) = pending.pop() {
                if owners.get(&view).is_some_and(|&owner| owner > at) || !seen.insert(view.clone())
                {
                    continue;
                }
                if let Some(mut children) = dependencies.remove(&view) {
                    children.sort_by_key(|child| oid(child));
                    pending.extend(
                        children
                            .into_iter()
                            .rev()
                            .map(|child| (child, view.clone())),
                    );
                }
                grouped.entry(at).or_default().push((view, parent));
            }
        }
        grouped
    }
}
