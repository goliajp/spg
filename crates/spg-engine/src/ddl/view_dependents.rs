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
    pub(crate) fn drop_views(
        &mut self,
        names: &[String],
        if_exists: bool,
        cascade: bool,
        bodies: &mut Bodies,
    ) -> Result<QueryResult, EngineError> {
        let mut removed = 0usize;
        for name in names {
            // 9.0.0 — as for a table: a view another view reads cannot go without taking it.
            if self.active_catalog().view(name).is_some() {
                self.settle_view_dependents("view", name, &[], cascade, bodies)?;
            }
            // v7.39 (round 469) — a bare DROP names the session's
            // temporary view first, the way `Catalog::drop_table` resolves a temporary table.
            let key = self.active_catalog().view_key(name);
            let was_present = self.active_catalog_mut().drop_view(&key);
            if was_present {
                self.active_catalog_mut()
                    .clear_object_owner(spg_storage::NonTableKind::View, &key);
            }
            if was_present && key != *name {
                self.sess_mut().temp_views.remove(name);
                self.refresh_temp_prefix();
            }
            if !was_present {
                self.drop_target_missing("view", name, if_exists)?;
            }
            if was_present {
                removed += 1;
            }
        }
        Ok(QueryResult::CommandOk {
            affected: removed,
            modified_catalog: removed > 0 && self.catalog_change_is_committed(),
        })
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

    /// 9.0.0 — refuse the drop, or take the dependents with it: the views
    /// over the relation, and the foreign keys `fks` (`(child, constraint)`)
    /// that point at it, which go with CASCADE while their tables stay.
    pub(super) fn settle_view_dependents(
        &mut self,
        kind: &str,
        name: &str,
        fks: &[(String, String)],
        cascade: bool,
        bodies: &mut Bodies,
    ) -> Result<(), EngineError> {
        // the relation's row type goes with it, and the columns of that type
        let bodies = self.read_bodies(bodies);
        let cat = self.active_catalog();
        let key = cat
            .get(name)
            .map_or_else(|| cat.view_key(name), |t| t.schema().name.clone());
        let mut walk = super::function_deps::Walk::named(Rc::clone(&bodies), []);
        let plan = self.plan_type_uses(&key, &[], &mut walk);
        // refused, every dependent is in the one refusal: the type's uses, then the rest
        let type_uses = if cascade {
            Vec::new()
        } else {
            self.type_lines(&plan)
        };
        // taken with CASCADE, every dependent is in the one notice too
        let mut dropped = Vec::new();
        if cascade {
            dropped = self.type_told(&plan);
            self.take_dependents(walk.into_deps())?;
            self.drop_type_uses(plan, &bodies)?;
        }
        let deps = self.dependent_views(&key);
        if deps.is_empty() && fks.is_empty() && type_uses.is_empty() {
            self.notice_dropped(&dropped);
            return Ok(());
        }
        let lines = self.dependent_lines(kind, &key, &deps, fks);
        if !cascade {
            let mut detail = String::new();
            let all = type_uses.iter().chain(lines.iter().map(|(line, _)| line));
            for (i, line) in all.enumerate() {
                let head = if i == 0 { "DETAIL:  " } else { "" };
                detail.push_str(&alloc::format!("{head}{line}\n"));
            }
            let shown = super::sequence_drop::shown_relation(self.active_catalog(), &key);
            return Err(EngineError::Unsupported(alloc::format!(
                "cannot drop {kind} {shown} because other objects depend on it\n\
                 {detail}HINT:  Use DROP ... CASCADE to drop the dependent objects too."
            )));
        }
        dropped.extend(
            lines.iter().map(|(_, line)| {
                String::from(line.strip_prefix("drop cascades to ").unwrap_or(line))
            }),
        );
        self.notice_dropped(&dropped);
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

    /// Each dependent as the refusal and the cascade notice word it, in
    /// PostgreSQL's order: a constraint among the views over the relation
    /// by when it was made, a view over a view after the one it reads.
    fn dependent_lines(
        &self,
        kind: &str,
        key: &str,
        deps: &[(String, String)],
        fks: &[(String, String)],
    ) -> Vec<(String, String)> {
        let cat = self.active_catalog();
        let shown = |k: &str| super::sequence_drop::shown_relation(cat, k);
        let name = shown(key);
        let constraint = |(child, con): &(String, String)| {
            let child = shown(child);
            (
                alloc::format!("constraint {con} on table {child} depends on table {name}"),
                alloc::format!("drop cascades to constraint {con} on table {child}"),
            )
        };
        let oid_of = |f: &(String, String)| {
            crate::system_catalog::constraint_oids::table_constraint_oid(cat, &f.0, &f.1)
        };
        let mut fks: Vec<_> = fks.iter().map(|f| (oid_of(f), f)).collect();
        fks.sort_by_key(|(oid, _)| *oid);
        let mut fks = fks.into_iter().peekable();
        let mut out = Vec::new();
        // depth first, each level by when it was made: a view, then the views over it
        let oid = |k: &str| crate::system_catalog::relation_oid(cat, k);
        let mut ordered: Vec<&(String, String)> = Vec::new();
        let mut stack: Vec<&str> = alloc::vec![key];
        while let Some(at) = stack.pop() {
            let mut level: Vec<&(String, String)> = deps
                .iter()
                .filter(|(_, on)| on.eq_ignore_ascii_case(at))
                .collect();
            level.sort_by_key(|(d, _)| oid(d));
            let pos = ordered
                .iter()
                .position(|(d, _)| d == at)
                .map_or(0, |p| p + 1);
            for (i, d) in level.iter().enumerate() {
                ordered.insert(pos + i, d);
            }
            stack.extend(level.iter().rev().map(|(d, _)| d.as_str()));
        }
        let kind_of = |k: &str| {
            if cat.materialized_views().contains_key(k) {
                "materialized view"
            } else {
                "view"
            }
        };
        for (dep, on) in ordered {
            let direct = on.eq_ignore_ascii_case(key);
            if direct {
                let oid = crate::system_catalog::relation_oid(cat, dep);
                while let Some((_, f)) = fks.next_if(|(o, _)| *o < oid) {
                    out.push(constraint(f));
                }
            }
            let on_kind = if direct { kind } else { kind_of(on) };
            let dep_kind = kind_of(dep);
            out.push((
                alloc::format!(
                    "{dep_kind} {} depends on {on_kind} {}",
                    shown(dep),
                    shown(on)
                ),
                alloc::format!("drop cascades to {dep_kind} {}", shown(dep)),
            ));
        }
        out.extend(fks.map(|(_, f)| constraint(f)));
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
