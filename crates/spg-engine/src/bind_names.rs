//! 9.2.0 — the relation names a statement wrote, bound to keys before it
//! runs.
//!
//! A relation in `public` is keyed by its bare name, so a bare `t` and a
//! written `public.t` were one string, and a lookup that found nothing on
//! the search path fell back to that key: with `public` off the path,
//! `ALTER TABLE t` reached `public.t` where PostgreSQL 18.6 says relation
//! "t" does not exist. The parser hands a written `public.t` over as
//! `public\0t`, which nothing is stored under; here a written schema is
//! bound exactly and a bare name along the path only. A bare name the path
//! does not reach becomes `\0t`, a key no relation has.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    AlterObjectKind, AlterPublicationAction, AlterTableTarget, CteBody, DeleteStatement,
    GrantObject, PublicationObject, PublicationScope, Statement, UpdateStatement,
};
use spg_sql::namespace::{PUBLIC, SEP, is_qualified};
use spg_storage::Catalog;

use crate::Engine;

impl Engine {
    pub(crate) fn bind_written_relations(&self, stmt: &mut Statement) {
        if self.sess().speaks_mysql {
            return;
        }
        let cat = self.active_catalog();
        shadowed_dml(cat, stmt);
        // `COMMENT ON COLUMN t.c`: the table part is a relation name
        if let Statement::CommentOn { kind, name, .. } = stmt
            && kind == "column"
            && let Some((table, column)) = name.rsplit_once('.')
        {
            let mut table = String::from(table);
            bind(cat, &mut table, true);
            *name = alloc::format!("{table}.{column}");
            return;
        }
        let mut relations = Vec::new();
        let mut indexes = Vec::new();
        let mut kept = Vec::new();
        written_names(stmt, &mut relations, &mut indexes, &mut kept);
        for name in relations {
            bind(cat, name, true);
        }
        // a name the statement records (a parent, a referenced table) is
        // recorded as the relation's key
        for name in kept {
            bind(cat, name, false);
        }
        // an index is found by rules of its own: a written `public.` is
        // dropped as it was before
        for name in indexes {
            if let Some(bare) = written_public(name) {
                *name = String::from(bare);
            } else if !is_qualified(name) && crate::system_catalog::index_off_path(cat, name) {
                *name = alloc::format!("{SEP}{name}");
            }
        }
    }
}

/// A write the engine makes itself, such as a parent's on one child, names
/// its target by a key no binding has read.
impl Engine {
    pub(crate) fn spell_exactly(&self, table: &mut String, qualified: bool) {
        if let Some(exact) = shadowed_target(self.active_catalog(), table, qualified) {
            *table = exact;
        }
    }

    pub(crate) fn exact_update(&self, stmt: &UpdateStatement) -> Option<UpdateStatement> {
        let table = shadowed_target(self.active_catalog(), &stmt.table, stmt.table_qualified)?;
        Some(UpdateStatement {
            table,
            ..stmt.clone()
        })
    }

    pub(crate) fn exact_delete(&self, stmt: &DeleteStatement) -> Option<DeleteStatement> {
        let table = shadowed_target(self.active_catalog(), &stmt.table, stmt.table_qualified)?;
        Some(DeleteStatement {
            table,
            ..stmt.clone()
        })
    }
}

/// A name written in `CREATE TABLE key (…)` that means the table itself.
pub(crate) fn names_itself(written: &str, key: &str) -> bool {
    let (schema, bare) = spg_sql::namespace::split_key(key);
    written == key
        || (!is_qualified(written) && written == bare)
        || (schema == PUBLIC && written_public(written) == Some(bare))
}

/// Spell a stored public key explicitly if name lookup can reach a namesake
/// or the search path cannot reach the view.
pub(crate) fn exact_name(cat: &Catalog, key: &str) -> String {
    if !is_qualified(key) {
        let stored = cat.in_this_database(key);
        let needs_schema = match cat.path_key(key) {
            Some(reached) => reached != stored,
            None => cat.views_all().contains_key(stored.as_ref()),
        };
        if needs_schema {
            return alloc::format!("{SEP}{PUBLIC}{SEP}{key}");
        }
    }
    String::from(key)
}

/// The target of a write as [`exact_name`] spells it, when `public` was
/// written and lookup along the path would miss that relation.
pub(crate) fn shadowed_target(cat: &Catalog, table: &str, qualified: bool) -> Option<String> {
    if !qualified || is_qualified(table) {
        return None;
    }
    Some(exact_name(cat, table)).filter(|exact| exact != table)
}

/// A relation read as written, as a name later lookups take to that same
/// relation: a written `public.t` stays public's when the path finds
/// another `t` first.
pub(crate) fn written_key(cat: &Catalog, name: String, qualified: bool) -> String {
    shadowed_target(cat, &name, qualified).unwrap_or(name)
}

/// The targets of `stmt` and of its WITH clause as [`shadowed_target`]
/// spells them, still read by their own names.
fn shadowed_dml(cat: &Catalog, stmt: &mut Statement) {
    let spell = |table: &mut String, qualified: bool, alias: Option<&mut Option<String>>| {
        let Some(exact) = shadowed_target(cat, table, qualified) else {
            return;
        };
        let name = core::mem::replace(table, exact);
        if let Some(alias) = alias {
            alias.get_or_insert(name);
        }
    };
    let ctes = match stmt {
        Statement::CreateIndex(c) => return spell(&mut c.table, c.table_qualified, None),
        Statement::Insert(i) => {
            spell(&mut i.table, i.table_qualified, Some(&mut i.alias));
            &mut i.ctes
        }
        Statement::Update(u) => {
            spell(&mut u.table, u.table_qualified, Some(&mut u.alias));
            &mut u.ctes
        }
        Statement::Delete(d) => {
            spell(&mut d.table, d.table_qualified, Some(&mut d.alias));
            &mut d.ctes
        }
        Statement::Select(s) => &mut s.ctes,
        Statement::Merge(m) => &mut m.ctes,
        Statement::Explain(e) => return shadowed_dml(cat, &mut e.inner),
        Statement::Prepare { body, .. } => return shadowed_dml(cat, body),
        _ => return,
    };
    for cte in ctes {
        match &mut cte.body {
            CteBody::Insert(i) => spell(&mut i.table, i.table_qualified, Some(&mut i.alias)),
            CteBody::Update(u) => spell(&mut u.table, u.table_qualified, Some(&mut u.alias)),
            CteBody::Delete(d) => spell(&mut d.table, d.table_qualified, Some(&mut d.alias)),
            CteBody::Select(_) | CteBody::Merge(_) => {}
        }
    }
}

/// The key of the relation a string names, `public.t` included.
pub(crate) fn key_of_text(cat: &Catalog, text: &str) -> Option<String> {
    let mut name = spg_sql::namespace::written_key_from_text(text);
    bind(cat, &mut name, true);
    cat.get(&name).map(|t| t.schema().name.clone())
}

/// The bare name of a written `public.x`.
fn written_public(name: &str) -> Option<&str> {
    name.strip_prefix(PUBLIC)?
        .strip_prefix(SEP)
        .filter(|bare| !bare.contains(SEP))
}

/// A relation a user made in `information_schema`, which the parser names
/// as the system view of that name (`__spg_info_ct`), bound to the user's.
pub(crate) fn user_information_schema_relations(
    cat: &Catalog,
    s: &mut spg_sql::ast::SelectStatement,
) {
    crate::qualify::for_each_relation_ref(s, &[], &mut |t, _| {
        let Some(bare) = t.name.strip_prefix("__spg_info_") else {
            return;
        };
        let key = spg_sql::namespace::written_relation_key("information_schema", bare);
        let key = cat.in_this_database(&key).into_owned();
        if holds(cat, &key) {
            t.name = key;
            t.qualified = true;
        }
    });
}

fn holds(cat: &Catalog, key: &str) -> bool {
    cat.get_by_key(key).is_some()
        || cat.views_all().contains_key(key)
        || cat.sequences_all().contains_key(key)
}

fn bind(cat: &Catalog, name: &mut String, exact: bool) {
    if let Some(bare) = written_public(name) {
        let key = cat.in_this_database(bare).into_owned();
        if !holds(cat, &key) {
            return;
        }
        // the stored key when the path takes the bare name to it; otherwise
        // (another schema's relation, or none) a spelling every lookup takes
        // exactly, since a bare key is looked up along the path
        *name = match cat.path_key(bare) {
            Some(other) if other == key => key,
            _ if exact => alloc::format!("{SEP}{PUBLIC}{SEP}{bare}"),
            _ => key,
        };
        return;
    }
    if is_qualified(name) {
        // a recorded name is the relation's key, a created database's included
        let key = cat.in_this_database(name);
        if !exact && holds(cat, &key) {
            *name = key.into_owned();
        }
        return;
    }
    match cat.path_key(name) {
        Some(key) => *name = key,
        None if holds(cat, &cat.in_this_database(name)) => {
            *name = alloc::format!("{SEP}{name}");
        }
        None => {}
    }
}

/// The table names in a publication's object list.
fn published_names(objs: &mut [PublicationObject]) -> impl Iterator<Item = &mut String> {
    objs.iter_mut().filter_map(|o| match o {
        PublicationObject::Table(t) => Some(&mut t.name),
        PublicationObject::Schema(_) => None,
    })
}

fn written_names<'a>(
    stmt: &'a mut Statement,
    rel: &mut Vec<&'a mut String>,
    idx: &mut Vec<&'a mut String>,
    kept: &mut Vec<&'a mut String>,
) {
    match stmt {
        Statement::DropTable { names, .. }
        | Statement::DropView { names, .. }
        | Statement::DropSequence { names, .. }
        | Statement::DropMaterializedView { names, .. }
        | Statement::Truncate { tables: names, .. } => rel.extend(names),
        Statement::LockTable { names, .. } => rel.extend(names),
        Statement::RefreshMaterializedView { name, .. }
        | Statement::DropTrigger { table: name, .. }
        | Statement::DropRule { table: name, .. }
        | Statement::RenameTrigger { table: name, .. }
        | Statement::RenameRule { table: name, .. }
        | Statement::ShowColumns(name) => rel.push(name),
        Statement::MysqlShow(s) => match &mut s.what {
            spg_sql::mysql_show::MysqlShown::Columns(name) => rel.push(name),
            spg_sql::mysql_show::MysqlShown::CreateDatabase { .. }
            | spg_sql::mysql_show::MysqlShown::Tables(_) => {}
        },
        Statement::Vacuum { tables, .. }
        | Statement::Analyze(tables)
        | Statement::MysqlMaintain(_, tables) => {
            rel.extend(tables.iter_mut().map(|r| &mut r.name));
        }
        Statement::DropIndex { name, table, .. } => {
            idx.push(name);
            rel.extend(table.as_mut());
        }
        Statement::AlterIndex(a) => idx.push(&mut a.name),
        Statement::CreateStatistics { table, .. } => rel.push(table),
        Statement::CreatePolicy(p) => rel.push(&mut p.table),
        Statement::AlterPolicy(p) => rel.push(&mut p.table),
        Statement::DropPolicy(p) => rel.push(&mut p.table),
        Statement::CreateTrigger(c) => rel.push(&mut c.table),
        Statement::CreateRule(c) => rel.push(&mut c.table),
        Statement::AlterSequence(s) => rel.push(&mut s.name),
        Statement::AlterViewOptions(a) => rel.push(&mut a.name),
        Statement::AlterTable(a) => {
            rel.push(&mut a.name);
            for t in &mut a.targets {
                match t {
                    AlterTableTarget::AddForeignKey(fk) => kept.push(&mut fk.parent_table),
                    AlterTableTarget::Inherit { parent, .. } => kept.push(parent),
                    AlterTableTarget::AttachPartition { child, .. }
                    | AlterTableTarget::DetachPartition { child, .. } => rel.push(child),
                    _ => {}
                }
            }
        }
        Statement::CreateTable(c) => {
            rel.extend(c.like_specs.iter_mut().map(|l| &mut l.source));
            kept.extend(&mut c.inherits);
            kept.extend(c.partition_of.as_mut().map(|p| &mut p.parent_name));
            // a table that references itself is not there yet
            let own = c.name.clone();
            kept.extend(
                c.foreign_keys
                    .iter_mut()
                    .map(|fk| &mut fk.parent_table)
                    .filter(|p| !names_itself(p, &own)),
            );
        }
        Statement::CreatePublication(p) => match &mut p.scope {
            PublicationScope::Objects(objs) => kept.extend(published_names(objs)),
            PublicationScope::AllTablesExcept(names) => kept.extend(names),
            PublicationScope::AllTables => {}
        },
        Statement::AlterPublication(p) => match &mut p.action {
            AlterPublicationAction::Add(objs)
            | AlterPublicationAction::Drop(objs)
            | AlterPublicationAction::Set(objs) => kept.extend(published_names(objs)),
            AlterPublicationAction::Options(_) => {}
        },
        Statement::Grant(g) | Statement::Revoke(g) => match &mut g.object {
            GrantObject::Tables(names) | GrantObject::Sequences(names) => rel.extend(names),
            _ => {}
        },
        Statement::AlterObjectRename { kind, name, .. }
        | Statement::AlterObjectOther { kind, name, .. }
        | Statement::AlterObjectOwner { kind, name, .. }
        | Statement::AlterObjectSetSchema { kind, name, .. }
            if matches!(
                kind,
                AlterObjectKind::View
                    | AlterObjectKind::MaterializedView
                    | AlterObjectKind::Sequence
            ) =>
        {
            rel.push(name);
        }
        // `REINDEX` and `CLUSTER` name a table or an index; `REINDEX
        // DATABASE` / `SYSTEM` name a database
        Statement::Maintain {
            kind,
            target: Some(t),
            ..
        } if !matches!(
            kind.without_verbose(),
            spg_sql::ast::MaintainKind::ReindexDatabase | spg_sql::ast::MaintainKind::ReindexSystem
        ) =>
        {
            idx.push(t)
        }
        Statement::CommentOn { kind, name, .. } => match kind.as_str() {
            "table" | "view" | "sequence" | "materialized" | "foreign" | "constraint"
            | "trigger" => rel.push(name),
            "index" => idx.push(name),
            _ => {}
        },
        Statement::Merge(m) => {
            let ctes: Vec<String> = m.ctes.iter().map(|c| c.name.clone()).collect();
            merges_in_ctes(&mut m.ctes, &ctes, rel);
            rel.push(&mut m.target);
            if m.source_select.is_none() && !ctes.contains(&m.source) {
                rel.push(&mut m.source);
            }
        }
        Statement::Select(s) => merges_in_ctes(&mut s.ctes, &[], rel),
        Statement::Insert(i) => merges_in_ctes(&mut i.ctes, &[], rel),
        Statement::Update(u) => merges_in_ctes(&mut u.ctes, &[], rel),
        Statement::Delete(d) => merges_in_ctes(&mut d.ctes, &[], rel),
        _ => {}
    }
}

/// The target and source a MERGE body in a WITH clause writes, bound like
/// a top-level MERGE's; the other bodies bind their targets as they run.
fn merges_in_ctes<'a>(
    ctes: &'a mut [spg_sql::ast::Cte],
    outer: &[String],
    rel: &mut Vec<&'a mut String>,
) {
    let mut visible: Vec<String> = outer.to_vec();
    visible.extend(ctes.iter().map(|c| c.name.clone()));
    for cte in ctes {
        let CteBody::Merge(m) = &mut cte.body else {
            continue;
        };
        let mut seen = visible.clone();
        seen.extend(m.ctes.iter().map(|c| c.name.clone()));
        merges_in_ctes(&mut m.ctes, &visible, rel);
        rel.push(&mut m.target);
        if m.source_select.is_none() && !seen.contains(&m.source) {
            rel.push(&mut m.source);
        }
    }
}

/// A relation as SQL that reaches it whatever the search path says.
/// A relation's catalog key as SQL that reads back to it whatever the
/// search path.
pub(crate) fn key_sql(key: &str) -> String {
    if key.starts_with(Catalog::INTERNAL_NAME_MARKER) {
        return alloc::format!("\"{}\"", key.replace('"', "\"\""));
    }
    spg_sql::namespace::written_sql(key, true)
}

pub(crate) fn relation_sql(cat: &Catalog, name: &str) -> String {
    let key = cat
        .get(name)
        .map_or_else(|| name.into(), |t| t.schema().name.clone());
    if key.starts_with(Catalog::INTERNAL_NAME_MARKER) {
        return alloc::format!("\"{}\"", key.replace('"', "\"\""));
    }
    spg_sql::namespace::written_sql(&key, true)
}
