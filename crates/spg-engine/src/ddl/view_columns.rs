//! The columns a relation in a view's FROM gives its `*`.

use alloc::string::String;
use alloc::vec::Vec;

use crate::Engine;

impl Engine {
    /// The column names `name` has as written in a FROM: a table's own, or
    /// a view's output columns, which PostgreSQL 18.6 fixes into a view
    /// over it (`CREATE VIEW vv AS SELECT * FROM v` reads back
    /// `SELECT id, x FROM v`, and keeps two columns when `v` gains a third).
    /// `None` when it names neither.
    pub(super) fn relation_column_names(&self, name: &str, qualified: bool) -> Option<Vec<String>> {
        let cat = self.active_catalog();
        if let Some(table) = cat.get_written(name, qualified) {
            return Some(
                table
                    .schema()
                    .columns
                    .iter()
                    .map(|c| c.name.clone())
                    .collect(),
            );
        }
        let view = cat.view_written(name, qualified)?;
        let spg_sql::ast::Statement::Select(body) =
            spg_sql::parser::parse_statement(&view.body).ok()?
        else {
            return None;
        };
        let columns = self.view_output_columns(&body, &view.columns).ok()?;
        Some(columns.into_iter().map(|(n, _)| n).collect())
    }
}

/// The columns an unqualified `*` lists over `rels` (label, columns)
/// joined by `joins`, as PostgreSQL 18.6 lists them: a USING or NATURAL
/// join's shared columns once and first, then the rest of the left side,
/// then the rest of the right. Each carries the relation it is read from;
/// a FULL join's shared column carries none.
pub(super) fn star_columns(
    rels: &[(String, Vec<String>)],
    joins: &[spg_sql::ast::FromJoin],
) -> Vec<(Option<String>, String)> {
    use spg_sql::ast::JoinKind;
    let Some(((first, cols), rest)) = rels.split_first() else {
        return Vec::new();
    };
    let mut out: Vec<(Option<String>, String)> = cols
        .iter()
        .map(|c| (Some(first.clone()), c.clone()))
        .collect();
    for ((label, cols), j) in rest.iter().zip(joins) {
        let shared: Vec<String> = if j.natural {
            let mut common: Vec<String> = Vec::new();
            for (_, n) in &out {
                if cols.contains(n) && !common.contains(n) {
                    common.push(n.clone());
                }
            }
            common
        } else {
            j.using_cols.clone().unwrap_or_default()
        };
        let right = cols
            .iter()
            .filter(|c| !shared.contains(c))
            .map(|c| (Some(label.clone()), c.clone()));
        if shared.is_empty() {
            out.extend(right);
            continue;
        }
        let merged: Vec<(Option<String>, String)> = shared
            .iter()
            .map(|c| match j.kind {
                JoinKind::FullOuter => (None, c.clone()),
                JoinKind::Right => (Some(label.clone()), c.clone()),
                _ => (
                    out.iter()
                        .find(|(_, n)| n == c)
                        .and_then(|(q, _)| q.clone()),
                    c.clone(),
                ),
            })
            .collect();
        let left = out.into_iter().filter(|(_, n)| !shared.contains(n));
        out = merged.into_iter().chain(left).chain(right).collect();
    }
    out
}
