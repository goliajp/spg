//! The columns a MySQL INSERT's column list, an UPDATE's SET or an `ON
//! DUPLICATE KEY UPDATE` writes,
//! spelled as their table declares them. MySQL names a column without
//! regard to case, so `SET qty = …` writes the column `Qty`; SPG looks
//! a target up by its exact name, and the lexer folds an unquoted one.

use alloc::string::String;

use spg_storage::ColumnSchema;

/// Each `(target, expression)` pair's target respelled as one of `cols`;
/// a qualified target (`P.Qty`, `p.Qty`) keeps its qualifier.
pub(crate) fn respell<E>(assignments: &mut [(String, E)], cols: &[ColumnSchema]) {
    for (target, _) in assignments {
        let (prefix, name) = match target.rsplit_once('.') {
            Some((q, n)) => (Some(String::from(q)), String::from(n)),
            None => (None, target.clone()),
        };
        if let Some(declared) = cols.iter().find(|c| c.name.eq_ignore_ascii_case(&name)) {
            *target = match prefix {
                Some(q) => alloc::format!("{q}.{}", declared.name),
                None => declared.name.clone(),
            };
        }
    }
}

/// Each of an INSERT's column names respelled as one of `cols`.
pub(crate) fn respell_names(names: &mut [String], cols: &[ColumnSchema]) {
    for n in names {
        if let Some(declared) = cols.iter().find(|c| c.name.eq_ignore_ascii_case(n)) {
            n.clone_from(&declared.name);
        }
    }
}
