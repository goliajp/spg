//! `ALTER TABLE` on a table with children.
//!
//! PostgreSQL takes a change to a column or a CHECK constraint to every inheritance child and
//! partition, and refuses to let a child change on its own what it has from a parent; `ONLY` stops
//! at the named table, where PostgreSQL allows it at all.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{AlterTableTarget as T, SrcToken, TableConstraint};
use spg_sql::namespace::bare_of;
use spg_storage::Table;

use super::Reach;
use super::inherited_columns::{
    check_inherit_count, inherit_count, named_checks, not_null_conname, not_null_parents,
};
use crate::bind_names::exact_name;
use crate::{Engine, EngineError};

/// What a child does when its parent is altered.
enum Step {
    /// The same change, reached from the parent.
    Run(Box<T>),
    /// `ADD COLUMN` meets a column the child has: it keeps its own.
    MergeColumn(String),
    /// `ADD COLUMN` meets a column of another type, refused once the child is reached.
    Refuse(EngineError),
}

fn refuse(msg: String) -> Result<(), EngineError> {
    Err(EngineError::Unsupported(msg))
}

fn column<'t>(t: &'t Table, name: &str) -> Option<&'t spg_storage::ColumnSchema> {
    let mut cols = t.schema().columns.iter();
    cols.find(|c| c.name.eq_ignore_ascii_case(name))
}

/// The CHECK constraint a statement adds, when it is one children inherit.
fn inherited_check(target: &T) -> Option<&spg_sql::ast::Expr> {
    match target {
        T::AddTableConstraint {
            constraint:
                TableConstraint::Check {
                    expr,
                    no_inherit: false,
                    ..
                },
            ..
        } => Some(expr),
        T::AddColumn { column, .. } if !column.check_no_inherit => column.check.as_ref(),
        _ => None,
    }
}

/// A partition's corresponding key may have a different name and column order.
fn partition_primary_key(
    cat: &spg_storage::Catalog,
    parent: &str,
    child: &Table,
    constraint: &str,
) -> Option<String> {
    use crate::system_catalog::pg_unique_conname;

    let parent = cat.get_by_key(parent)?;
    parent.schema().partitioned_as()?;
    let pk = parent
        .schema()
        .uniqueness_constraints
        .iter()
        .find(|key| key.is_primary_key)?;
    if pg_unique_conname(parent, pk, &parent.schema().name) != constraint {
        return None;
    }
    let child_pk = child
        .schema()
        .uniqueness_constraints
        .iter()
        .find(|key| key.is_primary_key)?;
    let names = |table: &Table, positions: &[usize]| -> Vec<String> {
        positions
            .iter()
            .map(|&p| table.schema().columns[p].name.clone())
            .collect()
    };
    (names(parent, &pk.columns) == names(child, &child_pk.columns))
        .then(|| pg_unique_conname(child, child_pk, &child.schema().name))
}

impl Engine {
    /// `target` on `tbl`, and on its children where PostgreSQL takes it.
    pub(super) fn alter_in_hierarchy(
        &mut self,
        tbl: &str,
        target: T,
        reach: Reach,
    ) -> Result<(), EngineError> {
        let Some(key) = self
            .active_catalog()
            .get(tbl)
            .map(|t| t.schema().name.clone())
        else {
            return self.apply_subaction(tbl, target, reach);
        };
        // a column IF NOT EXISTS skips goes to no child, and ONLY is not refused for it; a
        // release before 9.2.0 took it to the children, and what it logged after relies on that
        if !crate::replay_mode::older_release()
            && let T::AddColumn {
                column: def,
                if_not_exists: true,
                ..
            } = &target
            && let Some(t) = self.active_catalog().get_by_key(&key)
            && column(t, &def.name).is_some()
        {
            return self.apply_subaction(tbl, target, reach);
        }
        let children = crate::partition::children_of_parent(self.active_catalog(), &key);
        self.refuse_in_hierarchy(&key, &target, reach, &children)?;
        let mut steps = Vec::new();
        if reach != Reach::Only {
            for child in &children {
                if let Some(step) = self.child_step(&key, child, &target)? {
                    steps.push((child.clone(), step));
                }
            }
        }
        if let (Reach::Only, T::AlterColumnDropNotNull { column: c }) = (reach, &target) {
            for child in &children {
                self.freeze_not_null_names(child, Some(c));
            }
        }
        let check = inherited_check(&target).cloned();
        let checks_before = self.checks_of(&key);
        // each child reads an added column's type once, warning as it does, before the
        // copy is added to it or merged with its own; the copy warns nothing more
        let child_warning = match &target {
            T::AddColumn { column, .. } => column.precision_warning.clone(),
            _ => None,
        };
        let mut own = target.clone();
        if let (Reach::FromParent, T::AddColumn { column, .. }) = (reach, &mut own) {
            column.precision_warning = None;
        }
        self.apply_subaction(tbl, own, reach)?;
        if reach == Reach::Only {
            self.children_keep(&children, &target);
            return Ok(());
        }
        for (child, step) in steps {
            if let Some(w) = &child_warning {
                self.warning(w.message.clone());
            }
            match step {
                Step::Refuse(err) => return Err(err),
                Step::Run(t) => {
                    let target_name = exact_name(self.active_catalog(), &child);
                    self.alter_in_hierarchy(&target_name, *t, Reach::FromParent)
                        .map_err(|err| err.on_table(&child))?;
                }
                Step::MergeColumn(name) => {
                    self.notice(alloc::format!(
                        "merging definition of column \"{name}\" for child \"{}\"",
                        bare_of(&child)
                    ));
                    self.declare_columns(&child, core::slice::from_ref(&name), true);
                }
            }
        }
        if let Some(expr) = check.filter(|_| self.checks_of(&key) > checks_before) {
            self.pass_check_down(&key, &children, expr)?;
        }
        Ok(())
    }

    fn checks_of(&self, key: &str) -> usize {
        self.active_catalog()
            .get_by_key(key)
            .map_or(0, |t| t.schema().checks.len())
    }

    /// PostgreSQL's refusals: a child changing on its own what it has
    /// from a parent, and `ONLY` where the children must change too.
    fn refuse_in_hierarchy(
        &self,
        key: &str,
        target: &T,
        reach: Reach,
        children: &[String],
    ) -> Result<(), EngineError> {
        if reach == Reach::FromParent {
            return Ok(());
        }
        let cat = self.active_catalog();
        let Some(t) = cat.get_by_key(key) else {
            return Ok(());
        };
        let only = reach == Reach::Only && !children.is_empty();
        let bare = bare_of(key);
        let child_has = |name: &str| {
            children
                .iter()
                .filter_map(|c| cat.get_by_key(c))
                .any(|c| column(c, name).is_some())
        };
        let inherited = |name: &str| inherit_count(cat, t, name, None) > 0;
        let partitioned = t.schema().partitioned_as().is_some();
        match target {
            T::AddColumn { .. } if only => {
                refuse(String::from("column must be added to child tables too"))
            }
            T::RenameColumn { old, .. } if column(t, old).is_some() && inherited(old) => {
                refuse(alloc::format!("cannot rename inherited column \"{old}\""))
            }
            T::RenameColumn { old, .. } if only && child_has(old) => refuse(alloc::format!(
                "inherited column \"{old}\" must be renamed in child tables too"
            )),
            T::AlterColumnType {
                column: c,
                column_token,
                ..
            } if column(t, c).is_some() && inherited(c) => Err(EngineError::At {
                token: *column_token,
                inner: alloc::boxed::Box::new(EngineError::Unsupported(alloc::format!(
                    "cannot alter inherited column \"{c}\""
                ))),
            }),
            T::AlterColumnType { column: c, .. } if only && child_has(c) => refuse(alloc::format!(
                "type of inherited column \"{c}\" must be changed in child tables too"
            )),
            T::AlterColumnSetNotNull { .. }
            | T::AddTableConstraint {
                constraint: TableConstraint::PrimaryKey { .. },
                ..
            } if only && partitioned => refuse(String::from(
                "constraint must be added to child tables too\nHINT:  Do not specify the ONLY keyword.",
            )),
            T::AlterColumnDropNotNull { column: c } => {
                let Some(col) = column(t, c).filter(|col| !col.nullable) else {
                    return Ok(());
                };
                if not_null_parents(cat, t, &col.name, None).is_empty() {
                    return Ok(());
                }
                refuse(alloc::format!(
                    "cannot drop inherited constraint \"{}\" of relation \"{bare}\"",
                    not_null_conname(cat, t, col)
                ))
            }
            _ if only && inherited_check(target).is_some() => {
                refuse(String::from("constraint must be added to child tables too"))
            }
            T::DropForeignKey { name, .. } if check_inherit_count(cat, t, name, None) > 0 => {
                let own = named_checks(t).iter().any(|(n, _)| n == name);
                if own {
                    refuse(alloc::format!(
                        "cannot drop inherited constraint \"{name}\" of relation \"{bare}\""
                    ))
                } else {
                    Ok(())
                }
            }
            _ => Ok(()),
        }
    }

    /// What `child` does when `parent` takes `target`, decided before the parent changes.
    fn child_step(
        &self,
        parent: &str,
        child: &str,
        target: &T,
    ) -> Result<Option<Step>, EngineError> {
        let cat = self.active_catalog();
        let Some(t) = cat.get_by_key(child) else {
            return Ok(None);
        };
        let has = |name: &str| column(t, name).is_some();
        Ok(match target {
            T::AddColumn { column: def, .. } => match column(t, &def.name) {
                Some(own) => {
                    let added = super::column_def_to_schema(def.clone(), false)?;
                    // a log replays a merge a release before 9.2.0 made over a precision alone
                    let precision_differs = own.time_precision != added.time_precision
                        && !crate::replay_mode::older_release();
                    if own.ty != added.ty || precision_differs {
                        return Ok(Some(Step::Refuse(EngineError::Unsupported(
                            alloc::format!(
                                "child table \"{}\" has different type for column \"{}\"",
                                bare_of(child),
                                def.name
                            ),
                        ))));
                    }
                    Some(Step::MergeColumn(own.name.clone()))
                }
                None => {
                    let mut def = def.clone();
                    def.check = None;
                    def.is_unique = false;
                    def.is_primary_key = false;
                    Some(Step::Run(Box::new(T::AddColumn {
                        column: def,
                        if_not_exists: false,
                        position: None,
                    })))
                }
            },
            T::AlterColumnSetNotNull {
                no_inherit: true, ..
            } => None,
            T::RenameColumn { old: c, .. }
            | T::AlterColumnType { column: c, .. }
            | T::AlterColumnSetDefault { column: c, .. }
            | T::AlterColumnDropDefault { column: c }
            | T::AlterColumnSetVisible { column: c, .. }
            | T::AlterColumnSetStorage { column: c, .. }
            | T::AlterColumnSetStatistics { column: c, .. }
            | T::AlterColumnSetNotNull { column: c, .. } => {
                has(c).then(|| Step::Run(Box::new(target.clone())))
            }
            T::AlterColumnDropNotNull { column: c } => column(t, c)
                .filter(|col| {
                    !col.nullable
                        && !col.not_null_declared_locally
                        && not_null_parents(cat, t, &col.name, Some(parent)).is_empty()
                })
                .map(|_| Step::Run(Box::new(target.clone()))),
            T::AddTableConstraint {
                constraint: key @ TableConstraint::PrimaryKey { .. },
                token,
            } if crate::partition::is_partition_parent(cat, parent) => {
                let mut constraint = key.clone();
                if let TableConstraint::PrimaryKey { name, .. } = &mut constraint {
                    *name = None;
                }
                Some(Step::Run(Box::new(T::AddTableConstraint {
                    constraint,
                    token: *token,
                })))
            }
            T::DropForeignKey { name, .. }
                if let Some(child_key) = partition_primary_key(cat, parent, t, name) =>
            {
                Some(Step::Run(Box::new(T::DropForeignKey {
                    name: child_key,
                    if_exists: false,
                })))
            }
            T::DropForeignKey { name, .. } => named_checks(t)
                .iter()
                .any(|(n, c)| {
                    n == name
                        && !c.declared_locally
                        && check_inherit_count(cat, t, name, Some(parent)) == 0
                })
                .then(|| {
                    Step::Run(Box::new(T::DropForeignKey {
                        name: name.clone(),
                        if_exists: false,
                    }))
                }),
            _ => None,
        })
    }

    /// After `ALTER TABLE ONLY`: a child keeps the NOT NULL or CHECK the parent dropped as its own,
    /// once no other parent passes it down; while another parent does, it stays inherited.
    fn children_keep(&mut self, children: &[String], target: &T) {
        for child in children {
            let cat = self.active_catalog();
            let Some(t) = cat.get_by_key(child) else {
                continue;
            };
            let orphaned = match target {
                T::AlterColumnDropNotNull { column: c } => column(t, c)
                    .is_some_and(|col| not_null_parents(cat, t, &col.name, None).is_empty()),
                T::DropForeignKey { name, .. } => check_inherit_count(cat, t, name, None) == 0,
                _ => false,
            };
            if !orphaned {
                continue;
            }
            let Some(t) = self.active_catalog_mut().get_by_key_mut(child) else {
                continue;
            };
            let schema = t.schema_mut();
            match target {
                T::AlterColumnDropNotNull { column: c } => {
                    for col in &mut schema.columns {
                        if col.name.eq_ignore_ascii_case(c) && !col.nullable {
                            col.not_null_declared_locally = true;
                        }
                    }
                }
                T::DropForeignKey { name, .. } => {
                    for chk in &mut schema.checks {
                        if chk.name.as_deref() == Some(name.as_str()) {
                            chk.declared_locally = true;
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// The CHECK the statement just gave `parent`, under the parent's name,
    /// to each child: added (and checked against its rows), or merged into
    /// one of the same name and predicate the child already has.
    fn pass_check_down(
        &mut self,
        parent: &str,
        children: &[String],
        expr: spg_sql::ast::Expr,
    ) -> Result<(), EngineError> {
        let Some(name) = self
            .active_catalog()
            .get_by_key(parent)
            .and_then(|t| named_checks(t).pop().map(|(n, _)| n))
        else {
            return Ok(());
        };
        let src = alloc::format!("{expr}");
        for child in children {
            let Some(t) = self.active_catalog().get_by_key(child) else {
                continue;
            };
            let same = named_checks(t)
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, c)| c.expr == src);
            match same {
                Some(true) => {
                    self.notice(alloc::format!(
                        "merging constraint \"{name}\" with inherited definition"
                    ));
                    let t = self.active_catalog_mut().get_by_key_mut(child);
                    for chk in t.into_iter().flat_map(|t| t.schema_mut().checks.iter_mut()) {
                        if chk.name.as_deref() == Some(name.as_str()) {
                            chk.declared_locally = true;
                        }
                    }
                }
                Some(false) => {
                    return refuse(alloc::format!(
                        "constraint \"{name}\" for relation \"{}\" already exists",
                        bare_of(child)
                    ));
                }
                None => {
                    let add = T::AddTableConstraint {
                        constraint: TableConstraint::Check {
                            name: Some(name.clone()),
                            expr: expr.clone(),
                            not_valid: false,
                            no_inherit: false,
                        },
                        token: SrcToken::NONE,
                    };
                    let child = exact_name(self.active_catalog(), child);
                    self.alter_in_hierarchy(&child, add, Reach::FromParent)?;
                }
            }
        }
        Ok(())
    }
}
