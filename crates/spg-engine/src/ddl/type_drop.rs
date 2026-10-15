//! `DROP TYPE` and `DROP DOMAIN`. PostgreSQL 18.6 refuses to drop a type
//! something still uses — a table column, a composite type's field, a
//! domain built on it — and with CASCADE takes those along.

use spg_sql::namespace::display_key;
use spg_storage::{NonTableKind, TypeUse};

use super::*;

/// What a type's drop takes along.
enum Dependent {
    Type(TypeUse),
    Function(String),
    Cast(String, String),
    Operator(spg_storage::OperatorKey),
    View(String, bool),
}

/// `f(mood2[])`: a function by its name and its key's argument types.
fn function_shown(cat: &spg_storage::Catalog, key: &str) -> String {
    let name = cat
        .functions()
        .get(key)
        .map_or_else(|| String::from(key), |f| display_key(&f.name));
    let args = key
        .split_once('(')
        .map_or("", |(_, a)| a)
        .trim_end_matches(')');
    alloc::format!("{name}({args})")
}

impl Engine {
    pub(crate) fn exec_drop_domain(
        &mut self,
        names: &[String],
        if_exists: bool,
        cascade: bool,
    ) -> Result<QueryResult, EngineError> {
        let mut removed = 0usize;
        for name in names {
            let key = self
                .active_catalog()
                .user_type_key(name)
                .unwrap_or_else(|| name.clone());
            let cat = self.active_catalog();
            if !cat.domain_types().contains_key(&key) {
                let other_type = cat.user_type_key(name).is_some()
                    || crate::conversions::regtype_name_to_oid(&name.to_ascii_lowercase())
                        .is_some();
                if other_type {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "\"{}\" is not a domain",
                        spg_sql::namespace::display_key(name)
                    )));
                }
                self.type_target_missing(&key, if_exists)?;
                continue;
            }
            self.require_type_owner(&key, name)?;
            self.settle_type_uses("type", &key, cascade)?;
            self.drop_user_type(&key);
            removed += 1;
        }
        Ok(QueryResult::CommandOk {
            affected: removed,
            modified_catalog: removed > 0 && self.catalog_change_is_committed(),
        })
    }

    /// `DROP TYPE` covers enums and composite types (PostgreSQL groups
    /// `CREATE TYPE … AS ENUM` and `CREATE TYPE … AS (…)` under it).
    pub(crate) fn exec_drop_type(
        &mut self,
        names: &[String],
        if_exists: bool,
        cascade: bool,
    ) -> Result<QueryResult, EngineError> {
        let mut removed = 0usize;
        for name in names {
            let key = self
                .active_catalog()
                .user_type_key(name)
                .unwrap_or_else(|| name.clone());
            let cat = self.active_catalog();
            if !cat.enum_types().contains_key(&key)
                && !cat.composite_types().contains_key(&key)
                && !cat.domain_types().contains_key(&key)
            {
                self.type_target_missing(&key, if_exists)?;
                continue;
            }
            self.require_type_owner(&key, name)?;
            self.settle_type_uses("type", &key, cascade)?;
            self.drop_user_type(&key);
            removed += 1;
        }
        Ok(QueryResult::CommandOk {
            affected: removed,
            modified_catalog: removed > 0 && self.catalog_change_is_committed(),
        })
    }

    /// Refuse the drop while anything uses the type, or with CASCADE take
    /// every use along: through domains built on it, whose own uses go
    /// too, and the functions taking or returning it. `kind` is what owns
    /// the type, a table's or view's row type being dropped with it.
    pub(crate) fn settle_type_uses(
        &mut self,
        kind: &str,
        key: &str,
        cascade: bool,
    ) -> Result<(), EngineError> {
        let mut uses: Vec<(Dependent, String)> = Vec::new();
        self.collect_type_uses(key, &mut uses);
        if uses.is_empty() {
            return Ok(());
        }
        let cat = self.active_catalog();
        let described = |u: &Dependent| match u {
            Dependent::Type(TypeUse::Column { table, column }) => (
                "column",
                alloc::format!("{column} of table {}", display_key(table)),
            ),
            Dependent::Type(TypeUse::Field { composite, field }) => (
                "column",
                alloc::format!("{field} of composite type {}", display_key(composite)),
            ),
            Dependent::Type(TypeUse::Domain { domain }) => ("type", display_key(domain)),
            Dependent::Function(k) => ("function", function_shown(cat, k)),
            Dependent::Cast(s, t) => ("cast", crate::user_casts::cast_shown(cat, s, t)),
            Dependent::Operator(k) => ("operator", crate::user_operators::signature(cat, k)),
            Dependent::View(k, true) => ("materialized view", display_key(k)),
            Dependent::View(k, false) => ("view", display_key(k)),
        };
        if !cascade {
            let mut detail = String::new();
            for (i, (u, on)) in uses.iter().enumerate() {
                let head = if i == 0 { "DETAIL:  " } else { "" };
                let (kind, what) = described(u);
                detail.push_str(&alloc::format!(
                    "{head}{kind} {what} depends on type {on}\n"
                ));
            }
            return Err(EngineError::Unsupported(alloc::format!(
                "cannot drop {kind} {} because other objects depend on it\n\
                 {detail}HINT:  Use DROP ... CASCADE to drop the dependent objects too.",
                display_key(key)
            )));
        }
        let listed: Vec<(&'static str, String)> = uses.iter().map(|(u, _)| described(u)).collect();
        self.notice_cascade(&listed);
        for (u, _) in uses {
            match u {
                Dependent::Type(TypeUse::Column { table, column }) => {
                    self.drop_column_from(&table, column, true, true, super::Reach::FromParent)?;
                }
                Dependent::Type(TypeUse::Field { composite, field }) => {
                    self.active_catalog_mut()
                        .drop_composite_field(&composite, &field);
                }
                Dependent::Type(TypeUse::Domain { domain }) => self.drop_user_type(&domain),
                Dependent::Function(k) => {
                    self.active_catalog_mut().drop_function_by_key(&k);
                }
                Dependent::Cast(s, t) => {
                    self.active_catalog_mut().drop_user_cast(&s, &t);
                }
                Dependent::Operator(k) => {
                    self.active_catalog_mut().drop_user_operator(&k);
                }
                Dependent::View(k, true) => {
                    self.exec_drop_materialized_view(&[k], true)?;
                }
                Dependent::View(k, false) => {
                    self.exec_drop_view(&[k], true, true)?;
                }
            }
        }
        Ok(())
    }

    /// `ALTER COLUMN … TYPE` is refused while a column holds the table's rows.
    pub(crate) fn refuse_if_row_type_used(&self, tbl: &str) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        let key = cat.get(tbl).map(|t| t.schema().name.clone());
        match key.and_then(|k| self.first_column_using(&k)) {
            Some((table, column)) => Err(EngineError::Unsupported(alloc::format!(
                "cannot alter table \"{}\" because column \"{}.{column}\" uses its row type",
                display_key(tbl),
                display_key(&table)
            ))),
            None => Ok(()),
        }
    }

    /// What uses the type `on`, depth first and each level in the order it
    /// was made, as PostgreSQL lists it: a domain's own uses follow it.
    fn collect_type_uses(&self, on: &str, uses: &mut Vec<(Dependent, String)>) {
        let cat = self.active_catalog();
        let made = |u: &TypeUse| match u {
            TypeUse::Column { table, .. } => {
                crate::system_catalog::relation_oid(cat, table).unwrap_or(i64::MAX)
            }
            TypeUse::Field { composite: k, .. } | TypeUse::Domain { domain: k } => cat
                .oid_of(spg_storage::OidClass::Type, k)
                .map_or(i64::MAX, i64::from),
        };
        // the type's array's uses come first, as PostgreSQL lists them
        let mut level: Vec<(bool, i64, Dependent)> = cat
            .type_uses(on)
            .into_iter()
            // a materialized view's stored column is the view's, listed below
            .filter(|u| {
                !matches!(u, TypeUse::Column { table, .. }
                    if cat.materialized_views().contains_key(table))
            })
            .map(|u| {
                (
                    !self.used_as(&u, on).ends_with("[]"),
                    made(&u),
                    Dependent::Type(u),
                )
            })
            .collect();
        // a view casting to the type, in the order it was made among the rest
        for (view, _, materialized) in self.views_casting_to(on, None) {
            let oid = crate::system_catalog::relation_oid(cat, &view).unwrap_or(i64::MAX);
            level.push((true, oid, Dependent::View(view, materialized)));
        }
        level.sort_by_key(|(plain, made, _)| (*plain, *made));
        for (_, _, d) in level {
            let shown = match &d {
                Dependent::Type(u) => self.used_as(u, on),
                _ => display_key(on),
            };
            let domain = match &d {
                Dependent::Type(TypeUse::Domain { domain }) => Some(domain.clone()),
                _ => None,
            };
            uses.push((d, shown));
            if let Some(d) = domain {
                self.collect_type_uses(&d, uses);
            }
        }
        for (function, array) in cat.functions_using_type(on) {
            let shown = alloc::format!("{}{}", display_key(on), if array { "[]" } else { "" });
            uses.push((Dependent::Function(function), shown));
        }
        for (s, t) in self.casts_on_type(on) {
            uses.push((Dependent::Cast(s, t), display_key(on)));
        }
        for k in self.operators_on_type(on) {
            uses.push((Dependent::Operator(k), display_key(on)));
        }
    }

    /// The type a use depends on as PostgreSQL names it: a column of the
    /// type's array depends on the array type.
    fn used_as(&self, u: &TypeUse, on: &str) -> String {
        let cat = self.active_catalog();
        let array = match u {
            TypeUse::Column { table, column } => cat
                .get(table)
                .and_then(|t| {
                    t.schema()
                        .columns
                        .iter()
                        .find(|c| &c.name == column)
                        .cloned()
                })
                .and_then(|c| crate::user_type_arrays::column_user_type(cat, &c).map(|(_, a)| a))
                .unwrap_or(false),
            _ => false,
        };
        alloc::format!("{}{}", display_key(on), if array { "[]" } else { "" })
    }

    fn drop_user_type(&mut self, key: &str) {
        let cat = self.active_catalog_mut();
        if let Some(oid) = cat.oid_of(spg_storage::OidClass::Type, key) {
            cat.set_type_acl(oid, None);
        }
        if cat.drop_enum_type(key) {
            cat.clear_object_owner(NonTableKind::EnumType, key);
        }
        if cat.drop_composite_type(key) {
            cat.clear_object_owner(NonTableKind::CompositeType, key);
        }
        if cat.drop_domain_type(key) {
            cat.clear_object_owner(NonTableKind::DomainType, key);
        }
    }
}
