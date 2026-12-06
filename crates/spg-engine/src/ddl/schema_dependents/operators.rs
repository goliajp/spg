use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::OperatorKey;

use crate::Engine;

impl Engine {
    pub(super) fn schema_operator_views(
        &self,
        listed: &[(String, &'static str, String)],
        operators: &BTreeMap<String, OperatorKey>,
    ) -> BTreeMap<usize, Vec<String>> {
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
        let mut views: Vec<_> = owners.into_iter().collect();
        views.sort_by_key(|(view, _)| crate::system_catalog::relation_oid(cat, view));
        let mut grouped = BTreeMap::<_, Vec<_>>::new();
        for (view, at) in views {
            grouped.entry(at).or_default().push(view);
        }
        grouped
    }
}
