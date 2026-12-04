//! The columns a table has from its parents.
//!
//! PostgreSQL counts the parents a child's column comes from (`attinhcount`)
//! and whether the child declares it too (`attislocal`). A parent's `DROP
//! COLUMN` takes it only when no other parent has it and it is undeclared.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, ColumnSchema, DataType, PartitionRole, Table, TableSchema};

use crate::partition::keyed;
use crate::{Engine, EngineError};

/// The parents `t` names: its partitioned table, or the tables it inherits from.
pub(crate) fn parents_of(t: &Table) -> Vec<&str> {
    match &t.schema().partition_role {
        Some(
            PartitionRole::Range { parent_name, .. }
            | PartitionRole::List { parent_name, .. }
            | PartitionRole::Hash { parent_name, .. }
            | PartitionRole::Default { parent_name },
        ) => alloc::vec![parent_name.as_str()],
        Some(PartitionRole::Inherits { parent_names }) => {
            parent_names.iter().map(String::as_str).collect()
        }
        _ => Vec::new(),
    }
}

/// `t`'s parents other than `except` for which `has` holds.
fn parents_where<'c>(
    cat: &'c Catalog,
    t: &Table,
    except: Option<&str>,
    has: impl Fn(&Table) -> bool,
) -> impl Iterator<Item = &'c Table> {
    parents_of(t)
        .into_iter()
        .filter_map(|p| keyed(cat, p))
        .filter(move |p| except.is_none_or(|e| p.schema().name != e) && has(p))
        .collect::<Vec<_>>()
        .into_iter()
}

/// How many of `t`'s parents other than `except` have a column `name`.
pub(crate) fn inherit_count(cat: &Catalog, t: &Table, name: &str, except: Option<&str>) -> usize {
    parents_where(cat, t, except, |p| {
        p.schema().columns.iter().any(|c| c.name == name)
    })
    .count()
}

/// The parents other than `except` that hold column `name` NOT NULL.
pub(crate) fn not_null_parents<'c>(
    cat: &'c Catalog,
    t: &Table,
    name: &str,
    except: Option<&str>,
) -> Vec<&'c Table> {
    parents_where(cat, t, except, |p| {
        p.schema()
            .columns
            .iter()
            .any(|c| c.name == name && !c.nullable && !c.not_null_no_inherit)
    })
    .collect()
}

/// The name of `col`'s NOT NULL on `t`: the one it was given, else its
/// parent's when it has it from a parent alone, else `<table>_<col>_not_null`.
pub(crate) fn not_null_conname(cat: &Catalog, t: &Table, col: &ColumnSchema) -> String {
    if let Some(n) = &col.not_null_name {
        return n.clone();
    }
    if !col.not_null_declared_locally {
        for p in not_null_parents(cat, t, &col.name, None) {
            if let Some(pc) = p.schema().columns.iter().find(|c| c.name == col.name) {
                return not_null_conname(cat, p, pc);
            }
        }
    }
    let bare = spg_storage::shown_relname(&t.schema().name);
    alloc::format!("{bare}_{}_not_null", col.name)
}

/// A table's CHECK constraints under the names PostgreSQL reports.
pub(crate) fn named_checks(t: &Table) -> Vec<(String, &spg_storage::CheckConstraint)> {
    let bare = spg_sql::namespace::bare_of(&t.schema().name);
    let checks = &t.schema().checks;
    crate::system_catalog::pg_check_connames(t, bare, checks)
        .into_iter()
        .zip(checks)
        .collect()
}

/// How many parents other than `except` pass down a CHECK named `name`.
pub(crate) fn check_inherit_count(
    cat: &Catalog,
    t: &Table,
    name: &str,
    except: Option<&str>,
) -> usize {
    parents_where(cat, t, except, |p| {
        named_checks(p)
            .iter()
            .any(|(n, c)| n == name && !c.no_inherit)
    })
    .count()
}

/// Whether `t` has `col` of its own, with or without a parent's.
pub(crate) fn is_local(cat: &Catalog, t: &Table, col: &ColumnSchema) -> bool {
    col.declared_locally || inherit_count(cat, t, &col.name, None) == 0
}

fn type_conflict(what: &str, name: &str, a: DataType, b: DataType) -> EngineError {
    EngineError::Unsupported(alloc::format!(
        "{what} \"{name}\" has a type conflict\nDETAIL:  {} versus {}",
        crate::conversions::pg_type_name_for_error(a),
        crate::conversions::pg_type_name_for_error(b)
    ))
}

impl Engine {
    /// `CREATE TABLE … INHERITS (…)`: each parent's columns in order, then
    /// the table's own; a name met twice is one column of one type. NOT
    /// NULL and DEFAULT come with a column; PRIMARY KEY and UNIQUE do not.
    pub(super) fn merge_inherited_columns(
        &mut self,
        schema: &mut TableSchema,
        parents: &[String],
    ) -> Result<(), EngineError> {
        let mut merged: Vec<ColumnSchema> = Vec::new();
        for parent in parents {
            let Some(p) = keyed(self.active_catalog(), parent) else {
                return Err(EngineError::Storage(
                    spg_storage::StorageError::TableNotFound {
                        name: parent.clone(),
                    },
                ));
            };
            let cols = super::shared_serials::without_identity(&p.schema().columns);
            for col in super::shared_serials::shared_serials(self.active_catalog(), parent, cols) {
                if let Some(seen) = merged
                    .iter()
                    .find(|c| c.name.eq_ignore_ascii_case(&col.name))
                {
                    self.notice(alloc::format!(
                        "merging multiple inherited definitions of column \"{}\"",
                        col.name
                    ));
                    if seen.ty != col.ty {
                        return Err(type_conflict(
                            "inherited column",
                            &col.name,
                            seen.ty,
                            col.ty,
                        ));
                    }
                    continue;
                }
                merged.push(ColumnSchema {
                    // a NOT NULL NO INHERIT stays with the parent
                    nullable: col.nullable || col.not_null_no_inherit,
                    declared_locally: false,
                    not_null_declared_locally: false,
                    not_null_name: None,
                    not_null_no_inherit: false,
                    stattarget: None,
                    record_fields: None,
                    // a child's column declares no `[]`s, as on PG
                    array_ndims: Some(0),
                    ..col
                });
            }
        }
        for col in &schema.columns {
            let Some(at) = merged
                .iter()
                .position(|c| c.name.eq_ignore_ascii_case(&col.name))
            else {
                merged.push(col.clone());
                continue;
            };
            self.notice(alloc::format!(
                "merging column \"{}\" with inherited definition",
                col.name
            ));
            if merged[at].ty != col.ty {
                return Err(type_conflict("column", &col.name, merged[at].ty, col.ty));
            }
            merged[at].declared_locally = true;
            if !col.nullable {
                merged[at].nullable = false;
                merged[at].not_null_declared_locally = true;
            }
        }
        schema.columns = merged;
        Ok(())
    }

    /// `CREATE TABLE … INHERITS (…)`: each parent's CHECKs but `NO INHERIT`
    /// ones; a child's of the same name merges when its predicate matches.
    pub(super) fn inherit_checks(
        &mut self,
        schema: &mut TableSchema,
        child: &str,
        parents: &[String],
    ) -> Result<(), EngineError> {
        let own = schema.checks.len();
        for parent in parents {
            let Some(p) = keyed(self.active_catalog(), parent) else {
                continue;
            };
            let passed: Vec<(String, spg_storage::CheckConstraint)> = named_checks(p)
                .into_iter()
                .filter(|(_, c)| !c.no_inherit)
                .map(|(n, c)| (n, c.clone()))
                .collect();
            for (name, chk) in passed {
                let at = schema
                    .checks
                    .iter()
                    .position(|c| c.name.as_deref() == Some(name.as_str()));
                match at {
                    Some(i) if schema.checks[i].expr != chk.expr => {
                        return Err(EngineError::Unsupported(alloc::format!(
                            "constraint \"{name}\" for relation \"{}\" already exists",
                            spg_sql::namespace::bare_of(child)
                        )));
                    }
                    Some(i) if i < own => {
                        self.notice(alloc::format!(
                            "merging constraint \"{name}\" with inherited definition"
                        ));
                        schema.checks[i].declared_locally = true;
                    }
                    Some(_) => {}
                    None => schema.checks.push(spg_storage::CheckConstraint {
                        name: Some(name),
                        no_inherit: false,
                        declared_locally: false,
                        ..chk
                    }),
                }
            }
        }
        Ok(())
    }

    /// `ALTER TABLE child INHERIT parent`: PostgreSQL's refusals for a
    /// child that lacks what the parent would pass down.
    pub(super) fn refuse_adoption(&self, child: &str, parent: &str) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        let (Some(c), Some(p)) = (cat.get(child), keyed(cat, parent)) else {
            return Ok(());
        };
        let bare = spg_sql::namespace::bare_of(&c.schema().name);
        let mismatch = |msg: String| Err(EngineError::Unsupported(msg));
        for pc in &p.schema().columns {
            let Some(cc) = c.schema().columns.iter().find(|cc| cc.name == pc.name) else {
                return mismatch(alloc::format!(
                    "child table is missing column \"{}\"",
                    pc.name
                ));
            };
            if cc.ty != pc.ty {
                return mismatch(alloc::format!(
                    "child table \"{bare}\" has different type for column \"{}\"",
                    pc.name
                ));
            }
            if !pc.nullable && !pc.not_null_no_inherit && cc.nullable {
                return mismatch(alloc::format!(
                    "column \"{}\" in child table \"{bare}\" must be marked NOT NULL",
                    pc.name
                ));
            }
        }
        let own = named_checks(c);
        for (name, pchk) in named_checks(p).into_iter().filter(|(_, k)| !k.no_inherit) {
            match own.iter().find(|(n, _)| *n == name) {
                None => {
                    return mismatch(alloc::format!(
                        "child table is missing constraint \"{name}\""
                    ));
                }
                Some((_, k)) if k.expr != pchk.expr => {
                    return mismatch(alloc::format!(
                        "child table \"{bare}\" has different definition for check constraint \"{name}\""
                    ));
                }
                Some(_) => {}
            }
        }
        Ok(())
    }

    /// After `INHERIT`: the child's columns, NOT NULLs and CHECKs that the
    /// parent also has stay the child's own.
    pub(super) fn adopt_parent(&mut self, child: &str, parent: &str) {
        let Some(p) = keyed(self.active_catalog(), parent) else {
            return;
        };
        let columns: Vec<(String, bool)> = p
            .schema()
            .columns
            .iter()
            .map(|c| (c.name.clone(), !c.nullable && !c.not_null_no_inherit))
            .collect();
        let checks: Vec<String> = named_checks(p)
            .into_iter()
            .filter(|(_, k)| !k.no_inherit)
            .map(|(n, _)| n)
            .collect();
        let Some(t) = self.active_catalog_mut().get_by_key_mut(child) else {
            return;
        };
        let names = crate::system_catalog::pg_check_connames(
            t,
            spg_sql::namespace::bare_of(child),
            &t.schema().checks,
        );
        let schema = t.schema_mut();
        for c in &mut schema.columns {
            if let Some((_, nn)) = columns.iter().find(|(n, _)| *n == c.name) {
                c.declared_locally = true;
                c.not_null_declared_locally |= *nn;
            }
        }
        for (k, n) in schema.checks.iter_mut().zip(names) {
            if checks.contains(&n) {
                k.declared_locally = true;
            }
        }
    }

    /// Keep the names of `table`'s NOT NULL constraints (on `column`, or on
    /// every column) as they are now, before what they follow from changes.
    pub(crate) fn freeze_not_null_names(&mut self, table: &str, column: Option<&str>) {
        let cat = self.active_catalog();
        let Some(t) = cat.get_by_key(table) else {
            return;
        };
        let names: Vec<Option<String>> = t
            .schema()
            .columns
            .iter()
            .map(|c| {
                let wanted = column.is_none_or(|w| c.name.eq_ignore_ascii_case(w));
                (wanted && !c.nullable).then(|| not_null_conname(cat, t, c))
            })
            .collect();
        let Some(t) = self.active_catalog_mut().get_by_key_mut(table) else {
            return;
        };
        for (c, n) in t.schema_mut().columns.iter_mut().zip(names) {
            if let Some(n) = n {
                c.not_null_name.get_or_insert(n);
            }
        }
    }

    /// Mark `columns` of `table` as declared by it (`ALTER TABLE ONLY`
    /// dropping them from a parent, or `INHERIT` adopting a parent);
    /// `false` clears every column's mark (a table becoming a partition).
    pub(super) fn declare_columns(&mut self, table: &str, columns: &[String], declared: bool) {
        let Some(t) = self.active_catalog_mut().get_by_key_mut(table) else {
            return;
        };
        for c in &mut t.schema_mut().columns {
            if !declared || columns.contains(&c.name) {
                c.declared_locally = declared;
            }
        }
    }
}
