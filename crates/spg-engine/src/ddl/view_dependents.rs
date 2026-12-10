//! What a DROP of a relation finds depending on it: the views reading
//! it, and the foreign keys pointing at it.

use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;

use super::body_collations::BodyIndex;
use crate::{Engine, EngineError, QueryResult};

/// The routine bodies a statement reads, once: none until a view's drop
/// first asks. A body's reads stay as bound when it was made, and a
/// routine dropped since is skipped, so one reading serves every view the
/// statement takes.
pub(crate) type Bodies = Option<Rc<BodyIndex>>;

/// What a DROP VIEW reaches beyond the views it names.
struct ViewDrop {
    walk: super::function_deps::Walk,
    type_uses: Vec<super::type_drop::TypeUses>,
    /// the refusal's lines, and how the cascade notice names each object
    lines: Vec<String>,
    told: Vec<String>,
}

impl Engine {
    /// The bodies `slot` holds, read now if it holds none.
    pub(crate) fn read_bodies(&self, slot: &mut Bodies) -> Rc<BodyIndex> {
        let read = slot.get_or_insert_with(|| Rc::new(BodyIndex::of(self.active_catalog())));
        Rc::clone(read)
    }

    /// v7.17.0 Phase 1.2 — `DROP VIEW [IF EXISTS] name [, name…]`.
    pub(crate) fn exec_drop_view(
        &mut self,
        names: &[String],
        if_exists: bool,
        cascade: bool,
    ) -> Result<QueryResult, EngineError> {
        self.drop_views(names, if_exists, cascade, &mut None)
    }

    /// `DROP VIEW`, the routine bodies read at most once into `bodies`.
    /// Every name is looked up before anything is refused or dropped, and
    /// every dependent of every view is in the one refusal or notice.
    pub(crate) fn drop_views(
        &mut self,
        names: &[String],
        if_exists: bool,
        cascade: bool,
        bodies: &mut Bodies,
    ) -> Result<QueryResult, EngineError> {
        let mut keys: Vec<String> = Vec::new();
        for name in names {
            // v7.39 (round 469) — a bare DROP names the session's
            // temporary view first, the way `Catalog::drop_table` resolves a temporary table.
            // A name already bound to its key (a temporary view's
            // `__spg_temp_N__v`) is a key, not a name to look up along the path.
            let key = self.active_catalog().view_key(name);
            if !self.active_catalog().views_all().contains_key(&key) {
                self.drop_target_missing("view", name, if_exists)?;
                continue;
            }
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
        if keys.is_empty() {
            return Ok(QueryResult::CommandOk {
                affected: 0,
                modified_catalog: false,
            });
        }
        let found = self.view_drop_walk(&keys, bodies);
        if !found.lines.is_empty() && !cascade {
            let what = match keys.as_slice() {
                [one] => alloc::format!(
                    "view {}",
                    super::sequence_drop::shown_relation(self.active_catalog(), one)
                ),
                _ => String::from("desired object(s)"),
            };
            let them = if keys.len() == 1 { "it" } else { "them" };
            return Err(EngineError::Unsupported(alloc::format!(
                "cannot drop {what} because other objects depend on {them}\nDETAIL:  {}\n\
                 HINT:  Use DROP ... CASCADE to drop the dependent objects too.",
                found.lines.join("\n")
            )));
        }
        self.notice_dropped(&found.told);
        // what depends through routines first, then the uses themselves
        let index = Rc::clone(found.walk.bodies());
        self.take_dependents(found.walk.into_deps())?;
        for plan in found.type_uses {
            self.drop_type_uses(plan, &index)?;
        }
        let mut removed = 0usize;
        for key in keys {
            if !self.active_catalog_mut().drop_view(&key) {
                continue;
            }
            removed += 1;
            self.active_catalog_mut()
                .clear_object_owner(spg_storage::NonTableKind::View, &key);
            // the session's list holds the name its own view was made under,
            // whether the DROP named it so or by its key
            let own = self.sess().names.temp_prefix.as_deref();
            if own.is_some_and(|p| spg_sql::namespace::relname(&key).starts_with(p)) {
                let logical = String::from(spg_storage::shown_relname(&key));
                self.sess_mut().temp_views.remove(&logical);
                self.refresh_temp_prefix();
            }
        }
        Ok(QueryResult::CommandOk {
            affected: removed,
            modified_catalog: removed > 0 && self.catalog_change_is_committed(),
        })
    }

    /// What dropping the views `keys` reaches: for each, the uses of its
    /// row type, then the views and routines reading it, each with what
    /// depends on it after it; the last view named first, as PostgreSQL
    /// 18.6 lists them.
    fn view_drop_walk(&self, keys: &[String], bodies: &mut Bodies) -> ViewDrop {
        use super::function_deps::{Dependent as Reached, Walk};
        let index = self.read_bodies(bodies);
        let named = keys.iter().map(|k| Reached::Relation(k.clone()));
        let mut walk = Walk::named(Rc::clone(&index), named);
        let mut parts = Vec::new();
        for key in keys {
            let start = walk.mark();
            let on = alloc::format!(
                "view {}",
                super::sequence_drop::shown_relation(self.active_catalog(), key)
            );
            let mut direct = self.relation_direct(key, &index);
            direct.sort_by_key(|(at, _)| core::cmp::Reverse(*at));
            for (_, d) in direct {
                self.visit(d, &on, &mut walk);
            }
            let end = walk.mark();
            let plan = self.plan_type_uses(key, &[], &mut walk);
            parts.push((start, end, plan));
        }
        let (mut lines, mut told) = (Vec::new(), Vec::new());
        for (start, end, plan) in parts.iter().rev() {
            lines.extend(self.type_lines(plan));
            told.extend(self.type_told(plan));
            for (d, on) in walk.between(*start, *end) {
                lines.push(alloc::format!("{d} depends on {on}"));
                told.push(d);
            }
        }
        let type_uses = parts.into_iter().map(|(.., plan)| plan).collect();
        ViewDrop {
            walk,
            type_uses,
            lines,
            told,
        }
    }

    /// Take the views `views` (key, whether materialized) with CASCADE,
    /// as dependents of something a DROP takes, the routine bodies read
    /// at most once into `bodies`.
    pub(crate) fn drop_dependent_views(
        &mut self,
        views: impl IntoIterator<Item = (String, bool)>,
        bodies: &mut Bodies,
    ) -> Result<(), EngineError> {
        for (view, materialized) in views {
            if materialized {
                self.exec_drop_materialized_view(&[view], true)?;
            } else {
                self.drop_views(&[view], true, true, bodies)?;
            }
        }
        Ok(())
    }

    /// The views and materialized views that read `name`, transitively:
    /// a view over a view is as broken by the drop as the first one.
    pub(crate) fn dependent_views(
        &self,
        name: &str,
    ) -> Vec<(alloc::string::String, alloc::string::String)> {
        use spg_sql::ast::Statement;
        let reads = |body: &str, target: &str| -> bool {
            let Ok(Statement::Select(mut sel)) = spg_sql::parser::parse_stored_statement(body)
            else {
                return false;
            };
            // the body's names as catalog keys, which carry a created database's name
            key_relations(&mut sel, self.active_catalog());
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
        let targets = crate::constraints::partition_fks::referenced_tables(cat, target);
        let mut out = Vec::new();
        for tname in cat.table_names() {
            if tname.eq_ignore_ascii_case(target) {
                continue;
            }
            let Some(t) = cat.get_by_key(&tname) else {
                continue;
            };
            for fk in &t.schema().foreign_keys {
                if targets
                    .iter()
                    .any(|p| fk.parent_table.eq_ignore_ascii_case(p))
                {
                    out.push((
                        tname.clone(),
                        crate::system_catalog::pg_fk_conname(t, fk, &tname),
                    ));
                }
            }
        }
        out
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

/// Each relation of a body as its catalog key, for matching a dependency:
/// a name no longer reached by the path (an empty one) is the database's
/// `public` one, which is what a bare name was bound to when stored.
pub(crate) fn key_relations(s: &mut spg_sql::ast::SelectStatement, cat: &spg_storage::Catalog) {
    crate::qualify::for_each_relation_ref(s, &[], &mut |t, _| {
        t.name = crate::qualify::stored_relation_key(cat, &t.name, t.qualified)
            .unwrap_or_else(|| cat.in_this_database(&t.name).into_owned());
        t.qualified = true;
    });
}
