//! A name written with its schema means the relation, never a CTE:
//! `with nr as (…) select … from public.nr` reads the table, as PostgreSQL
//! 18.6 does. While a statement's CTE names are rewritten or installed, its
//! schema-qualified references to a CTE's namesake are marked, so nothing
//! that resolves a CTE by name takes them for it.

use alloc::collections::BTreeSet;
use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec::Vec;

use spg_sql::ast::{Cte, SelectStatement, TableRef};
use spg_sql::namespace::relname;
use spg_storage::{Catalog, SequenceDef, Table, ViewDef};

use crate::dml::{collect_cte_body_reads, rename_rel_in_cte_body, rename_rel_in_select};
use crate::{Engine, EngineError};

/// A rename whose old name carries this prefix marks the schema-qualified
/// references to the rest of it.
const MARK: &str = "\u{1}mark\u{1}";
/// A rename whose old name is this takes the mark off every reference.
const UNMARK: &str = "\u{1}unmark\u{1}";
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
pub(crate) fn mark_or_unmark(t: &mut TableRef, old: &str) {
    if let Some(name) = old.strip_prefix(MARK) {
        if relname(&t.name).eq_ignore_ascii_case(name) && !t.name.starts_with(NAMED) {
            // its columns are still qualified by the name it was written as
            if t.alias.is_none() {
                t.alias = Some(relname(&t.name).to_string());
            }
            t.name = alloc::format!("{NAMED}{}", t.name);
        }
    } else if old == UNMARK
        && let Some(written) = t.name.strip_prefix(NAMED)
    {
        t.name = written.to_string();
    }
}

/// Whether `name` is a schema-qualified reference marked while a CTE has
/// its name: the relation is kept aside, not where its name leads.
pub(crate) fn is_marked(name: &str) -> bool {
    name.starts_with(NAMED)
}

impl Engine {
    /// Rename the CTEs of `ctes` that share a relation's name, and the
    /// statement `stmt`'s references to them, through `rename`; what
    /// `reads` reads must name none of them after. The references written
    /// with a schema are kept out of it.
    pub(crate) fn shadow_ctes<S>(
        &self,
        ctes: &mut [Cte],
        stmt: &mut S,
        rename: fn(&mut S, &str, &str),
        reads: fn(&S, &mut BTreeSet<String>),
    ) -> Result<(), EngineError> {
        let pass = |ctes: &mut [Cte], stmt: &mut S, old: &str| {
            rename(stmt, old, "");
            for c in ctes.iter_mut() {
                rename_rel_in_cte_body(&mut c.body, old, "");
            }
        };
        let names: Vec<String> = ctes.iter().map(|c| c.name.clone()).collect();
        for n in &names {
            pass(ctes, stmt, &alloc::format!("{MARK}{n}"));
        }
        let done = (|| {
            let renames = self.resolve_cte_table_shadows(ctes)?;
            if renames.is_empty() {
                return Ok(());
            }
            for (old, new) in &renames {
                rename(stmt, old, new);
            }
            let mut read = BTreeSet::new();
            reads(stmt, &mut read);
            crate::dml::shadow_rename_leak_check(&renames, &read)
        })();
        pass(ctes, stmt, UNMARK);
        done
    }

    /// Mark `s`'s schema-qualified references to its CTEs' namesakes: the
    /// relations they name, to be kept under the marked names while the CTEs
    /// take theirs.
    pub(crate) fn mark_select_namesakes(&self, s: &mut SelectStatement) -> Vec<(String, Kept)> {
        let names: Vec<String> = s.ctes.iter().map(|c| c.name.clone()).collect();
        for n in &names {
            rename_rel_in_select(s, &alloc::format!("{MARK}{n}"), "");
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
