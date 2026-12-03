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
    AlterObjectKind, AlterPublicationAction, AlterTableTarget, GrantObject, PublicationObject,
    PublicationScope, Statement,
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
        hidden_targets(stmt, &mut |target, alias| {
            let key = cat.in_this_database(target).into_owned();
            if is_qualified(target) || cat.path_key(target).is_none_or(|k| k == key) {
                return;
            }
            // its columns are still written by its own name
            alias.get_or_insert_with(|| target.clone());
            *target = alloc::format!("{PUBLIC}{SEP}{target}");
            bind(cat, target, true);
        });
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

/// What an INSERT, UPDATE or DELETE writes under a schema it wrote out, in
/// WITH queries too: the parser keeps a written `public.t` as `t` and a
/// flag, and its triggers and rules are found by the name alone.
fn hidden_targets(stmt: &mut Statement, f: &mut dyn FnMut(&mut String, &mut Option<String>)) {
    use spg_sql::ast::CteBody;
    let ctes = match stmt {
        Statement::Select(s) => &mut s.ctes,
        Statement::Insert(i) => {
            if i.table_qualified {
                f(&mut i.table, &mut i.alias);
            }
            &mut i.ctes
        }
        Statement::Update(u) => {
            if u.table_qualified {
                f(&mut u.table, &mut u.alias);
            }
            &mut u.ctes
        }
        Statement::Delete(d) => {
            if d.table_qualified {
                f(&mut d.table, &mut d.alias);
            }
            &mut d.ctes
        }
        Statement::Merge(m) => &mut m.ctes,
        _ => return,
    };
    for c in ctes {
        match &mut c.body {
            CteBody::Insert(i) if i.table_qualified => f(&mut i.table, &mut i.alias),
            CteBody::Update(u) if u.table_qualified => f(&mut u.table, &mut u.alias),
            CteBody::Delete(d) if d.table_qualified => f(&mut d.table, &mut d.alias),
            _ => {}
        }
    }
}

/// A name written in `CREATE TABLE key (…)` that means the table itself.
pub(crate) fn names_itself(written: &str, key: &str) -> bool {
    let (schema, bare) = spg_sql::namespace::split_key(key);
    written == key
        || (!is_qualified(written) && written == bare)
        || (schema == PUBLIC && written_public(written) == Some(bare))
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
            spg_sql::mysql_show::MysqlShown::CreateDatabase { .. } => {}
        },
        Statement::Vacuum { tables, .. } | Statement::Analyze(tables) => {
            rel.extend(tables.iter_mut().map(|r| &mut r.name));
        }
        Statement::DropIndex { name, table, .. } => {
            idx.push(name);
            rel.extend(table.as_mut());
        }
        Statement::AlterIndex(a) => idx.push(&mut a.name),
        Statement::CreatePolicy(p) => rel.push(&mut p.table),
        Statement::AlterPolicy(p) => rel.push(&mut p.table),
        Statement::DropPolicy(p) => rel.push(&mut p.table),
        Statement::CreateTrigger(c) => rel.push(&mut c.table),
        Statement::CreateRule(c) => rel.push(&mut c.table),
        Statement::CreateStatistics { table, .. } => kept.push(table),
        Statement::AlterSequence(s) => rel.push(&mut s.name),
        Statement::AlterViewOptions(a) => rel.push(&mut a.name),
        Statement::AlterTable(a) => {
            rel.push(&mut a.name);
            for t in &mut a.targets {
                if let AlterTableTarget::AddForeignKey(fk) = t {
                    kept.push(&mut fk.parent_table);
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
        // `REINDEX` and `CLUSTER` name a table or an index
        Statement::Maintain {
            target: Some(t), ..
        } => idx.push(t),
        Statement::CommentOn { kind, name, .. } => match kind.as_str() {
            "table" | "view" | "sequence" | "materialized" | "foreign" | "constraint"
            | "trigger" => rel.push(name),
            "index" => idx.push(name),
            _ => {}
        },
        Statement::Merge(m) => {
            let ctes: Vec<String> = m.ctes.iter().map(|c| c.name.clone()).collect();
            rel.push(&mut m.target);
            if m.source_select.is_none() && !ctes.contains(&m.source) {
                rel.push(&mut m.source);
            }
        }
        _ => {}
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
