//! Which tables an `ALTER TABLE` writes out again and why, as PostgreSQL
//! 18.6 fires `table_rewrite` for them. Found before the command runs, so a
//! command its own checks refuse names no table.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{AlterTableStatement, AlterTableTarget as T, ColumnDef, Expr, TableConstraint};
use spg_storage::{ColumnSchema, DataType, Table};

use crate::conversions::column_type_to_data_type;
use crate::system_catalog::{column_atttypmod, pg_atttypmod, pg_type_oid};
use crate::{Engine, casts};

/// The reasons, as `pg_event_trigger_table_rewrite_reason` adds them up.
const PERSISTENCE: i32 = 1;
const DEFAULT: i32 = 2;
const COLUMN_TYPE: i32 = 4;

fn column<'t>(t: &'t Table, name: &str) -> Option<&'t ColumnSchema> {
    let mut cols = t.schema().columns.iter();
    cols.find(|c| c.name.eq_ignore_ascii_case(name))
}

/// Whether the type modifier `to` admits every value `from` admits, so the
/// values stay as they are.
fn modifier_widens(ty: i64, from: i32, to: i32) -> bool {
    if to == -1 || from == to {
        return true;
    }
    match ty {
        // varchar, varbit
        1043 | 1562 => from != -1 && to >= from,
        // time, timetz, timestamp, timestamptz; 6 is all there is
        1083 | 1266 | 1114 | 1184 => to >= 6 || (from != -1 && to >= from),
        // interval, whose fields stay
        1186 => from != -1 && from >> 16 == to >> 16 && to & 0xffff >= from & 0xffff,
        // numeric keeps its scale
        1700 => {
            let (f, t) = (from - 4, to - 4);
            from != -1 && f & 0xffff == t & 0xffff && t >> 16 >= f >> 16
        }
        _ => false,
    }
}

/// Whether a value of type `from` is one of type `to` as it stands.
fn same_bytes(from: i64, to: i64) -> bool {
    from == to
        || casts::CASTS
            .iter()
            .any(|c| (c.0, c.1) == (from, to) && c.3 == "b")
}

impl Engine {
    /// Every table the command writes out again with its reasons, in the
    /// order it reaches them; none when it will be refused first.
    pub(super) fn tables_rewritten(&self, s: &AlterTableStatement) -> Vec<(i64, i32)> {
        let Some(t) = self.active_catalog().get(&s.name) else {
            return Vec::new();
        };
        if self.will_be_refused(t, &s.targets) {
            return Vec::new();
        }
        let mut out = Vec::new();
        self.add_rewritten(t, &s.targets, s.only, &mut out);
        out
    }

    fn add_rewritten(&self, t: &Table, targets: &[T], only: bool, out: &mut Vec<(i64, i32)>) {
        let cat = self.active_catalog();
        let key = &t.schema().name;
        // a partitioned table holds no rows of its own
        if t.schema().partitioned_as().is_none() {
            let reason = (targets.iter()).fold(0, |r, target| r | self.rewrite_reason(t, target));
            let oid = crate::system_catalog::relation_oid(cat, key);
            if let (Some(oid), 1..) = (oid, reason) {
                out.push((oid, reason));
            }
        }
        if only {
            return;
        }
        let inherited: Vec<T> = (targets.iter())
            .filter(|t| !matches!(t, T::SetLogged(_)))
            .cloned()
            .collect();
        for child in crate::partition::children_of_parent(cat, key) {
            if let Some(child) = cat.get_by_key(&child) {
                self.add_rewritten(child, &inherited, false, out);
            }
        }
    }

    /// The checks the command makes before it writes a row.
    fn will_be_refused(&self, t: &Table, targets: &[T]) -> bool {
        let added = |name: &str| {
            targets.iter().any(|t| {
                matches!(t, T::AddColumn { column, .. } if column.name.eq_ignore_ascii_case(name))
            })
        };
        let missing = |name: &str| column(t, name).is_none() && !added(name);
        let primary = |t: &&T| match t {
            T::AddTableConstraint { constraint, .. } => {
                matches!(constraint, TableConstraint::PrimaryKey { .. })
            }
            T::AddColumn { column, .. } => column.is_primary_key,
            _ => false,
        };
        let mut keys = t.schema().uniqueness_constraints.iter();
        let keyed = keys.any(|u| u.is_primary_key);
        if usize::from(keyed) + targets.iter().filter(primary).count() > 1 {
            return true;
        }
        targets.iter().any(|target| match target {
            T::AlterColumnType { column: name, .. } => {
                missing(name) || self.type_change_refused(t, name, target)
            }
            T::AddColumn {
                column: def,
                if_not_exists,
                ..
            } => !if_not_exists && column(t, &def.name).is_some(),
            T::DropColumn {
                column, if_exists, ..
            } => !if_exists && missing(column),
            T::AlterColumnSetDefault { column, .. }
            | T::AlterColumnDropDefault { column }
            | T::AlterColumnSetNotNull { column, .. }
            | T::AlterColumnDropNotNull { column }
            | T::AlterColumnSetExpression { column, .. } => missing(column),
            T::AddTableConstraint { constraint, .. } => match constraint {
                TableConstraint::Check { expr, .. } => columns_in(expr).iter().any(|c| missing(c)),
                TableConstraint::PrimaryKey { columns, .. }
                | TableConstraint::Unique { columns, .. } => columns.iter().any(|c| missing(c)),
                _ => false,
            },
            _ => false,
        })
    }

    fn type_change_refused(&self, t: &Table, name: &str, target: &T) -> bool {
        let Some(old) = column(t, name) else {
            return true;
        };
        let read = |c: &ColumnSchema| {
            (c.generated_stored_expr.as_ref()).is_some_and(|e| {
                crate::system_catalog::referenced_columns(t, e).contains(&old.name)
            })
        };
        if !self.views_reading(&t.schema().name, &old.name).is_empty()
            || t.schema().columns.iter().any(read)
        {
            return true;
        }
        let T::AlterColumnType { using, .. } = target else {
            return false;
        };
        let Some(new) = self.declared_by(target) else {
            return true;
        };
        let made = |c: &ColumnSchema| c.user_enum_type.clone().or(c.user_range_type.clone());
        let plain = [old, &new].iter().all(|c| user_type(c).is_none());
        using.is_none()
            && if plain {
                !casts::assignable(old.ty, new.ty)
            } else {
                made(&new).is_some() && made(&new) != made(old)
            }
    }

    /// The column an `ALTER COLUMN … TYPE` declares; `None` for no such type.
    fn declared_by(&self, target: &T) -> Option<ColumnSchema> {
        let T::AlterColumnType {
            column,
            new_type,
            user_type,
            time_precision,
            interval_fields,
            elem_len,
            ..
        } = target
        else {
            return None;
        };
        let ty = match user_type {
            Some(_) => DataType::Text,
            None => column_type_to_data_type(*new_type),
        };
        let mut c = ColumnSchema::new(column.clone(), ty, true);
        c.user_enum_type.clone_from(user_type);
        (c.time_precision, c.elem_len) = (*time_precision, *elem_len);
        c.interval_fields = *interval_fields;
        self.resolve_declared_type(&mut c).ok()?;
        Some(c)
    }

    fn rewrite_reason(&self, t: &Table, target: &T) -> i32 {
        let when = |yes: bool, reason| if yes { reason } else { 0 };
        match target {
            T::SetLogged(logged) => when(t.schema().unlogged == *logged, PERSISTENCE),
            T::AddColumn { column: def, .. } => {
                let new = column(t, &def.name).is_none();
                when(new && self.added_values_vary(def), DEFAULT)
            }
            T::AlterColumnSetExpression { column: name, .. } => {
                let stored = column(t, name).is_some_and(|c| {
                    c.generated_stored_expr.is_some()
                        && !c.mysql.as_ref().is_some_and(|m| m.is_virtual)
                });
                when(stored, DEFAULT)
            }
            T::AlterColumnType {
                column: name,
                using,
                ..
            } => {
                let (Some(old), Some(new)) = (column(t, name), self.declared_by(target)) else {
                    return 0;
                };
                when(self.values_change(old, &new, using.as_ref()), COLUMN_TYPE)
            }
            _ => 0,
        }
    }

    /// Whether a column added to a table with rows has to be written into
    /// each: its value differs between them, or its type checks it.
    fn added_values_vary(&self, def: &ColumnDef) -> bool {
        let domain = def.user_type_ref.as_deref().and_then(|w| {
            let cat = self.active_catalog();
            cat.user_type_key(w)
        });
        def.auto_increment
            || def.identity.is_some()
            || (def.generated_stored_expr.is_some() && !def.mysql.is_virtual)
            || domain.is_some_and(|d| self.domain_checks(&d))
            || def.default.as_ref().is_some_and(|e| self.calls_volatile(e))
    }

    /// Whether the domain under `key`, or one it is made from, refuses a value.
    fn domain_checks(&self, key: &str) -> bool {
        let cat = self.active_catalog();
        cat.domain_types().get(key).is_some_and(|d| {
            !d.nullable
                || !d.checks.is_empty()
                || d.base_domain
                    .as_deref()
                    .is_some_and(|b| self.domain_checks(b))
        })
    }

    fn calls_volatile(&self, e: &Expr) -> bool {
        let cat = self.active_catalog();
        let mut found = false;
        let _ = e.clone().for_each_node_mut::<()>(
            &mut |n| {
                if let Expr::FunctionCall { name, .. } = n {
                    let made = cat.functions_on_path(name);
                    found |= if made.is_empty() {
                        crate::system_catalog::proc_attrs::is_volatile_builtin(name)
                    } else {
                        made.iter()
                            .any(|f| f.volatility == spg_storage::FN_VOLATILE)
                    };
                }
                Ok(())
            },
            &mut |_| Ok(()),
        );
        found
    }

    fn values_change(&self, old: &ColumnSchema, new: &ColumnSchema, using: Option<&Expr>) -> bool {
        let itself =
            |e: &Expr| matches!(e, Expr::Column(c) if c.name.eq_ignore_ascii_case(&old.name));
        if using.is_some_and(|e| !itself(e)) {
            return true;
        }
        if new
            .user_domain_type
            .as_deref()
            .is_some_and(|d| self.domain_checks(d))
        {
            return true;
        }
        let own = made_type;
        if own(old).is_some() || own(new).is_some() {
            return own(old) != own(new);
        }
        let (from, to) = (pg_type_oid(old.ty), pg_type_oid(new.ty));
        let zoned = matches!((from, to), (1114, 1184) | (1184, 1114));
        let utc = matches!(self.session_tz(), crate::SessionTz::Utc);
        if !(same_bytes(from, to) || zoned && utc) {
            return true;
        }
        let modifier = |c: &ColumnSchema| match c.user_domain_type {
            Some(_) => pg_atttypmod(c.ty),
            None => column_atttypmod(c),
        };
        // a modifier means something only to its own type
        let held = if from == to || zoned {
            modifier(old)
        } else {
            -1
        };
        !modifier_widens(to, held, modifier(new))
    }
}

/// The user type a column is declared with.
fn user_type(c: &ColumnSchema) -> Option<&String> {
    c.user_enum_type
        .as_ref()
        .or(c.user_domain_type.as_ref())
        .or(c.user_composite_type.as_ref())
        .or(c.user_range_type.as_ref())
}

/// The same, when its values are not those of a built-in type.
fn made_type(c: &ColumnSchema) -> Option<&String> {
    user_type(c).filter(|_| c.user_domain_type.is_none())
}

/// The columns `e` names.
fn columns_in(e: &Expr) -> Vec<String> {
    let mut out = Vec::new();
    let _ = e.clone().for_each_node_mut::<()>(
        &mut |n| {
            if let Expr::Column(c) = n {
                out.push(c.name.clone());
            }
            Ok(())
        },
        &mut |_| Ok(()),
    );
    out
}
