//! `ALTER TYPE name ADD | DROP | ALTER | RENAME ATTRIBUTE` on a composite
//! type. Values already stored as the type follow its fields, as they
//! follow a table's columns when the type is a table's row type.

use alloc::borrow::Cow;
use alloc::string::String;

use spg_sql::ast::AttributeAction;
use spg_sql::namespace::display_key;
use spg_storage::TypeUse;

use super::row_type_values::Change;
use crate::{Engine, EngineError, QueryResult};

fn raised(sqlstate: &'static str, message: String) -> EngineError {
    EngineError::Raised {
        sqlstate: Cow::Borrowed(sqlstate),
        message,
    }
}

impl Engine {
    pub(crate) fn exec_alter_type_attributes(
        &mut self,
        type_name: &str,
        actions: alloc::vec::Vec<AttributeAction>,
    ) -> Result<QueryResult, EngineError> {
        let cat = self.active_catalog();
        let key = cat
            .user_type_key(type_name)
            .filter(|k| cat.composite_types().contains_key(k));
        let Some(key) = key else {
            let shown = display_key(type_name);
            return Err(raised(
                "42P01",
                alloc::format!("relation \"{shown}\" does not exist"),
            ));
        };
        self.require_type_owner(&key, type_name)?;
        for action in actions {
            self.alter_attribute(&key, action)?;
        }
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: self.catalog_change_is_committed(),
        })
    }

    fn alter_attribute(&mut self, key: &str, action: AttributeAction) -> Result<(), EngineError> {
        let Some(old) = self.active_catalog().composite_types().get(key).cloned() else {
            return Ok(());
        };
        let shown = display_key(key);
        let at = |n: &str| old.fields.iter().position(|(f, _)| f == n);
        let missing = |n: &str| {
            raised(
                "42703",
                alloc::format!("column \"{n}\" of relation \"{shown}\" does not exist"),
            )
        };
        let taken = |n: &str| {
            raised(
                "42701",
                alloc::format!("column \"{n}\" of relation \"{shown}\" already exists"),
            )
        };
        let (mut fields, mut users) = (old.fields.clone(), old.field_user_types.clone());
        let mut collations = old.field_collations.clone();
        collations.resize(fields.len(), None);
        let mut ndims = old.field_ndims.clone();
        ndims.resize(fields.len(), None);
        let mut typmods = old.field_typmods.clone();
        typmods.resize(fields.len(), -1);
        // a release before this one kept no modifier
        let kept = |t: i32| {
            if crate::replay_mode::older_release() {
                -1
            } else {
                t
            }
        };
        let change = match action {
            AttributeAction::Add {
                name,
                ty,
                user_type,
                collation,
                ndims: n,
                typmod,
            } => {
                if at(&name).is_some() {
                    return Err(taken(&name));
                }
                let (ty, user) = self.resolve_field_type(ty, user_type.as_deref())?;
                collations.push(self.field_collation(collation, ty, user.as_deref())?);
                fields.push((name, ty));
                users.push(user);
                ndims.push(Some(n));
                typmods.push(kept(typmod));
                Some(Change::Add(fields.len() - 1))
            }
            AttributeAction::Drop { name, if_exists } => {
                let Some(i) = at(&name) else {
                    if !if_exists {
                        return Err(missing(&name));
                    }
                    self.notice(alloc::format!(
                        "column \"{name}\" of relation \"{shown}\" does not exist, skipping"
                    ));
                    return Ok(());
                };
                fields.remove(i);
                users.remove(i);
                collations.remove(i);
                ndims.remove(i);
                typmods.remove(i);
                self.follow_row_type_change(key, &old, &Change::Drop(&name))?;
                None
            }
            AttributeAction::SetType {
                name,
                ty,
                user_type,
                collation,
                ndims: n,
                typmod,
            } => {
                let i = at(&name).ok_or_else(|| missing(&name))?;
                if let Some((table, column)) = self.first_column_using(key) {
                    return Err(raised(
                        "0A000",
                        alloc::format!(
                            "cannot alter type \"{shown}\" because column \"{}.{column}\" uses it",
                            display_key(&table)
                        ),
                    ));
                }
                let (ty, user) = self.resolve_field_type(ty, user_type.as_deref())?;
                // a new type takes its own collation unless one is written
                collations[i] = self.field_collation(collation, ty, user.as_deref())?;
                (fields[i].1, users[i], ndims[i]) = (ty, user, Some(n));
                typmods[i] = kept(typmod);
                None
            }
            AttributeAction::Rename { from, to } => {
                let i = at(&from).ok_or_else(|| {
                    raised("42703", alloc::format!("column \"{from}\" does not exist"))
                })?;
                if at(&to).is_some() {
                    return Err(taken(&to));
                }
                self.follow_row_type_change(key, &old, &Change::Rename(&from, &to))?;
                fields[i].0 = to;
                None
            }
            _ => None,
        };
        let def = spg_storage::CompositeDef {
            fields,
            field_user_types: users,
            field_collations: collations,
            field_ndims: ndims,
            field_typmods: typmods,
            ..old.clone()
        };
        self.active_catalog_mut().replace_composite_type(def);
        if let Some(change) = change {
            self.follow_row_type_change(key, &old, &change)?;
        }
        Ok(())
    }

    /// The column PostgreSQL names when a type in use cannot change: one
    /// of the type's array, else the first.
    pub(crate) fn first_column_using(&self, key: &str) -> Option<(String, String)> {
        let cat = self.active_catalog();
        let columns: alloc::vec::Vec<(String, String)> = cat
            .type_uses(key)
            .into_iter()
            .filter_map(|u| match u {
                TypeUse::Column { table, column } => Some((table, column)),
                _ => None,
            })
            .collect();
        let array = |(t, c): &&(String, String)| {
            cat.get(t)
                .and_then(|t| t.schema().columns.iter().find(|col| &col.name == c))
                .and_then(|col| crate::user_type_arrays::column_user_type(cat, col))
                .is_some_and(|(_, a)| a)
        };
        columns
            .iter()
            .find(array)
            .or_else(|| columns.first())
            .cloned()
    }
}
