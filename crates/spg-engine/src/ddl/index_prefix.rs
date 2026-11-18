//! MySQL's column prefix in an index key, `s(5)`: the first n characters of
//! a string column. Checked as MySQL 9.7.2 checks it; a UNIQUE index keys
//! the part on `left(s, n)`, so it refuses rows that share the prefix.

use alloc::format;
use alloc::string::String;
use alloc::vec;

use spg_sql::ast::{CallSyntax, ColumnName, CreateIndexStatement, Expr, Literal, SrcToken};
use spg_storage::DataType;

use crate::{Engine, EngineError};

pub(super) const INCORRECT: &str = "Incorrect prefix key; the used key part isn't a string, the used length \
                         is longer than the key part, or the storage engine doesn't support \
                         unique prefix keys";

impl Engine {
    /// Refuses a prefix MySQL refuses, and a TEXT key part without one, and
    /// drops a prefix that covers the whole column, which MySQL records as
    /// no prefix.
    pub(super) fn apply_index_prefixes(
        &self,
        stmt: &mut CreateIndexStatement,
    ) -> Result<(), EngineError> {
        let Some(t) = self
            .active_catalog()
            .get_written(&stmt.table, stmt.table_qualified)
        else {
            return Ok(());
        };
        let columns = t.schema().columns.clone();
        if self.sess().speaks_mysql {
            let parts = core::iter::once((&stmt.column, &stmt.expression))
                .chain(stmt.extra_columns.iter().zip(&stmt.extra_expressions));
            for (k, (name, expression)) in parts.enumerate() {
                let prefix = stmt.prefix_lengths.get(k).copied().flatten();
                if expression.is_none() {
                    super::text_keys::check_key(&columns, core::slice::from_ref(name), &[prefix])?;
                }
            }
        }
        if stmt.prefix_lengths.is_empty() {
            return Ok(());
        }
        for (i, slot) in stmt.prefix_lengths.iter_mut().enumerate() {
            let Some(n) = *slot else { continue };
            let name = if i == 0 {
                &stmt.column
            } else {
                &stmt.extra_columns[i - 1]
            };
            let Some(col) = columns.iter().find(|c| c.name.eq_ignore_ascii_case(name)) else {
                return Err(EngineError::Unsupported(format!(
                    "Key column '{name}' doesn't exist in table"
                )));
            };
            if n == 0 {
                return Err(EngineError::Unsupported(format!(
                    "Key part '{name}' length cannot be 0"
                )));
            }
            let width = match col.ty {
                DataType::Bytes => col.mysql_binary.map(|b| b.len),
                DataType::Text => None,
                DataType::Varchar(w) | DataType::Char(w) => Some(w),
                _ => return Err(EngineError::Unsupported(String::from(INCORRECT))),
            };
            if width.is_some_and(|w| n > w) {
                return Err(EngineError::Unsupported(String::from(INCORRECT)));
            }
            if width == Some(n) {
                *slot = None;
                continue;
            }
            if stmt.is_unique {
                let key = Expr::FunctionCall {
                    name: String::from("left"),
                    args: vec![
                        Expr::Column(ColumnName {
                            token: SrcToken::NONE,
                            qualifier: None,
                            name: col.name.clone(),
                        }),
                        Expr::Literal(Literal::Integer(i64::from(n))),
                    ],
                    syntax: CallSyntax::Written,
                };
                match i {
                    0 => stmt.expression = Some(key),
                    _ => stmt.extra_expressions[i - 1] = Some(key),
                }
            }
        }
        if stmt.prefix_lengths.iter().all(Option::is_none) {
            stmt.prefix_lengths.clear();
        }
        Ok(())
    }
}
