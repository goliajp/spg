//! `ALTER DOMAIN`, with PostgreSQL 18.6's constraint names and wordings. A
//! constraint that is checked against the stored values first refuses a
//! domain some column holds in an array, as PostgreSQL cannot check those.

use alloc::string::{String, ToString};

use spg_sql::ast::AlterDomainAction as A;
use spg_sql::namespace::{bare_of, display_key};
use spg_storage::{DomainCheck, DomainDef, Value};

use super::domain_type::{shown_column, uses};
use crate::{Engine, EngineError, QueryResult};

impl Engine {
    /// `ALTER DOMAIN`, with PostgreSQL's constraint names and wordings.
    pub(crate) fn exec_alter_domain(
        &mut self,
        name: &str,
        action: A,
    ) -> Result<QueryResult, EngineError> {
        let key = self.active_catalog().user_type_key(name);
        let unreached = spg_sql::namespace::unreached_key(name);
        let (written, key) = (name, key.unwrap_or(unreached));
        let Some(def) = self.active_catalog().domain_types().get(&key).cloned() else {
            if let Some(shown) = self.type_but_no_domain(written) {
                return Err(EngineError::Raised {
                    sqlstate: "42809".into(),
                    message: alloc::format!("{shown} is not a domain"),
                });
            }
            self.check_type_exists(written, true)?;
            return Err(EngineError::Storage(spg_storage::StorageError::Corrupt(
                alloc::format!("type \"{}\" does not exist", display_key(written)),
            )));
        };
        // the target schema, then CREATE on it, before the owner
        if let A::SetSchema(schema) = &action {
            self.set_schema_target(schema)?;
            self.require_create_on_target(schema)?;
        }
        self.require_type_owner(&key, written)?;
        let changed = match action {
            A::AddConstraint {
                name,
                check,
                not_valid,
            } => Some(self.domain_check_added(def, name, &check, not_valid)?),
            A::ValidateConstraint(cname) => Some(self.domain_check_validated(def, &cname)?),
            A::DropConstraint {
                name: cname,
                if_exists,
            } => domain_constraint_dropped(def, &cname, if_exists)?,
            A::RenameConstraint(from, to) => {
                let renamed = domain_constraint_renamed(def, &from, to.clone())?;
                let cat = self.active_catalog_mut();
                // the constraint keeps its oid
                if let Some(oid) = cat.oid_of(spg_storage::OidClass::Type, &key) {
                    let named = |name: &str| alloc::format!("d{oid}/{name}");
                    cat.move_oid(
                        spg_storage::OidClass::Constraint,
                        &named(&from),
                        &named(&to),
                    );
                }
                Some(renamed)
            }
            A::SetDefault(e) => {
                let default = crate::default_text::deparse_default(&e, def.base_type);
                return self.domain_default_set(DomainDef { default, ..def });
            }
            A::DropDefault => {
                return self.domain_default_set(DomainDef {
                    default: None,
                    ..def
                });
            }
            A::SetNotNull => Some(self.domain_not_null_set(def, None)?),
            A::AddNotNull(name) => Some(self.domain_not_null_set(def, name)?),
            A::DropNotNull => Some(DomainDef {
                nullable: true,
                not_null_name: None,
                ..def
            }),
            A::RenameTo(new_name) => {
                let kind = spg_sql::ast::AlterObjectKind::Type;
                self.exec_alter_object_rename(kind, &key, None, &new_name)?;
                return Ok(self.domain_done());
            }
            A::SetSchema(schema) => {
                let kind = spg_sql::ast::AlterObjectKind::Type;
                return self.exec_move_object(kind, &key, None, &schema);
            }
        };
        // a DROP CONSTRAINT IF EXISTS that finds none changes nothing
        let Some(def) = changed else {
            return Ok(QueryResult::CommandOk {
                affected: 0,
                modified_catalog: false,
            });
        };
        self.active_catalog_mut().replace_domain_type(def);
        Ok(self.domain_done())
    }

    /// The type `written` names when it is one but no domain, as an error
    /// names it.
    fn type_but_no_domain(&self, written: &str) -> Option<String> {
        if self.active_catalog().user_type_key(written).is_some() {
            return Some(display_key(written));
        }
        let oid = crate::conversions::regtype_name_to_oid(&written.to_ascii_lowercase())?;
        crate::conversions::regtype_oid_to_name_owned(oid)
    }

    fn domain_done(&self) -> QueryResult {
        QueryResult::CommandOk {
            affected: 0,
            modified_catalog: self.catalog_change_is_committed(),
        }
    }

    fn domain_default_set(&mut self, def: DomainDef) -> Result<QueryResult, EngineError> {
        let key = def.name.clone();
        self.active_catalog_mut().replace_domain_type(def);
        self.domain_default_changed(&key)?;
        Ok(self.domain_done())
    }

    /// A column holding the domain in an array refuses a constraint the stored values are checked
    /// against (0A000), named by the domain the column was declared with.
    fn refuse_if_in_an_array(&self, key: &str) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        match uses(cat, key).into_iter().find(|u| u.array) {
            Some(u) => Err(EngineError::Raised {
                sqlstate: "0A000".into(),
                message: alloc::format!(
                    "cannot alter type \"{}\" because column \"{}\" uses it",
                    bare_of(&u.domain),
                    shown_column(cat, &u)
                ),
            }),
            None => Ok(()),
        }
    }

    /// The first stored value of the domain (or one over it) that `refuses`: its table and column.
    fn stored_value_refused(
        &self,
        key: &str,
        refuses: &dyn Fn(&Value<'_>) -> bool,
    ) -> Option<(String, String)> {
        let cat = self.active_catalog();
        let snap = self.current_snapshot();
        for u in uses(cat, key).into_iter().filter(|u| !u.array) {
            let table = cat.get_by_key(&u.table)?;
            let hit = table
                .scan_visible(&snap)
                .any(|(_, row)| refuses(row.values.get(u.pos).unwrap_or(&Value::Null)));
            if hit {
                let col = table.schema().columns[u.pos].name.clone();
                return Some((String::from(spg_storage::shown_relname(&u.table)), col));
            }
        }
        None
    }

    fn domain_not_null_set(
        &self,
        def: DomainDef,
        name: Option<String>,
    ) -> Result<DomainDef, EngineError> {
        if !def.nullable {
            return Ok(def);
        }
        self.refuse_if_in_an_array(&def.name)?;
        if let Some((t, c)) = self.stored_value_refused(&def.name, &|v| v.is_null()) {
            return Err(EngineError::Unsupported(alloc::format!(
                "column \"{c}\" of table \"{t}\" contains null values"
            )));
        }
        Ok(DomainDef {
            nullable: false,
            not_null_name: name,
            ..def
        })
    }

    /// The stored values checked against `check` alone; a NULL passes.
    fn check_stored_values(&self, def: &DomainDef, check: &DomainCheck) -> Result<(), EngineError> {
        self.refuse_if_in_an_array(&def.name)?;
        let cat = self.active_catalog();
        let alone = DomainDef {
            nullable: true,
            checks: alloc::vec![check.clone()],
            base_domain: None,
            ..def.clone()
        };
        let refuses = |v: &Value<'_>| {
            let v = v.clone().into_owned();
            crate::eval::apply_domain_constraints(v, &alone, &def.name, cat).is_err()
        };
        match self.stored_value_refused(&def.name, &refuses) {
            Some((t, c)) => Err(EngineError::Raised {
                sqlstate: "23514".into(),
                message: alloc::format!(
                    "column \"{c}\" of table \"{t}\" contains values that violate the new constraint"
                ),
            }),
            None => Ok(()),
        }
    }

    fn domain_check_added(
        &self,
        mut def: DomainDef,
        name: Option<String>,
        check: &spg_sql::ast::Expr,
        not_valid: bool,
    ) -> Result<DomainDef, EngineError> {
        // an unnamed one is `<domain>_check`, then `_check1`, … as CREATE DOMAIN names them
        let bare = bare_of(&def.name);
        let taken = |n: &str| def.checks.iter().any(|c| c.name == n);
        let name = name.unwrap_or_else(|| {
            // n checks leave one of these n + 1 names free
            (def.checks.len()..=2 * def.checks.len())
                .map(|i| match i {
                    0 => alloc::format!("{bare}_check"),
                    i => alloc::format!("{bare}_check{i}"),
                })
                .find(|n| !taken(n))
                .unwrap_or_default()
        });
        if taken(&name) {
            return Err(EngineError::Unsupported(alloc::format!(
                "constraint \"{name}\" for domain \"{bare}\" already exists"
            )));
        }
        let expr = alloc::format!("{check}");
        let check = DomainCheck {
            name,
            expr,
            validated: !not_valid,
        };
        if !not_valid {
            self.check_stored_values(&def, &check)?;
        }
        def.checks.push(check);
        Ok(def)
    }

    fn domain_check_validated(
        &self,
        mut def: DomainDef,
        cname: &str,
    ) -> Result<DomainDef, EngineError> {
        let Some(pos) = def.checks.iter().position(|c| c.name == cname) else {
            return Err(EngineError::Unsupported(alloc::format!(
                "constraint \"{cname}\" of domain \"{}\" does not exist",
                bare_of(&def.name)
            )));
        };
        if !def.checks[pos].validated {
            self.check_stored_values(&def, &def.checks[pos])?;
            def.checks[pos].validated = true;
        }
        Ok(def)
    }
}

fn domain_constraint_dropped(
    mut def: DomainDef,
    cname: &str,
    if_exists: bool,
) -> Result<Option<DomainDef>, EngineError> {
    if !def.nullable && crate::ddl::domain_type::not_null_name(&def) == cname {
        return Ok(Some(DomainDef {
            nullable: true,
            not_null_name: None,
            ..def
        }));
    }
    let before = def.checks.len();
    def.checks.retain(|c| c.name != cname);
    match (def.checks.len() == before, if_exists) {
        (false, _) => Ok(Some(def)),
        (true, true) => Ok(None),
        (true, false) => Err(EngineError::Unsupported(alloc::format!(
            "constraint \"{cname}\" of domain \"{}\" does not exist",
            bare_of(&def.name)
        ))),
    }
}

fn domain_constraint_renamed(
    mut def: DomainDef,
    from: &str,
    to: String,
) -> Result<DomainDef, EngineError> {
    let bare = bare_of(&def.name).to_string();
    let not_null = !def.nullable && crate::ddl::domain_type::not_null_name(&def) == from;
    let taken = def.checks.iter().any(|c| c.name == to)
        || (!def.nullable && crate::ddl::domain_type::not_null_name(&def) == to);
    if taken {
        return Err(EngineError::Unsupported(alloc::format!(
            "constraint \"{to}\" for domain \"{bare}\" already exists"
        )));
    }
    if not_null {
        def.not_null_name = Some(to);
        return Ok(def);
    }
    match def.checks.iter_mut().find(|c| c.name == from) {
        Some(c) => {
            c.name = to;
            Ok(def)
        }
        None => Err(EngineError::Unsupported(alloc::format!(
            "constraint \"{from}\" for domain {bare} does not exist"
        ))),
    }
}
