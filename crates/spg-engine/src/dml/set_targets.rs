//! The columns UPDATE, `ON CONFLICT DO UPDATE` and MERGE assign: a
//! generated column and a GENERATED ALWAYS identity take only DEFAULT, in
//! whichever row is updated or none, and `serial = DEFAULT` draws from the
//! column's sequence for each row. PostgreSQL 18.6 refuses a column
//! assigned twice; MySQL 9.7 lets the last assignment stand.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    CallSyntax, CteBody, Expr, IdentityKind, InsertStatement, Literal, MergeAction, MergeStatement,
    OnConflictAction, Statement, UpdateStatement,
};
use spg_storage::{ColumnSchema, Value};

use super::is_column_default_marker;
use crate::{Engine, EngineError};

/// One SET list, its table as written and the table's alias.
struct SetList<'a> {
    table: &'a str,
    qualified: bool,
    alias: Option<&'a str>,
    set: &'a mut Vec<(String, Expr)>,
}

type Lists<'a> = Vec<SetList<'a>>;

fn lists(stmt: &mut Statement) -> Lists<'_> {
    let mut out = Vec::new();
    match stmt {
        Statement::Update(u) => of_update(u, &mut out),
        Statement::Insert(i) => of_insert(i, &mut out),
        Statement::Merge(m) => of_merge(m, &mut out),
        Statement::Select(s) => of_ctes(&mut s.ctes, &mut out),
        Statement::Delete(d) => of_ctes(&mut d.ctes, &mut out),
        Statement::Explain(x) => return lists(&mut x.inner),
        Statement::Prepare { body, .. } => return lists(body),
        _ => {}
    }
    out
}

fn of_ctes<'a>(ctes: &'a mut [spg_sql::ast::Cte], out: &mut Lists<'a>) {
    for c in ctes {
        match &mut c.body {
            CteBody::Update(u) => of_update(u, out),
            CteBody::Insert(i) => of_insert(i, out),
            CteBody::Merge(m) => of_merge(m, out),
            CteBody::Select(_) | CteBody::Delete(_) => {}
        }
    }
}

fn of_update<'a>(u: &'a mut UpdateStatement, out: &mut Lists<'a>) {
    of_ctes(&mut u.ctes, out);
    out.push(SetList {
        table: &u.table,
        qualified: u.table_qualified,
        alias: u.alias.as_deref(),
        set: &mut u.assignments,
    });
}

fn of_insert<'a>(i: &'a mut InsertStatement, out: &mut Lists<'a>) {
    of_ctes(&mut i.ctes, out);
    if let Some(c) = &mut i.on_conflict
        && let OnConflictAction::Update { assignments, .. } = &mut c.action
    {
        out.push(SetList {
            table: &i.table,
            qualified: i.table_qualified,
            alias: i.alias.as_deref(),
            set: assignments,
        });
    }
}

fn of_merge<'a>(m: &'a mut MergeStatement, out: &mut Lists<'a>) {
    of_ctes(&mut m.ctes, out);
    for c in &mut m.clauses {
        if let MergeAction::Update { assignments } = &mut c.action {
            out.push(SetList {
                table: &m.target,
                qualified: false,
                alias: m.target_alias.as_deref(),
                set: assignments,
            });
        }
    }
}

fn mysql_refused(table: &str, col: &str) -> EngineError {
    let t = spg_sql::namespace::relname(table);
    EngineError::Unsupported(alloc::format!(
        "The value specified for generated column '{col}' in table '{t}' is not allowed."
    ))
}

/// An INSERT that gives the generated column `col` a value.
pub(super) fn insert_refused(table: &spg_storage::Table, col: &str, mysql: bool) -> EngineError {
    if mysql {
        return mysql_refused(&table.schema().name, col);
    }
    EngineError::Unsupported(alloc::format!(
        "cannot insert a non-DEFAULT value into column \"{col}\" \
         DETAIL: Column \"{col}\" is a generated column."
    ))
}

/// Refuse an assignment to `col` of anything but DEFAULT.
fn refuse(table: &str, col: &ColumnSchema, mysql: bool) -> Result<(), EngineError> {
    // a release before 9.2.0 took any value
    if crate::replay_mode::older_release() {
        return Ok(());
    }
    let name = &col.name;
    let always = match (&col.generated_stored_expr, col.identity) {
        (Some(_), _) if mysql => return Err(mysql_refused(table, name)),
        (Some(_), _) => "a generated column",
        // MySQL has no such column
        (None, Some(IdentityKind::Always)) => "an identity column defined as GENERATED ALWAYS",
        _ => return Ok(()),
    };
    Err(EngineError::Unsupported(alloc::format!(
        "column \"{name}\" can only be updated to DEFAULT \
         DETAIL: Column \"{name}\" is {always}."
    )))
}

/// Refuse what `set` may not assign of `cols`, the columns of `table`.
fn check(
    table: &str,
    cols: &[ColumnSchema],
    set: &mut [(String, Expr)],
    mysql: bool,
) -> Result<(), EngineError> {
    // PostgreSQL takes them in the order of the table's columns
    if !mysql {
        set.sort_by_key(|(name, _)| cols.iter().position(|c| c.name == *name));
    }
    let mut seen: Vec<&str> = Vec::new();
    for (name, e) in &*set {
        if !mysql && seen.contains(&name.as_str()) && !crate::replay_mode::older_release() {
            return Err(EngineError::Unsupported(alloc::format!(
                "multiple assignments to same column \"{name}\""
            )));
        }
        seen.push(name);
        let named =
            |c: &&ColumnSchema| c.name == *name || mysql && c.name.eq_ignore_ascii_case(name);
        if let Some(col) = cols.iter().find(named)
            && !is_column_default_marker(e)
        {
            refuse(table, col, mysql)?;
        }
    }
    Ok(())
}

impl Engine {
    /// Refuse the assignments `stmt` may not make to the tables it names,
    /// and make each `serial = DEFAULT` the draw it is. A view's columns
    /// are judged as its table's, once the statement is the table's.
    pub(crate) fn settle_set_targets(&self, stmt: &mut Statement) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        let mysql = self.sess().speaks_mysql;
        for SetList {
            table,
            qualified,
            alias,
            set,
        } in lists(stmt)
        {
            let Some(t) = cat.get_written(table, qualified) else {
                continue;
            };
            let cols = &t.schema().columns;
            if !mysql {
                crate::insert_fields::check_set(cat, t.schema(), (table, alias), set)?;
            }
            // a release before 9.2.0 looked an ON CONFLICT's or a MERGE's up
            // where a row took it, and an UPDATE's with the statement
            if !crate::replay_mode::older_release() {
                let names = set.iter().map(|(c, _)| c.as_str());
                self.require_target_columns(cat, table, qualified, names)?;
            }
            check(table, cols, set, mysql)?;
            if mysql {
                continue;
            }
            for (name, e) in set {
                let col = cols.iter().find(|c| c.auto_increment && c.name == *name);
                if let Some(col) = col.filter(|_| is_column_default_marker(e)) {
                    let key = &t.schema().name;
                    let seq = crate::auto_counter::column_counter_sequence(cat, key, col);
                    *e = Expr::FunctionCall {
                        syntax: CallSyntax::Written,
                        name: String::from("nextval"),
                        args: alloc::vec![Expr::Literal(Literal::String(seq))],
                    };
                }
            }
        }
        Ok(())
    }

    /// [`check`] over what a view's statement assigns of its table.
    pub(super) fn check_set_targets(
        &self,
        table: &str,
        set: &mut [(String, Expr)],
    ) -> Result<(), EngineError> {
        match self.active_catalog().get(table) {
            Some(t) => check(table, &t.schema().columns, set, self.sess().speaks_mysql),
            None => Ok(()),
        }
    }

    pub(super) fn check_conflict_targets(
        &self,
        s: &mut InsertStatement,
    ) -> Result<(), EngineError> {
        match s.on_conflict.as_mut().map(|c| &mut c.action) {
            Some(OnConflictAction::Update { assignments, .. }) => {
                self.check_set_targets(&s.table, assignments)
            }
            _ => Ok(()),
        }
    }

    pub(super) fn check_merge_targets(&self, s: &mut MergeStatement) -> Result<(), EngineError> {
        s.clauses.iter_mut().try_for_each(|c| match &mut c.action {
            MergeAction::Update { assignments } => self.check_set_targets(&s.target, assignments),
            _ => Ok(()),
        })
    }

    /// The value of `col = DEFAULT`: in MySQL 0 of an AUTO_INCREMENT
    /// column, and of one that has no default refused, or its type's zero
    /// with a warning where values are bent (`bend`).
    pub(super) fn assigned_default(
        &self,
        col: &ColumnSchema,
        sess: &crate::eval::DmlSession,
        bend: Option<&mut Vec<crate::MysqlWarning>>,
    ) -> Result<Value<'static>, EngineError> {
        if self.sess().speaks_mysql && col.auto_increment {
            return crate::coerce_value(Value::Int(0), col.ty, &col.name, 0);
        }
        let v = self.column_default_value(col, self.default_now_micros(), Some(sess))?;
        if self.sess().speaks_mysql
            && v.is_null()
            && !col.nullable
            && col.generated_stored_expr.is_none()
        {
            let message = alloc::format!("Field '{}' doesn't have a default value", col.name);
            let Some(warnings) = bend else {
                return Err(EngineError::Unsupported(message));
            };
            let (level, code) = ("Warning", 1364);
            warnings.push(crate::MysqlWarning {
                level,
                code,
                message,
            });
            let zero = crate::conversions::mysql_ignore_fit(v, col);
            return crate::coerce_value(zero, col.ty, &col.name, 0);
        }
        Ok(v)
    }
}
