//! What MySQL 9.7 refuses of a whole table: an AUTO_INCREMENT column no key
//! begins with, a CHECK that reads one, a foreign key between columns of
//! different types, and a column taken from under what reads it. Asked of
//! the table as a statement leaves it, so each refusal is of something that
//! statement did.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Expr;
use spg_storage::{Catalog, ColumnSchema, DataType, Table};

use crate::{Engine, EngineError};

fn refuse(message: String) -> EngineError {
    EngineError::Unsupported(message)
}

pub(crate) fn null_in_primary_key() -> EngineError {
    refuse(
        "All parts of a PRIMARY KEY must be NOT NULL; if you need NULL in a key, use UNIQUE instead"
            .into(),
    )
}

/// Whether the stored expression `text` reads the column `name`.
fn reads(text: &str, name: &str) -> bool {
    let Ok(e) = spg_sql::parser::parse_expression(text) else {
        return false;
    };
    let mut found = false;
    crate::describe::walk_expr(&e, &mut |n| {
        found |= matches!(n, Expr::Column(c) if c.name.eq_ignore_ascii_case(name));
    });
    found
}

/// Whether `text` reads column `name`, and whether it reads another.
fn reads_besides(text: &str, name: &str) -> (bool, bool) {
    let Ok(e) = spg_sql::parser::parse_expression(text) else {
        return (false, false);
    };
    let (mut this, mut other) = (false, false);
    crate::describe::walk_expr(&e, &mut |n| {
        if let Expr::Column(c) = n {
            let named = c.name.eq_ignore_ascii_case(name);
            (this, other) = (this || named, other || !named);
        }
    });
    (this, other)
}

/// Whether a key of `t` begins with the column at `pos`.
fn begins_a_key(t: &Table, pos: usize) -> bool {
    let schema = t.schema();
    let constraint = |uc: &spg_storage::UniquenessConstraint| uc.columns.first() == Some(&pos);
    schema.uniqueness_constraints.iter().any(constraint)
        || (t.indices().iter()).any(|i| i.column_position == pos && i.expression.is_none())
}

fn table_fault(t: &Table) -> Option<EngineError> {
    let cols = &t.schema().columns;
    if !cols.iter().any(crate::mysql_invisible::visible) {
        return Some(refuse(
            "A table must have at least one visible column.".into(),
        ));
    }
    let refused = (t.schema().checks.iter()).find_map(crate::mysql_disallowed::check);
    if refused.is_some() {
        return refused;
    }
    let autos: Vec<usize> = (0..cols.len())
        .filter(|i| cols[*i].auto_increment)
        .collect();
    let [auto] = autos[..] else {
        return (!autos.is_empty()).then(not_one_key);
    };
    if !begins_a_key(t, auto) {
        return Some(not_one_key());
    }
    let read = (t.schema().checks.iter()).find(|c| reads(&c.expr, &cols[auto].name))?;
    let name = read.name.as_deref().unwrap_or_default();
    Some(refuse(alloc::format!(
        "Check constraint '{name}' cannot refer to an auto-increment column."
    )))
}

fn not_one_key() -> EngineError {
    refuse(
        "Incorrect table definition; there can be only one auto column and it must be defined as a key"
            .into(),
    )
}

/// Whether a foreign key may join the two columns: the same type and sign,
/// and for strings, whose lengths may differ, the same collation.
fn joinable(a: &ColumnSchema, b: &ColumnSchema) -> bool {
    let is_string = |c: &ColumnSchema| {
        matches!(
            c.ty,
            DataType::Text | DataType::Varchar(_) | DataType::Char(_)
        ) && c.mysql_members().is_none()
    };
    if is_string(a) && is_string(b) {
        let collation = crate::system_catalog::mysql_collation_name;
        return collation(a) == collation(b);
    }
    let named = crate::system_catalog::mysql_data_type_text_of;
    let strings = ["char", "varchar", "binary", "varbinary"];
    let same = named(a) == named(b)
        || (a.mysql_binary.is_some() && b.mysql_binary.is_some())
            && strings.contains(&named(a).as_str());
    // DECIMALs of any precision and scale join
    same && a.is_unsigned == b.is_unsigned
}

/// The first foreign key of `t`, past the first `known`, whose columns differ.
fn unjoinable_key(cat: &Catalog, t: &Table, known: usize) -> Option<EngineError> {
    let schema = t.schema();
    let (key, pair) =
        (schema.foreign_keys.iter().enumerate().skip(known)).find_map(|(n, fk)| {
            let parent = if fk.parent_table == schema.name {
                t
            } else {
                cat.get_by_key(&fk.parent_table)?
            };
            let mut pairs =
                (fk.local_columns.iter().zip(&fk.parent_columns)).filter_map(|(l, p)| {
                    Some((schema.columns.get(*l)?, parent.schema().columns.get(*p)?))
                });
            let pair = pairs.find(|(l, p)| !joinable(l, p))?;
            let table = spg_sql::namespace::relname(&schema.name);
            Some((crate::mysql_fk_text::fk_name(fk, table, n), pair))
        })?;
    let (child, parent) = pair;
    Some(refuse(alloc::format!(
        "Referencing column '{}' and referenced column '{}' in foreign key constraint '{key}' are incompatible.",
        child.name,
        parent.name
    )))
}

/// What a table was before a statement changed it.
pub(crate) struct Before {
    faulty: bool,
    foreign_keys: usize,
    columns: Vec<ColumnSchema>,
}

impl Engine {
    pub(crate) fn mysql_table_before(&self, key: &str) -> Option<Before> {
        let t = (self.active_catalog().get_by_key(key)).filter(|_| self.sess().speaks_mysql)?;
        Some(Before {
            faulty: table_fault(t).is_some(),
            foreign_keys: t.schema().foreign_keys.len(),
            columns: t.schema().columns.clone(),
        })
    }

    /// Refuses the table under `key` for what the statement that made it
    /// (`before` is `None`) or changed it did.
    pub(crate) fn refuse_mysql_table(
        &self,
        key: &str,
        before: Option<&Before>,
    ) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        let Some(t) = cat.get_by_key(key).filter(|_| self.sess().speaks_mysql) else {
            return Ok(());
        };
        if !before.is_some_and(|b| b.faulty)
            && let Some(e) = table_fault(t)
        {
            return Err(e);
        }
        let known = before.map_or(0, |b| b.foreign_keys);
        let retyped = before.is_some_and(|b| {
            let was = |c: &ColumnSchema| b.columns.iter().find(|o| o.name == c.name);
            (t.schema().columns.iter()).any(|c| was(c).is_some_and(|o| !joinable(o, c)))
        });
        if let Some(e) = unjoinable_key(cat, t, if retyped { 0 } else { known }) {
            return Err(e);
        }
        if retyped {
            let names = cat.visible_relation_keys();
            let children = names.iter().filter_map(|n| cat.get_by_key(n)).filter(|c| {
                c.schema()
                    .foreign_keys
                    .iter()
                    .any(|fk| fk.parent_table == key)
            });
            if let Some(e) = children.into_iter().find_map(|c| unjoinable_key(cat, c, 0)) {
                return Err(e);
            }
        }
        Ok(())
    }

    /// Refuses one ALTER TABLE action for the column it names.
    pub(crate) fn refuse_mysql_target(
        &self,
        tbl: &str,
        target: &spg_sql::ast::AlterTableTarget,
    ) -> Result<(), EngineError> {
        use spg_sql::ast::AlterTableTarget as T;
        let Some(t) = (self.active_catalog().get(tbl)).filter(|_| self.sess().speaks_mysql) else {
            return Ok(());
        };
        let cols = &t.schema().columns;
        let named = |n: &str| cols.iter().find(|c| c.name.eq_ignore_ascii_case(n));
        let refused = match target {
            T::DropColumn {
                column, if_exists, ..
            } if !if_exists && named(column).is_none() => {
                alloc::format!("Can't DROP '{column}'; check that column/key exists")
            }
            T::ModifyColumn(spg_sql::ast::ModifyColumn { column: c, .. })
            | T::RenameColumn { old: c, .. }
            | T::AlterColumnSetDefault { column: c, .. }
            | T::AlterColumnDropDefault { column: c }
            | T::AlterColumnSetVisible { column: c, .. }
                if named(c).is_none() =>
            {
                let table = spg_sql::namespace::relname(tbl);
                alloc::format!("Unknown column '{c}' in '{table}'")
            }
            T::AlterColumnSetDefault {
                column,
                default_expr,
                ..
            } => match named(column) {
                Some(c) if c.generated_stored_expr.is_some() => {
                    String::from("Incorrect usage of DEFAULT and generated column")
                }
                Some(c)
                    if !c.nullable
                        && matches!(default_expr, Expr::Literal(spg_sql::ast::Literal::Null)) =>
                {
                    alloc::format!("Invalid default value for '{}'", c.name)
                }
                _ => return Ok(()),
            },
            _ => return Ok(()),
        };
        Err(refuse(refused))
    }

    /// Keeps a default as it was written in parentheses.
    pub(crate) fn keep_default_text(&mut self, tbl: &str, column: &str, written: Option<String>) {
        let table = self.active_catalog_mut().get_mut(tbl);
        let cols = table.map(|t| &mut t.schema_mut().columns);
        let col = cols.and_then(|c| c.iter_mut().find(|c| c.name.eq_ignore_ascii_case(column)));
        if let (Some(col), Some(text)) = (col, written) {
            col.default_text = Some(text);
        }
    }

    /// Refuses to rename or drop a column a generated column reads, or to
    /// rename one a CHECK reads or drop one a CHECK reads besides another;
    /// a CHECK of the dropped column alone goes with it.
    pub(crate) fn refuse_read_column(
        &self,
        tbl: &str,
        column: &str,
        renamed: bool,
    ) -> Result<(), EngineError> {
        let Some(t) = (self.active_catalog().get(tbl)).filter(|_| self.sess().speaks_mysql) else {
            return Ok(());
        };
        let schema = t.schema();
        let expressions =
            (schema.columns.iter()).filter_map(|c| c.generated_stored_expr.as_deref());
        if expressions.into_iter().any(|e| reads(e, column)) {
            return Err(refuse(alloc::format!(
                "Column '{column}' has a generated column dependency."
            )));
        }
        let check = schema
            .checks
            .iter()
            .find(|c| matches!(reads_besides(&c.expr, column), (true, other) if renamed || other));
        match check {
            Some(c) => Err(refuse(alloc::format!(
                "Check constraint '{}' uses column '{column}', hence column cannot be dropped or renamed.",
                c.name.as_deref().unwrap_or_default()
            ))),
            None => Ok(()),
        }
    }
}
