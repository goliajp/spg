//! `DROP TYPE` and `DROP DOMAIN`. PostgreSQL 18.6 refuses to drop a type
//! something still uses — a table column, a composite type's field, a
//! domain built on it — and with CASCADE takes those along.

use spg_sql::namespace::display_key;

use super::sequence_drop::shown_relation;
use crate::reg_names::visible_type;
use spg_storage::{NonTableKind, TypeUse};

use super::*;

mod uses;

/// What a type's drop takes along.
enum Dependent {
    Type(TypeUse),
    Function(String),
    Cast(String, String),
    Operator(spg_storage::OperatorKey),
    View(String, bool),
}

/// A column of a table that goes too.
fn within(u: &Dependent, gone: &[String]) -> bool {
    matches!(u, Dependent::Type(TypeUse::Column { table, .. }) if gone.contains(table))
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
    // a temporary table's row type, kept as `pg_temp.t`, is shown as it is reached
    let args: Vec<String> = (args.split(',').filter(|a| !a.is_empty()))
        .map(|a| {
            if a.trim().starts_with("pg_temp.") {
                crate::system_catalog::proc_args::shown_type_word(cat, a.trim())
            } else {
                String::from(a)
            }
        })
        .collect();
    alloc::format!("{name}({})", args.join(","))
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
                .unwrap_or_else(|| spg_sql::namespace::unreached_key(name));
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
                .unwrap_or_else(|| spg_sql::namespace::unreached_key(name));
            let cat = self.active_catalog();
            if let Some((def, true)) = cat.range_type_of(&key) {
                return Err(super::range_type::required_by(&key, &def.name, cat));
            }
            if !cat.enum_types().contains_key(&key)
                && !cat.composite_types().contains_key(&key)
                && !cat.domain_types().contains_key(&key)
                && cat.range_type_of(&key).is_none()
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

    /// Refuse the drop while anything uses the type, or with CASCADE take every use along: through
    /// domains built on it, whose own uses go too, and the functions taking or returning it. `kind`
    /// is what owns the type, a table's or view's row type being dropped with it. The refusal's
    /// line for each use of the type `key`, as
    /// [`Self::settle_type_uses`] words them.
    pub(crate) fn type_use_lines(&self, key: &str, gone: &[String]) -> Vec<String> {
        let mut uses: Vec<(Dependent, String)> = Vec::new();
        self.collect_type_uses(key, &mut uses);
        uses.retain(|(u, _)| !within(u, gone));
        let cat = self.active_catalog();
        uses.iter()
            .map(|(u, on)| use_line(describe_use(cat, u), on))
            .collect()
    }

    pub(crate) fn settle_type_uses(
        &mut self,
        kind: &str,
        key: &str,
        cascade: bool,
    ) -> Result<(), EngineError> {
        let told = self.settle_type_uses_told(kind, key, &[], cascade)?;
        self.notice_dropped(&told);
        Ok(())
    }

    /// One cascade notice for the objects `told` names (`view tv`), as
    /// PostgreSQL words it: the one, or how many and then each.
    pub(crate) fn notice_dropped(&mut self, told: &[String]) {
        match told {
            [] => {}
            [one] => self.notice(alloc::format!("drop cascades to {one}")),
            many => {
                let mut msg = alloc::format!("drop cascades to {} other objects", many.len());
                for (i, what) in many.iter().enumerate() {
                    let head = if i == 0 { "\nDETAIL:  " } else { "\n" };
                    msg.push_str(&alloc::format!("{head}drop cascades to {what}"));
                }
                self.notice(msg);
            }
        }
    }

    /// [`Self::settle_type_uses`], the cascade's notice lines handed back
    /// (`column r of table u`) for the caller to word with its own.
    pub(crate) fn settle_type_uses_told(
        &mut self,
        kind: &str,
        key: &str,
        gone: &[String],
        cascade: bool,
    ) -> Result<Vec<String>, EngineError> {
        let mut uses: Vec<(Dependent, String)> = Vec::new();
        self.collect_type_uses(key, &mut uses);
        uses.retain(|(u, _)| !within(u, gone));
        if uses.is_empty() {
            return Ok(Vec::new());
        }
        let cat = self.active_catalog();
        let described = |u: &Dependent| describe_use(cat, u);
        if !cascade {
            let mut detail = String::new();
            for (i, line) in uses
                .iter()
                .map(|(u, on)| use_line(described(u), on))
                .enumerate()
            {
                let head = if i == 0 { "DETAIL:  " } else { "" };
                detail.push_str(&alloc::format!("{head}{line}\n"));
            }
            return Err(EngineError::Unsupported(alloc::format!(
                "cannot drop {kind} {} because other objects depend on it\n\
                 {detail}HINT:  Use DROP ... CASCADE to drop the dependent objects too.",
                visible_type(cat, key)
            )));
        }
        let told: Vec<String> = (uses.iter())
            .map(|(u, _)| described(u))
            .map(|(k, w)| alloc::format!("{k} {w}"))
            .collect();
        // a view reading a column goes before the column, as part of this drop
        let (views, rest): (Vec<_>, Vec<_>) = uses
            .into_iter()
            .partition(|(u, _)| matches!(u, Dependent::View(..)));
        for (u, _) in views.into_iter().chain(rest) {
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
        Ok(told)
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
        if cat.drop_range_type(key) {
            cat.clear_object_owner(NonTableKind::RangeType, key);
        }
    }
}

/// A use of a type as the refusal words it: `column r of table u depends on type t`.
fn use_line((kind, what): (&str, String), on: &str) -> String {
    alloc::format!("{kind} {what} depends on {on}")
}

/// What a use of a type is, and its name, as a refusal or a cascade notice words it.
fn describe_use(cat: &spg_storage::Catalog, u: &Dependent) -> (&'static str, String) {
    match u {
        Dependent::Type(TypeUse::Column { table, column }) => (
            "column",
            alloc::format!("{column} of table {}", shown_relation(cat, table)),
        ),
        Dependent::Type(TypeUse::Field { composite, field }) => (
            "column",
            alloc::format!("{field} of composite type {}", visible_type(cat, composite)),
        ),
        Dependent::Type(TypeUse::Domain { domain }) => ("type", visible_type(cat, domain)),
        Dependent::Function(k) => ("function", function_shown(cat, k)),
        Dependent::Cast(s, t) => ("cast", crate::user_casts::cast_shown(cat, s, t)),
        Dependent::Operator(k) => ("operator", crate::user_operators::signature(cat, k)),
        Dependent::View(k, true) => ("materialized view", shown_relation(cat, k)),
        Dependent::View(k, false) => ("view", shown_relation(cat, k)),
    }
}
