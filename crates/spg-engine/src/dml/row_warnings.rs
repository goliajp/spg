//! What the assignments of a MySQL session's UPDATE warn of, by row: MySQL
//! 9.7 assigns, checks and writes one row before it takes up the next, so
//! SHOW WARNINGS lists them row by row.

use alloc::vec::Vec;

use spg_storage::Value;

use crate::MysqlWarning;

#[derive(Default)]
pub(crate) struct RowWarnings {
    /// each with the position of its row
    list: Vec<(usize, MysqlWarning)>,
    /// the rows in the order the statement takes them, when an ORDER BY says
    pub(super) order: Option<Vec<usize>>,
}

impl RowWarnings {
    pub(super) fn extend(&mut self, pos: usize, warnings: Vec<MysqlWarning>) {
        self.list.extend(warnings.into_iter().map(|w| (pos, w)));
    }

    /// Only those of the rows of `planned`, which is in position order.
    pub(super) fn keep(&mut self, planned: &[(usize, Vec<Value<'static>>)]) {
        let kept = |p: &usize| planned.binary_search_by_key(p, |(q, _)| *q).is_ok();
        self.list.retain(|(p, _)| kept(p));
    }

    /// Those of a statement that has passed its checks.
    pub(super) fn all(self) -> Vec<MysqlWarning> {
        let mut list = self.list;
        if list.is_empty() {
            return Vec::new();
        }
        let turns: Option<hashbrown::HashMap<usize, usize>> = (self.order.as_ref()).map(|o| {
            o.iter()
                .enumerate()
                .map(|(turn, pos)| (*pos, turn))
                .collect()
        });
        list.sort_by_key(|(pos, _)| match &turns {
            Some(t) => t.get(pos).copied().unwrap_or(usize::MAX),
            None => *pos,
        });
        list.into_iter().map(|(_, w)| w).collect()
    }
}
