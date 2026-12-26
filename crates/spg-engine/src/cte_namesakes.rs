//! A name written with its schema means the relation, never a CTE:
//! `with nr as (…) select … from public.nr` reads the table, as PostgreSQL
//! 18.6 does. While a SELECT's CTEs are installed under their names, its
//! schema-qualified references to a CTE's namesake are marked, so nothing
//! that resolves a CTE by name takes them for it.

use alloc::borrow::Cow;
use alloc::collections::BTreeSet;
use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec::Vec;

use spg_sql::ast::{Cte, CteBody, SelectStatement, TableRef};
use spg_sql::namespace::relname;
use spg_storage::{Catalog, SequenceDef, Table, ViewDef};

use crate::dml::with_scope::{self, ANY_CASE, Scoped};
use crate::dml::{collect_cte_body_reads, statement_names};
use crate::{Engine, EngineError};

mod select_marks;

/// A rename whose old name carries this prefix marks the schema-qualified
/// references to the rest of it.
const MARK: &str = "\u{1}mark\u{1}";
/// The name a marked reference carries, ahead of the one it was written as.
const NAMED: &str = "__spg_named_";

/// A relation a marked reference names, kept for it while the CTEs take
/// their names.
pub(crate) enum Kept {
    Table(Arc<Table>),
    View(ViewDef),
    Sequence(SequenceDef),
}

/// What a rename asking for a marking pass does to the schema-qualified
/// reference `t`; any other rename leaves it alone.
fn mark(t: &mut TableRef, old: &str) {
    if let Some(name) = old.strip_prefix(MARK)
        && relname(&t.name).eq_ignore_ascii_case(name)
        && !t.name.starts_with(NAMED)
    {
        // its columns are still qualified by the name it was written as
        if t.alias.is_none() {
            t.alias = Some(relname(&t.name).to_string());
        }
        t.name = alloc::format!("{NAMED}{}", t.name);
    }
}

/// Whether `name` is a schema-qualified reference marked while a CTE has
/// its name: the relation is kept aside, not where its name leads.
pub(crate) fn is_marked(name: &str) -> bool {
    name.starts_with(NAMED)
}

/// A reference to a renamed WITH query the rename has missed.
fn missed(name: &str) -> EngineError {
    EngineError::Unsupported(alloc::format!(
        "CTE name {:?} shadows an existing table; rename the CTE",
        statement_names::written(name)
    ))
}

/// `name` as the old name of a rename in this session.
fn old_name(name: &str, mysql: bool) -> Cow<'_, str> {
    if mysql {
        Cow::Owned(alloc::format!("{ANY_CASE}{name}"))
    } else {
        Cow::Borrowed(name)
    }
}

/// The names `s` reads that none of its own WITH lists answers for.
fn free<S: Scoped>(s: &mut S, mysql: bool) -> BTreeSet<String> {
    let mut read = BTreeSet::new();
    with_scope::free_names(s, mysql, &mut read);
    read
}

fn holds(read: &BTreeSet<String>, name: &str, mysql: bool) -> bool {
    read.contains(name) || (mysql && read.iter().any(|r| same(r, name, true)))
}

/// A WITH query that writes and has no RETURNING clause has no rows to read:
/// refused, before any of them runs, where the statement or a query it is in
/// scope for names it.
fn refuse_reads_of_no_rows(
    ctes: &mut [Cte],
    mysql: bool,
    stmt_reads: impl FnOnce() -> BTreeSet<String>,
) -> Result<(), EngineError> {
    let no_rows = |c: &Cte| match &c.body {
        CteBody::Select(_) => false,
        CteBody::Insert(b) => b.returning.is_none(),
        CteBody::Update(b) => b.returning.is_none(),
        CteBody::Delete(b) => b.returning.is_none(),
        CteBody::Merge(b) => b.returning.is_none(),
    };
    if !ctes.iter().any(no_rows) {
        return Ok(());
    }
    let stmt = stmt_reads();
    let bodies: Vec<_> = (ctes.iter_mut())
        .map(|c| free(&mut c.body, mysql))
        .collect();
    let recursive = ctes.iter().any(|c| c.recursive);
    for (i, cte) in ctes.iter().enumerate().filter(|(_, c)| no_rows(c)) {
        let in_scope = |j: usize| j > i || (recursive && j != i);
        let mut others = bodies.iter().enumerate();
        if holds(&stmt, &cte.name, mysql)
            || others.any(|(j, read)| in_scope(j) && holds(read, &cte.name, mysql))
        {
            return Err(EngineError::Unsupported(alloc::format!(
                "WITH query \"{}\" does not have a RETURNING clause",
                cte.name
            )));
        }
    }
    Ok(())
}

/// Whether two names are one relation's in this session.
fn same(a: &str, b: &str, mysql: bool) -> bool {
    a == b || (mysql && a.eq_ignore_ascii_case(b))
}

impl Engine {
    /// Rename every WITH query of `ctes` to a name no relation can have, and
    /// the statement `stmt`'s references to them, through `rename`; what
    /// `reads` reads must name none of them after. A reference written with a
    /// schema is none to a query, and stays as it is. The names the statement
    /// reads, the queries' as they are now.
    pub(crate) fn shadow_ctes<S: Scoped>(
        &self,
        ctes: &mut [Cte],
        stmt: &mut S,
        rename: fn(&mut S, &str, &str),
        reads: fn(&mut S, bool, &mut BTreeSet<String>),
    ) -> Result<BTreeSet<String>, EngineError> {
        if ctes.is_empty() {
            return Ok(BTreeSet::new());
        }
        let mysql = self.sess().speaks_mysql;
        let twice =
            |(i, c): &(usize, &Cte)| ctes[..*i].iter().any(|p| same(&p.name, &c.name, mysql));
        if let Some((_, again)) = ctes.iter().enumerate().find(twice) {
            return Err(crate::partition::raised(
                "42712",
                alloc::format!(
                    "WITH query name \"{}\" specified more than once",
                    again.name
                ),
            ));
        }
        let read = |stmt: &mut S| {
            let mut read = BTreeSet::new();
            reads(stmt, mysql, &mut read);
            read
        };
        refuse_reads_of_no_rows(ctes, mysql, || read(stmt))?;
        let names: Vec<String> = ctes.iter().map(|c| c.name.clone()).collect();
        self.rename_ctes(ctes, &names, mysql)?;
        for (old, c) in names.iter().zip(&*ctes) {
            rename(stmt, &old_name(old, mysql), &c.name);
        }
        let read = read(stmt);
        match names.iter().find(|n| holds(&read, n, mysql)) {
            Some(name) => Err(missed(name)),
            None => Ok(read),
        }
    }

    /// Give each of `ctes`, written as `names`, the name its rows are held
    /// under, and rename the later ones' references to it. A query reads the
    /// real relation in its own body unless it is RECURSIVE. The queries run
    /// in the order written, so one of a RECURSIVE list that reads a later
    /// one would read the real relation, or none: refused.
    fn rename_ctes(
        &self,
        ctes: &mut [Cte],
        names: &[String],
        mysql: bool,
    ) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        for (i, old) in names.iter().enumerate() {
            let taken = |k: &str| ctes.iter().any(|c| c.name.eq_ignore_ascii_case(k));
            let new = statement_names::with_query(cat, old, taken);
            let read = old_name(old, mysql);
            let from = if ctes[i].recursive { i } else { i + 1 };
            for c in &mut ctes[from..] {
                with_scope::rename(&mut c.body, &read, &new);
            }
            ctes[i].name = new;
        }
        let recursive = ctes.iter().any(|c| c.recursive);
        for (i, c) in ctes.iter_mut().enumerate() {
            let later = if recursive { &names[i + 1..] } else { &[] };
            let mut in_scope = names[..i].iter().chain(later).peekable();
            if in_scope.peek().is_none() {
                continue;
            }
            let read = free(&mut c.body, mysql);
            if let Some(old) = in_scope.find(|n| holds(&read, n, mysql)) {
                return Err(missed(old));
            }
        }
        Ok(())
    }

    /// Mark `s`'s schema-qualified references to its CTEs' namesakes: the
    /// relations they name, to be kept under the marked names while the CTEs
    /// take theirs.
    pub(crate) fn mark_select_namesakes(&self, s: &mut SelectStatement) -> Vec<(String, Kept)> {
        let names: Vec<String> = s.ctes.iter().map(|c| c.name.clone()).collect();
        for n in &names {
            select_marks::rename_rel_in_select(s, &alloc::format!("{MARK}{n}"), "");
        }
        let mut read = BTreeSet::new();
        crate::acl::collect_read_tables(s, &mut read);
        for c in &s.ctes {
            collect_cte_body_reads(&c.body, &mut read);
        }
        let cat = self.active_catalog();
        let mut kept = Vec::new();
        for marked in read.iter().filter(|r| r.starts_with(NAMED)) {
            let written = &marked[NAMED.len()..];
            let relation = (cat.get_written(written, true))
                .and_then(|t| cat.table_arc_by_key(&t.schema().name))
                .map(Kept::Table)
                .or_else(|| cat.view_written(written, true).cloned().map(Kept::View))
                .or_else(|| cat.sequence(written).cloned().map(Kept::Sequence));
            if let Some(r) = relation {
                kept.push((marked.clone(), r));
            }
        }
        kept
    }
}

/// Put each relation in `kept` into `catalog` under its marked name, which
/// a table's own schema carries too: a CTE's namesake dropped from the
/// catalog is found by the name it carries.
pub(crate) fn keep(catalog: &mut Catalog, kept: &[(String, Kept)]) -> Result<(), EngineError> {
    for (name, relation) in kept {
        match relation {
            Kept::Table(table) => {
                let mut t = (**table).clone();
                t.schema_mut().name.clone_from(name);
                catalog.install_table(name, t);
            }
            Kept::View(view) => {
                let mut v = view.clone();
                v.name.clone_from(name);
                catalog
                    .create_view(v, true, false)
                    .map_err(EngineError::Storage)?;
            }
            Kept::Sequence(seq) => {
                let mut q = seq.clone();
                q.name.clone_from(name);
                catalog
                    .create_sequence(q, true)
                    .map_err(EngineError::Storage)?;
            }
        }
    }
    Ok(())
}
