//! The statements of [`spg_sql::mysql_show`].

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, Expr, Literal};
use spg_sql::mysql_show::{MysqlShow, MysqlShowFilter, MysqlShown};
use spg_sql::namespace::bare_of;
use spg_storage::{Catalog, ColumnSchema, DataType, MysqlOrigin, Row, StorageError, Value};

use super::column_text::{self, Default};
use crate::eval::mysql_numbers::value_is_zero;
use crate::{Engine, EngineError, QueryResult};

type Listing = (Vec<ColumnSchema>, Vec<Row<'static>>);

impl Engine {
    pub(crate) fn exec_mysql_show(&self, s: &MysqlShow) -> Result<QueryResult, EngineError> {
        let (columns, rows) = match &s.what {
            MysqlShown::Columns(table) => self.mysql_columns_of(table, s.full)?,
            MysqlShown::Tables(database) => self.mysql_shown_tables(database.as_deref(), s)?,
            MysqlShown::Databases => {
                let columns = Self::mysql_show_database_columns(s);
                let rows = self.mysql_database_rows(s.filter.as_ref())?;
                return Ok(QueryResult::Rows { columns, rows });
            }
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
            MysqlShown::Triggers(db) => self.mysql_shown_triggers(db.as_deref())?,
            MysqlShown::CreateTrigger(name) => self.mysql_show_create_trigger(name)?,
        };
        let rows = match &s.filter {
            None => rows,
            Some(f) => self.shown_rows(&columns, rows, f, &s.what)?,
        };
        Ok(QueryResult::Rows { columns, rows })
    }

    fn mysql_database_rows(
        &self,
        filter: Option<&MysqlShowFilter>,
    ) -> Result<Vec<Row<'static>>, EngineError> {
        match filter {
            Some(MysqlShowFilter::Like(pattern)) => {
                let mut chars: Vec<_> = pattern.chars().collect();
                // MySQL treats the last unmatched escape as a literal backslash.
                if chars.iter().rev().take_while(|c| **c == '\\').count() % 2 != 0 {
                    chars.push('\\');
                }
                let mut rows = Vec::new();
                for name in self.listed_database_names() {
                    if crate::eval::like_match_str(&name, &chars, 0)? {
                        rows.push(Row::new(alloc::vec![Value::text(name)]));
                    }
                }
                Ok(rows)
            }
            Some(filter) => self.shown_rows(
                &[ColumnSchema::new("Database", DataType::Text, false)],
                self.database_listing(),
                filter,
                &MysqlShown::Databases,
            ),
            None => Ok(self.database_listing()),
        }
    }

    fn mysql_show_database_columns(show: &MysqlShow) -> Vec<ColumnSchema> {
        let label = match &show.filter {
            Some(MysqlShowFilter::Like(pattern)) => alloc::format!("Database ({pattern})"),
            _ => String::from("Database"),
        };
        alloc::vec![ColumnSchema::new(label, DataType::Text, false)]
    }

    pub(crate) fn describe_mysql_show(&self, show: &MysqlShow) -> Option<Vec<ColumnSchema>> {
        match &show.what {
            MysqlShown::Tables(db) => {
                Some(self.mysql_show_table_columns(db.as_deref(), show, true))
            }
            MysqlShown::Databases => Some(Self::mysql_show_database_columns(show)),
            _ => None,
        }
    }

    /// The rows LIKE or WHERE keeps.
    fn shown_rows(
        &self,
        columns: &[ColumnSchema],
        rows: Vec<Row<'static>>,
        filter: &MysqlShowFilter,
        what: &MysqlShown,
    ) -> Result<Vec<Row<'static>>, EngineError> {
        let triggers = matches!(what, MysqlShown::Triggers(_));
        let wanted = match filter {
            MysqlShowFilter::Where(e) => (**e).clone(),
            MysqlShowFilter::Like(p) => Expr::Like {
                expr: alloc::boxed::Box::new(Expr::Column(ColumnName::bare(
                    // SHOW TRIGGERS LIKE is over the table
                    columns[if triggers { 2 } else { 0 }].name.clone(),
                ))),
                pattern: alloc::boxed::Box::new(Expr::Literal(Literal::String(p.clone()))),
                negated: false,
                case_insensitive: !(triggers || matches!(what, MysqlShown::Tables(_))),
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

    pub(crate) fn mysql_show_table_columns(
        &self,
        database: Option<&str>,
        show: &MysqlShow,
        preparing: bool,
    ) -> Vec<ColumnSchema> {
        let active = self.mysql_schema_name();
        let db = database.unwrap_or(&active);
        let mut label = alloc::format!("Tables_in_{db}");
        if let Some(MysqlShowFilter::Like(pattern)) = &show.filter {
            label = alloc::format!("{label} ({pattern})");
        }
        // PREPARE and SHOW ... WHERE describe the dictionary query, while ordinary
        // execution uses its materialized result columns
        let dictionary = preparing || matches!(&show.filter, Some(MysqlShowFilter::Where(_)));
        let (schema, table, flags) = if dictionary {
            ("information_schema", "tbl", 0x5080)
        } else {
            ("", "tables", 0x1080)
        };
        let column = |name: String, ty, extra_flags: u16| {
            let mut col = ColumnSchema::new(name.clone(), ty, false);
            col.mysql_origin = Some(alloc::boxed::Box::new(MysqlOrigin {
                db: schema.into(),
                table: "TABLES".into(),
                org_table: table.into(),
                org_name: name,
                flags: flags | extra_flags,
                ..MysqlOrigin::default()
            }));
            col
        };
        let mut columns = alloc::vec![column(label, DataType::Varchar(64), 0)];
        if show.full {
            let extra_flags = if dictionary { 0x0108 } else { 0x0100 };
            columns.push(column("Table_type".into(), DataType::Char(11), extra_flags));
        }
        columns
    }

    fn mysql_shown_tables(
        &self,
        database: Option<&str>,
        show: &MysqlShow,
    ) -> Result<Listing, EngineError> {
        let active = self.mysql_schema_name();
        let db = database.unwrap_or(&active);
        let cat = self.active_catalog();
        let catalog_db = cat.created_databases().contains(db).then_some(db);
        if let Some(db) = database {
            let user = self.session_user();
            if !self.mysql_may_use_database(db) {
                return Err(EngineError::Unsupported(Self::mysql_database_denied(
                    user, db,
                )));
            }
            if db != active && !self.mysql_database_exists(db) && db != "spg" {
                return Err(Self::unknown_database(db));
            }
        }
        let columns = self.mysql_show_table_columns(database, show, false);
        let tables = cat
            .iter_tables()
            .map(|table| (&table.schema().name, "BASE TABLE"));
        let views = cat.views_all().keys().map(|key| (key, "VIEW"));
        let mut names: Vec<_> = tables
            .chain(views)
            .filter_map(|(key, kind)| {
                let name = bare_of(key);
                (spg_sql::namespace::database_of(key) == catalog_db
                    && !name.starts_with(Catalog::TEMP_NAME_MARKER)
                    && cat.listed_name(key).is_some()
                    && self.mysql_relation_privs(key).is_some_and(|held| held != 0))
                .then_some((name, kind))
            })
            .collect();
        names.sort_unstable_by_key(|&(name, _)| name);
        let rows = names
            .into_iter()
            .map(|(name, kind)| {
                let mut values = alloc::vec![Value::text(name)];
                if show.full {
                    values.push(Value::text(kind));
                }
                Row::new(values)
            })
            .collect();
        Ok((columns, rows))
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
        let temporary = bare_of(&t.schema().name).starts_with(Catalog::TEMP_NAME_MARKER);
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
                Value::text(if temporary {
                    column_text::temporary_extra(c)
                } else {
                    column_text::extra(c)
                }),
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
