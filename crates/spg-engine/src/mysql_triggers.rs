//! MySQL 9.7's triggers whose bodies set NEW's columns: `CREATE TRIGGER t
//! BEFORE INSERT ON x FOR EACH ROW SET NEW.c = …`, one SET or a `BEGIN …
//! END` of them, each assignment reading the row as the ones before it
//! left it. A trigger is named once in its database; it fires in the order
//! the triggers were made; `DROP TRIGGER name` and `SHOW CREATE TRIGGER
//! name` find it by name. The body is kept as written and read again
//! each time the trigger fires.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    CreateTriggerStatement, SelectItem, SelectStatement, Statement, TriggerEvent, TriggerTiming,
};
use spg_sql::mysql_trigger::{MysqlTriggerBody, MysqlTriggerSet};
use spg_storage::{ColumnSchema, FunctionDef, MysqlTrigger, Row, TriggerDef};

use crate::trigger_reads::TriggerReader;
use crate::{Engine, EngineError, QueryResult};

pub(crate) mod insert_row;
mod named;
mod refs;
mod session;
mod show;

use session::mode_of;

/// The language of the routine a MySQL trigger fires as; its body is the trigger's.
pub(crate) const LANGUAGE: &str = "mysql trigger";

fn refused(message: String) -> EngineError {
    EngineError::Unsupported(message)
}

/// Where the column `name` of NEW is.
fn assigned_at(cols: &[ColumnSchema], name: &str) -> Result<usize, EngineError> {
    cols.iter()
        .position(|c| c.name.eq_ignore_ascii_case(name))
        .ok_or_else(|| refused(alloc::format!("Unknown column '{name}' in 'NEW'")))
}

/// Whether `value`, which reads `reads`, is `NEW.name` itself.
fn is_own_value(value: &spg_sql::ast::Expr, reads: &[(String, String)], name: &str) -> bool {
    matches!(value, spg_sql::ast::Expr::Column(_))
        && matches!(reads, [(row, c)] if row == "NEW" && c.eq_ignore_ascii_case(name))
}

/// The routine `t` fires as, when it is a MySQL trigger.
pub(crate) fn function_of(t: &TriggerDef) -> Option<FunctionDef> {
    let m = t.mysql.as_ref()?;
    let definer = session::definer(m);
    Some(FunctionDef {
        name: t.name.clone(),
        args_repr: String::from("()"),
        returns: String::from("TRIGGER"),
        language: String::from(LANGUAGE),
        body: m.body.clone(),
        owner: definer.as_ref().map(|d| d.user.clone()),
        acl: None,
        volatility: spg_storage::FN_VOLATILE,
        strict: false,
        security_definer: false,
        leakproof: false,
        parallel: spg_storage::FN_PARALLEL_UNSAFE,
        cost: None,
        rows: None,
        arg_defaults: Vec::new(),
        config: session::settings(m, definer.as_ref()),
        older_release: false,
        body_form: None,
    })
}

/// The routine of each trigger in `matching`, in the order they fire: MySQL's
/// in the order they were made, then PostgreSQL's by name, as PG18 fires them.
pub(crate) fn fired<'a>(
    cat: &spg_storage::Catalog,
    mut matching: Vec<&'a TriggerDef>,
) -> Vec<(&'a TriggerDef, FunctionDef)> {
    matching.sort_by_key(|t| (t.mysql.is_none(), t.mysql.is_none().then_some(&t.name)));
    (matching.into_iter())
        .map(|t| (t, routine_of(cat, t)))
        .collect()
}

/// The routine `t` fires as: a MySQL trigger's own body, else the function
/// without arguments of the name it keeps, else one that says it is missing.
pub(crate) fn routine_of(cat: &spg_storage::Catalog, t: &TriggerDef) -> FunctionDef {
    function_of(t)
        .or_else(|| cat.trigger_function(&t.function).map(|(_, f)| f.clone()))
        .unwrap_or_else(|| missing(t))
}

/// The stand-in for a function `t` names that is not there: firing it fails.
fn missing(t: &TriggerDef) -> FunctionDef {
    let shown = spg_sql::namespace::display_key(&t.function).replace('\'', "''");
    FunctionDef {
        name: t.function.clone(),
        args_repr: String::from("()"),
        returns: String::from("trigger"),
        language: String::from("plpgsql"),
        body: alloc::format!(
            "BEGIN RAISE EXCEPTION 'function %() does not exist', '{shown}' \
             USING ERRCODE = '42883'; END"
        ),
        owner: None,
        acl: None,
        volatility: spg_storage::FN_VOLATILE,
        strict: false,
        security_definer: false,
        leakproof: false,
        parallel: spg_storage::FN_PARALLEL_UNSAFE,
        cost: None,
        rows: None,
        arg_defaults: Vec::new(),
        config: Vec::new(),
        older_release: false,
        body_form: None,
    }
}

/// The assignments of the MySQL trigger `fd`, read under the sql_mode it was made in.
fn assignments(fd: &FunctionDef) -> Result<Vec<MysqlTriggerSet>, EngineError> {
    let mode = mode_of(fd);
    let dialect = spg_sql::lexer::Dialect {
        backslash_escapes: !mode.contains("NO_BACKSLASH_ESCAPES"),
        double_quoted_identifiers: mode.contains("ANSI_QUOTES"),
        speaks_mysql: true,
        older_release: false,
    };
    spg_sql::parser::parse_mysql_trigger_body(&fd.body, dialect).map_err(|e| refused(e.message))
}

/// The columns of NEW the body of `fd` assigns; none of a PostgreSQL trigger.
pub(crate) fn assigned_columns(fd: &FunctionDef) -> Result<Vec<String>, EngineError> {
    if fd.language != LANGUAGE {
        return Ok(Vec::new());
    }
    Ok(assignments(fd)?.into_iter().map(|s| s.column).collect())
}

impl Engine {
    /// `CREATE TRIGGER`, MySQL's when it has a body.
    pub(crate) fn exec_create_any_trigger(
        &mut self,
        mut s: CreateTriggerStatement,
    ) -> Result<QueryResult, EngineError> {
        match s.mysql_body.take() {
            Some(body) => self.exec_create_mysql_trigger(s, body),
            None => self.exec_create_trigger(s),
        }
    }

    /// `DROP TRIGGER`, MySQL's when it names no table.
    pub(crate) fn exec_drop_any_trigger(
        &mut self,
        name: &str,
        table: &str,
        if_exists: bool,
    ) -> Result<QueryResult, EngineError> {
        if table.is_empty() {
            return self.exec_drop_mysql_trigger(name, if_exists);
        }
        self.exec_drop_trigger(name, table, if_exists)
    }

    fn exec_create_mysql_trigger(
        &mut self,
        s: CreateTriggerStatement,
        body: MysqlTriggerBody,
    ) -> Result<QueryResult, EngineError> {
        let table = self.trigger_target(&s.table)?;
        let event = match s.events.as_slice() {
            [TriggerEvent::Insert] => "INSERT",
            [TriggerEvent::Update] => "UPDATE",
            [TriggerEvent::Delete] => "DELETE",
            _ => return Err(refused("a MySQL trigger fires on one event".into())),
        };
        self.acl_require(&table, spg_storage::priv_bits::TRIGGER)?;
        let definer = self.trigger_definer(body.definer)?;
        let after = matches!(s.timing, TriggerTiming::After);
        let cat = self.active_catalog();
        if cat.view(&table).is_some() {
            let db = spg_sql::namespace::database_of(&table).filter(|d| !d.is_empty());
            let db = db.map_or_else(|| self.mysql_schema_name(), String::from);
            let bare = spg_sql::namespace::bare_of(&table);
            return Err(refused(alloc::format!("'{db}.{bare}' is not BASE TABLE")));
        }
        let Some(t) = cat.get(&table) else {
            return Err(EngineError::Storage(
                spg_storage::StorageError::TableNotFound { name: s.table },
            ));
        };
        refs::check(&body.sets, (after, event), &t.schema().columns)?;
        if self.mysql_trigger(&s.name).is_some() {
            return Err(refused("Trigger already exists".into()));
        }
        // what the session set, else what `@@name` answers
        let param = |name: &str| match (self.session_param(name), crate::mysql_vars::constant(name))
        {
            (Some(set), _) | (None, Some(crate::mysql_vars::VarValue::Text(set))) => {
                String::from(set)
            }
            _ => String::new(),
        };
        let mysql = MysqlTrigger {
            body: body.text,
            definer: alloc::format!("{definer}"),
            sql_mode: String::from(
                self.session_param("sql_mode")
                    .unwrap_or(crate::MYSQL_DEFAULT_SQL_MODE),
            ),
            character_set_client: param("character_set_client"),
            collation_connection: param("collation_connection"),
            created: crate::clock::stmt_start_micros().unwrap_or_default(),
        };
        let def = TriggerDef {
            name: s.name,
            table,
            timing: String::from(if after { "AFTER" } else { "BEFORE" }),
            events: alloc::vec![String::from(event)],
            for_each: String::from("ROW"),
            function: String::new(),
            update_columns: Vec::new(),
            enabled: b'O',
            when_condition: String::new(),
            old_table: String::new(),
            new_table: String::new(),
            mysql: Some(mysql),
        };
        (self.active_catalog_mut().create_trigger(def, false)).map_err(EngineError::Storage)?;
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: true,
        })
    }

    /// The row a BEFORE trigger of MySQL's leaves: each assignment of its
    /// body, in order, read against the row as the ones before left it and
    /// written as an assignment to the column is; an AFTER trigger's body
    /// sets nothing.
    pub(crate) fn fire_mysql_trigger(
        &self,
        (reader, table): (Option<&TriggerReader>, &str),
        fd: &FunctionDef,
        (new, old): (Option<Row<'static>>, Option<&Row<'static>>),
        cols: &[ColumnSchema],
    ) -> Result<Option<Row<'static>>, EngineError> {
        self.require_mysql_trigger_account(fd)?;
        let own;
        let reader = match reader.filter(|r| r.mysql_engine(fd).is_some()) {
            Some(r) => r,
            None => {
                own = self.reader_for(table, [fd]);
                (own.as_ref()).ok_or_else(|| refused("a trigger has no reader".into()))?
            }
        };
        reader
            .mysql_engine(fd)
            .expect("a reader was selected for fd")
            .authorize_mysql_trigger_activation(table)?;
        let Some(mut row) = new else {
            return Ok(None);
        };
        let mode = mode_of(fd);
        let _conditions = session::Conditions::enter(&mode);
        let non_strict = !mode.contains("STRICT_");
        // MySQL clears a trigger's warnings as it ends
        let mut bent = Vec::new();
        for set in assignments(fd)? {
            let at = assigned_at(cols, &set.column)?;
            let mut value = set.value;
            let reads = refs::row_refs(&value);
            let own = is_own_value(&value, &reads, &set.column);
            crate::triggers::substitute_new_old(&mut value, Some(&row), old, cols)?;
            let mut select = Statement::Select(SelectStatement {
                items: alloc::vec![SelectItem::Expr {
                    expr: value,
                    alias: None
                }],
                ..SelectStatement::default()
            });
            let mut v = reader.mysql_value(fd, (table, &set.column), &reads, &mut select)?;
            if !own {
                v = crate::mysql_store::given(v, &cols[at]);
            }
            let v = crate::dml::mysql_assign::assign(v, &cols[at], 1, non_strict, None, &mut bent)?;
            row.values[at] = crate::dml::mysql_assign::stored(v, &cols[at])?;
        }
        Ok(Some(row))
    }
}
