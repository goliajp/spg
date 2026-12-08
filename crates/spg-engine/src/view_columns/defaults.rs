//! A view's column defaults, as on PostgreSQL 18.6: `ALTER {VIEW | TABLE} v
//! ALTER COLUMN c SET DEFAULT e` stores one, and an INSERT or UPDATE
//! through the view takes it where the statement leaves the column out or
//! writes DEFAULT, before the statement is redirected to the view's table,
//! an INSTEAD OF trigger or a rule. A column without one takes the table's
//! default on INSERT, and NULL on `UPDATE … SET c = DEFAULT`.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    AlterObjectKind, AlterTableStatement, AlterTableTarget as T, Expr, InsertStatement, Literal,
    MergeAction, MergeStatement, OnConflictAction, Statement,
};
use spg_storage::ColumnSchema;

use crate::expr_names::Place;
use crate::{Engine, EngineError, QueryResult};

/// The columns of view `key` as a query over it sees them: nullable, with
/// the view's own defaults.
pub(crate) fn settle_view_columns(
    cat: &spg_storage::Catalog,
    key: &str,
    cols: &mut [ColumnSchema],
) {
    let oid = cat.oid_of(spg_storage::OidClass::View, key);
    let defaults = oid.map_or(&[][..], |o| cat.view_defaults_of(o));
    for (at, c) in cols.iter_mut().enumerate() {
        // nullable even over a NOT NULL column: the rows are a query result
        c.nullable = true;
        c.default_text = defaults
            .iter()
            .find(|(p, _)| usize::from(*p) == at)
            .and_then(|(_, text)| spg_sql::parser::parse_expression(text).ok())
            .and_then(|e| crate::default_text::deparse_default(&e, c.ty));
    }
}

/// How PostgreSQL names an `ALTER TABLE` subcommand a view cannot take.
pub(crate) fn refused_on_views(t: &T) -> Option<&'static str> {
    Some(match t {
        T::AddColumn { .. } => "ADD COLUMN",
        T::DropColumn { .. } => "DROP COLUMN",
        T::AddTableConstraint { .. } | T::AddForeignKey(_) => "ADD CONSTRAINT",
        T::AlterColumnType { .. } => "ALTER COLUMN ... SET DATA TYPE",
        T::AlterColumnSetNotNull { .. } => "ALTER COLUMN ... SET NOT NULL",
        T::AlterColumnDropNotNull { .. } => "ALTER COLUMN ... DROP NOT NULL",
        T::AlterColumnSetStatistics { .. } => "ALTER COLUMN ... SET STATISTICS",
        T::AlterColumnSetStorage { .. } => "ALTER COLUMN ... SET STORAGE",
        T::AlterColumnSetCompression { .. } => "ALTER COLUMN ... SET COMPRESSION",
        _ => return None,
    })
}

fn says_default(e: &Expr) -> bool {
    matches!(e, Expr::FunctionCall { name, args, .. } if name == "__column_default" && args.is_empty())
}

impl Engine {
    /// `ALTER {VIEW | TABLE} v ALTER COLUMN … {SET | DROP} DEFAULT`, when
    /// `v` is a view; `None` for anything else.
    pub(crate) fn alter_view_defaults(
        &mut self,
        s: &AlterTableStatement,
    ) -> Result<Option<QueryResult>, EngineError> {
        let sets_default = |t: &T| {
            matches!(
                t,
                T::AlterColumnSetDefault { .. } | T::AlterColumnDropDefault { .. }
            )
        };
        let Some(key) = self.view_key_named(&s.name) else {
            return Ok(None);
        };
        let Some(oid) = self.view_oid(&key) else {
            return Ok(None);
        };
        if let Some(action) = s.targets.iter().find_map(refused_on_views) {
            self.require_alter_owner(AlterObjectKind::View, &s.name, None)?;
            return Err(EngineError::Hinted {
                hint: String::from("DETAIL:  This operation is not supported for views."),
                inner: alloc::boxed::Box::new(EngineError::Raised {
                    sqlstate: "42809".into(),
                    message: format!(
                        "ALTER action {action} cannot be performed on relation \"{}\"",
                        spg_sql::namespace::bare_of(&key)
                    ),
                }),
            });
        }
        if s.targets.is_empty() || !s.targets.iter().all(sets_default) {
            return Ok(None);
        }
        self.require_alter_owner(AlterObjectKind::View, &s.name, None)?;
        let cols = crate::describe::describe_view_key_columns(self.active_catalog(), &key);
        for t in &s.targets {
            let (column, expr) = match t {
                T::AlterColumnSetDefault {
                    column,
                    default_expr,
                    ..
                } => (column, Some(default_expr.clone())),
                T::AlterColumnDropDefault { column } => (column, None),
                _ => unreachable!("only defaults reach here"),
            };
            let Some(at) = cols.iter().position(|c| c.name == *column) else {
                return Err(EngineError::Unsupported(format!(
                    "column \"{column}\" of relation \"{}\" does not exist",
                    spg_sql::namespace::bare_of(&key)
                )));
            };
            let text = match expr {
                Some(mut e) => {
                    self.check_expr_names(&e, &cols, Place::Default)?;
                    let written = self.fit_altered_default(&cols[at], &mut e)?;
                    Some(format!("{written}"))
                }
                None => None,
            };
            let at = u16::try_from(at).expect("≤ 65k view columns");
            self.active_catalog_mut().set_view_default(oid, at, text);
        }
        Ok(Some(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: true,
        }))
    }

    /// An INSERT or UPDATE through a view, with the view's defaults written
    /// in where it leaves a column out or says DEFAULT.
    pub(crate) fn with_view_defaults(&self, stmt: &mut Statement) -> Result<(), EngineError> {
        match stmt {
            Statement::Insert(s) => {
                if let Some(OnConflictAction::Update { assignments, .. }) =
                    s.on_conflict.as_mut().map(|c| &mut c.action)
                {
                    self.set_view_defaults(&s.table, s.table_qualified, assignments);
                }
                self.insert_view_defaults(s)
            }
            Statement::Update(s) => {
                self.set_view_defaults(&s.table, s.table_qualified, &mut s.assignments);
                Ok(())
            }
            Statement::Merge(s) => {
                self.merge_view_defaults(s);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn merge_view_defaults(&self, s: &mut MergeStatement) {
        let Some(cols) = self.view_defaults_named(&s.target, false) else {
            return;
        };
        for c in &mut s.clauses {
            match &mut c.action {
                MergeAction::Update { assignments } => {
                    self.set_view_defaults(&s.target, false, assignments);
                }
                MergeAction::Insert {
                    columns, values, ..
                } => {
                    if columns.is_empty() {
                        let given = cols.iter().take(values.len());
                        *columns = given.map(|(n, _)| n.clone()).collect();
                    }
                    for (name, d) in cols.iter().filter_map(|(n, d)| Some((n, d.as_ref()?))) {
                        match columns.iter().position(|c| c == name) {
                            Some(i) if says_default(&values[i]) => values[i] = d.clone(),
                            Some(_) => {}
                            None => {
                                columns.push(name.clone());
                                values.push(d.clone());
                            }
                        }
                    }
                }
                MergeAction::Delete | MergeAction::DoNothing => {}
            }
        }
    }

    /// The columns of the view `name` reaches, each with its default.
    fn view_defaults_named(
        &self,
        name: &str,
        qualified: bool,
    ) -> Option<Vec<(String, Option<Expr>)>> {
        let key = self
            .active_catalog()
            .view_written(name, qualified)?
            .name
            .clone();
        let oid = self.view_oid(&key)?;
        let defaults = self.active_catalog().view_defaults_of(oid);
        let names = self.view_column_names(&key);
        let default_at = |at: usize| {
            let (_, text) = defaults.iter().find(|(p, _)| usize::from(*p) == at)?;
            spg_sql::parser::parse_expression(text).ok()
        };
        Some(
            names
                .into_iter()
                .enumerate()
                .map(|(at, n)| (n, default_at(at)))
                .collect(),
        )
    }

    fn insert_view_defaults(&self, s: &mut InsertStatement) -> Result<(), EngineError> {
        let Some(cols) = self.view_defaults_named(&s.table, s.table_qualified) else {
            return Ok(());
        };
        if cols.iter().all(|(_, d)| d.is_none()) {
            return Ok(());
        }
        let width = s.rows.iter().map(Vec::len).max().unwrap_or(0);
        let mut listed: Vec<String> = match (&s.columns, &s.select_source) {
            (Some(c), _) => c.clone(),
            // a SELECT's width is not known before it runs
            (None, Some(_)) => return Ok(()),
            (None, None) => cols.iter().take(width).map(|(n, _)| n.clone()).collect(),
        };
        let default_of = |name: &str| {
            cols.iter()
                .find(|(n, _)| n == name)
                .and_then(|(_, d)| d.clone())
        };
        for row in &mut s.rows {
            for (cell, name) in row.iter_mut().zip(&listed) {
                if says_default(cell)
                    && let Some(d) = default_of(name)
                {
                    *cell = d;
                }
            }
        }
        let missing: Vec<(String, Expr)> = cols
            .iter()
            .filter(|(n, _)| !listed.contains(n))
            .filter_map(|(n, d)| Some((n.clone(), d.clone()?)))
            .collect();
        if missing.is_empty() {
            return Ok(());
        }
        for row in &mut s.rows {
            row.extend(missing.iter().map(|(_, d)| d.clone()));
        }
        if let Some(sel) = &mut s.select_source {
            let extra: Vec<String> = missing.iter().map(|(_, d)| format!("{d}")).collect();
            let sql = format!(
                "SELECT *, {} FROM ({sel}) AS view_defaults",
                extra.join(", ")
            );
            match spg_sql::parser::parse_stored_statement(&sql)? {
                Statement::Select(wrapped) => **sel = wrapped,
                _ => unreachable!("a SELECT parses as one"),
            }
        }
        listed.extend(missing.into_iter().map(|(n, _)| n));
        s.columns = Some(listed);
        Ok(())
    }

    fn set_view_defaults(&self, view: &str, qualified: bool, set: &mut [(String, Expr)]) {
        let Some(cols) = self.view_defaults_named(view, qualified) else {
            return;
        };
        for (column, e) in set {
            if says_default(e)
                && let Some((_, d)) = cols.iter().find(|(n, _)| n == column)
            {
                *e = d.clone().unwrap_or(Expr::Literal(Literal::Null));
            }
        }
    }
}
