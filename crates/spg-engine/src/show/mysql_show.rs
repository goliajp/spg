//! The statements of [`spg_sql::mysql_show`].

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, Expr, Literal};
use spg_sql::mysql_show::{MysqlShow, MysqlShowFilter, MysqlShown};
use spg_storage::{ColumnSchema, DataType, Row, StorageError, Value};

use super::column_text::{self, Default};
use crate::eval::mysql_numbers::value_is_zero;
use crate::{Engine, EngineError, QueryResult};

type Listing = (Vec<ColumnSchema>, Vec<Row<'static>>);

impl Engine {
    pub(crate) fn exec_mysql_show(&self, s: &MysqlShow) -> Result<QueryResult, EngineError> {
        let (columns, rows) = match &s.what {
            MysqlShown::Columns(table) => self.mysql_columns_of(table, s.full)?,
            MysqlShown::CreateDatabase {
                name,
                if_not_exists,
            } => {
                let text = self.mysql_create_database_text(name, *if_not_exists)?;
                let columns = ["Database", "Create Database"]
                    .map(|n| ColumnSchema::new(n, DataType::Text, false));
                let row = Row::new(alloc::vec![Value::text(name.clone()), Value::text(text)]);
                (columns.into(), alloc::vec![row])
            }
        };
        let rows = match &s.filter {
            None => rows,
            Some(f) => self.shown_rows(&columns, rows, f)?,
        };
        Ok(QueryResult::Rows { columns, rows })
    }

    /// The rows LIKE or WHERE keeps.
    fn shown_rows(
        &self,
        columns: &[ColumnSchema],
        rows: Vec<Row<'static>>,
        filter: &MysqlShowFilter,
    ) -> Result<Vec<Row<'static>>, EngineError> {
        let wanted = match filter {
            MysqlShowFilter::Where(e) => (**e).clone(),
            MysqlShowFilter::Like(p) => Expr::Like {
                expr: alloc::boxed::Box::new(Expr::Column(ColumnName::bare(
                    columns[0].name.clone(),
                ))),
                pattern: alloc::boxed::Box::new(Expr::Literal(Literal::String(p.clone()))),
                negated: false,
                case_insensitive: true,
            },
        };
        let ctx = self.ev_ctx(columns, None);
        let mut kept = Vec::new();
        for row in rows {
            let v = crate::eval::eval_expr(&wanted, &row, &ctx)?;
            if !matches!(v, Value::Null | Value::Bool(false)) && !value_is_zero(&v) {
                kept.push(row);
            }
        }
        Ok(kept)
    }

    fn mysql_columns_of(&self, table: &str, full: bool) -> Result<Listing, EngineError> {
        let cat = self.active_catalog();
        let t = cat.get(table).ok_or_else(|| {
            EngineError::Storage(StorageError::TableNotFound { name: table.into() })
        })?;
        let mut columns: Vec<ColumnSchema> = [
            "Field",
            "Type",
            "Collation",
            "Null",
            "Key",
            "Default",
            "Extra",
            "Privileges",
            "Comment",
        ]
        .into_iter()
        .map(|n| ColumnSchema::new(n, DataType::Text, matches!(n, "Collation" | "Default")))
        .collect();
        if !full {
            columns.truncate(7);
            columns.remove(2);
        }
        let keys = super::column_keys(cat, t);
        let row = |(i, c): (usize, &ColumnSchema)| {
            let default = match column_text::default(c) {
                Default::None => Value::Null,
                Default::Expr(t) => Value::text(crate::mysql_expr_text::escaped(&t)),
                Default::Now(t) | Default::Constant(_, t) => Value::text(t),
            };
            let mut values = alloc::vec![
                Value::text(c.name.clone()),
                Value::text(column_text::mysql_type(c)),
                crate::system_catalog::mysql_column_collation(c),
                Value::text::<&str>(if c.nullable { "YES" } else { "NO" }),
                Value::text::<&str>(keys[i].shown()),
                default,
                Value::text(column_text::extra(c)),
            ];
            if full {
                let comment = c.mysql.as_ref().and_then(|m| m.comment.clone());
                values.push(Value::text("select,insert,update,references"));
                values.push(Value::text(comment.unwrap_or_else(String::new)));
            } else {
                values.remove(2);
            }
            Row::new(values)
        };
        let rows = t.schema().columns.iter().enumerate().map(row).collect();
        Ok((columns, rows))
    }
}
