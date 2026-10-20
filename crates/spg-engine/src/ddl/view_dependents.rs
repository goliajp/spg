//! What a DROP of a relation finds depending on it: the views reading
//! it, and the foreign keys pointing at it.

use alloc::string::String;
use alloc::vec::Vec;

use crate::{Engine, EngineError};

impl Engine {
    /// The views and materialized views that read `name`, transitively:
    /// a view over a view is as broken by the drop as the first one.
    pub(crate) fn dependent_views(
        &self,
        name: &str,
    ) -> Vec<(alloc::string::String, alloc::string::String)> {
        use spg_sql::ast::Statement;
        let reads = |body: &str, target: &str| -> bool {
            let Ok(Statement::Select(mut sel)) = spg_sql::parser::parse_statement(body) else {
                return false;
            };
            crate::substitute::select_reads_relation(&mut sel, target)
        };
        let mut found: Vec<(alloc::string::String, alloc::string::String)> = Vec::new();
        let mut frontier = alloc::vec![alloc::string::String::from(name)];
        while let Some(target) = frontier.pop() {
            let cat = self.active_catalog();
            let mut hits: Vec<alloc::string::String> = Vec::new();
            let seen = |f: &[(alloc::string::String, alloc::string::String)], n: &str| {
                f.iter().any(|(d, _)| d.eq_ignore_ascii_case(n))
            };
            for (vname, def) in cat.views_all() {
                if vname.eq_ignore_ascii_case(&target) || seen(&found, vname) {
                    continue;
                }
                if reads(&def.body, &target) {
                    hits.push(vname.clone());
                }
            }
            for (mname, body) in cat.materialized_views() {
                if mname.eq_ignore_ascii_case(&target) || seen(&found, mname) {
                    continue;
                }
                if reads(body, &target) {
                    hits.push(mname.clone());
                }
            }
            for h in hits {
                frontier.push(h.clone());
                found.push((h, target.clone()));
            }
        }
        found
    }

    /// The foreign keys on other tables that point at `target`, as
    /// `(child table, constraint name)` in catalog order: DROP TABLE and
    /// TRUNCATE refuse while one exists. A self-reference is left out.
    pub(crate) fn referencing_foreign_keys(
        &self,
        target: &str,
    ) -> Vec<(alloc::string::String, alloc::string::String)> {
        let cat = self.active_catalog();
        let mut out = Vec::new();
        for tname in cat.table_names() {
            if tname.eq_ignore_ascii_case(target) {
                continue;
            }
            let Some(t) = cat.get_by_key(&tname) else {
                continue;
            };
            for fk in &t.schema().foreign_keys {
                if fk.parent_table.eq_ignore_ascii_case(target) {
                    out.push((
                        tname.clone(),
                        crate::system_catalog::pg_fk_conname(t, fk, &tname),
                    ));
                }
            }
        }
        out
    }

    /// 9.0.0 — PostgreSQL's refusal, word for word. Measured: the DETAIL
    /// names EVERY dependent, one per line, and a dependent of a
    /// dependent says which one it hangs off.
    pub(super) fn dependent_views_refusal(
        kind: &str,
        name: &str,
        dependents: &[(alloc::string::String, alloc::string::String)],
    ) -> EngineError {
        let mut detail = alloc::string::String::new();
        for (i, (dep, on)) in dependents.iter().enumerate() {
            let head = if i == 0 { "DETAIL:  " } else { "" };
            let on_kind = if on.eq_ignore_ascii_case(name) {
                kind
            } else {
                "view"
            };
            detail.push_str(&alloc::format!(
                "{head}view {dep} depends on {on_kind} {on}\n"
            ));
        }
        EngineError::Unsupported(alloc::format!(
            "cannot drop {kind} {name} because other objects depend on it\n\
             {detail}HINT:  Use DROP ... CASCADE to drop the dependent objects too."
        ))
    }

    /// 9.0.0 — refuse the drop, or take the dependents with it.
    pub(super) fn settle_view_dependents(
        &mut self,
        kind: &str,
        name: &str,
        cascade: bool,
    ) -> Result<(), EngineError> {
        // the relation's row type goes with it, and the columns of that type
        let cat = self.active_catalog();
        let key = cat
            .get(name)
            .map_or_else(|| cat.view_key(name), |t| t.schema().name.clone());
        self.settle_type_uses(kind, &key, cascade)?;
        let deps = self.dependent_views(&key);
        if deps.is_empty() {
            return Ok(());
        }
        let shown = |k: &str| super::sequence_drop::shown_relation(self.active_catalog(), k);
        if !cascade {
            let named: Vec<_> = deps.iter().map(|(d, on)| (shown(d), shown(on))).collect();
            return Err(Self::dependent_views_refusal(kind, &shown(&key), &named));
        }
        if deps.len() == 1 {
            self.notice(alloc::format!(
                "drop cascades to view {}",
                shown(&deps[0].0)
            ));
        } else {
            let mut msg = alloc::format!("drop cascades to {} other objects", deps.len());
            for (i, (dep, _)) in deps.iter().enumerate() {
                let head = if i == 0 { "\nDETAIL:  " } else { "\n" };
                msg.push_str(&alloc::format!(
                    "{head}drop cascades to view {}",
                    shown(dep)
                ));
            }
            self.notice(msg);
        }
        // deepest first: a view over a view goes before the view it reads
        for (v, _) in deps.into_iter().rev() {
            if self.active_catalog().materialized_views().contains_key(&v) {
                self.active_catalog_mut().drop_materialized_view_source(&v);
                self.active_catalog_mut().drop_table(&v);
            } else {
                self.active_catalog_mut().drop_view(&v);
            }
        }
        Ok(())
    }

    /// `DROP COLUMN` refused while views read the column: each reader, oldest
    /// first, followed by the views over it, as PostgreSQL lists them.
    pub(super) fn column_readers_refusal(
        &self,
        tbl: &str,
        column: &str,
        readers: &[(&'static str, String)],
    ) -> EngineError {
        let cat = self.active_catalog();
        let shown = |k: &str| super::sequence_drop::shown_relation(cat, k);
        let kind = |k: &str| {
            if cat.materialized_views().contains_key(k) {
                "materialized view"
            } else {
                "view"
            }
        };
        let key = cat
            .get(tbl)
            .map_or_else(|| tbl.into(), |t| t.schema().name.clone());
        let on = alloc::format!("column {column} of table {}", shown(&key));
        let mut detail: Vec<String> = Vec::new();
        let mut listed: Vec<&str> = Vec::new();
        for (k, v) in readers {
            detail.push(alloc::format!("{k} {} depends on {on}", shown(v)));
            listed.push(v);
            for (dep, of) in self.dependent_views(v) {
                if readers.iter().all(|(_, r)| *r != dep) {
                    let (dk, ok) = (kind(&dep), kind(&of));
                    detail.push(alloc::format!(
                        "{dk} {} depends on {ok} {}",
                        shown(&dep),
                        shown(&of)
                    ));
                }
            }
        }
        EngineError::Unsupported(alloc::format!(
            "cannot drop {on} because other objects depend on it\nDETAIL:  {}\n\
             HINT:  Use DROP ... CASCADE to drop the dependent objects too.",
            detail.join("\n")
        ))
    }
}
