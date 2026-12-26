//! The queries a trigger's body runs: a subquery, SELECT INTO, FOR … IN
//! SELECT, a call to a user function. A DML statement fires its row
//! triggers while it holds the target table, so they run on a snapshot of
//! the catalog taken before, in an engine of their own that carries the
//! session's settings and identity. Rows the same statement wrote before
//! the firing row are not in that snapshot, which PostgreSQL would show.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Statement;
use spg_storage::Value;

use crate::triggers::TriggerError;
use crate::{CancelToken, Engine, QueryResult};

/// An engine over the catalog as it stood when a statement began, and the
/// relation the statement writes, which that snapshot cannot show as it
/// is now.
pub(crate) struct TriggerReader {
    engine: Engine,
    /// MySQL triggers run in a session of their own each: the triggers'
    /// keys, and an engine for each key but the first, which is `engine`'s
    /// when no trigger of PostgreSQL's is among them.
    mysql: Vec<(SessionKey, Option<Engine>)>,
    target: String,
    /// whether the target may differ from what PostgreSQL would show, so
    /// a query of it is refused
    behind: bool,
    /// the trigger's transition tables, ahead of each query's own WITH
    ctes: Vec<spg_sql::ast::Cte>,
}

/// What tells the session of one MySQL trigger from another's: its settings and its definer.
type SessionKey = (Vec<String>, Option<String>);

fn session_key(fd: &spg_storage::FunctionDef) -> SessionKey {
    (fd.config.clone(), fd.owner.clone())
}

impl TriggerReader {
    /// The engine it reads through.
    pub(crate) fn engine(&self) -> &Engine {
        &self.engine
    }

    /// The engine in the session the MySQL trigger `fd` runs in.
    pub(crate) fn mysql_engine(&self, fd: &spg_storage::FunctionDef) -> Option<&Engine> {
        let key = session_key(fd);
        let (_, own) = self.mysql.iter().find(|(k, _)| *k == key)?;
        Some(own.as_ref().unwrap_or(&self.engine))
    }

    /// From here on the reader shows the target as the statement has left
    /// it, so a query of the target is answered: before the statement's
    /// first row, or after its last, or as each row is told to it.
    pub(crate) fn caught_up(mut self) -> Self {
        self.behind = false;
        self
    }

    /// The target may no longer be what PostgreSQL would show.
    pub(crate) fn fall_behind(&mut self) {
        self.behind = true;
    }

    /// The target, in each copy the reader has.
    fn copies(&mut self) -> impl Iterator<Item = &mut spg_storage::Table> {
        let own = self.mysql.iter_mut().filter_map(|(_, e)| e.as_mut());
        (core::iter::once(&mut self.engine).chain(own))
            .filter_map(|e| e.active_catalog_mut().get_by_key_mut(&self.target))
    }

    /// A row the statement has written to the target, as the next row's
    /// trigger sees it.
    pub(crate) fn saw_insert(&mut self, values: Vec<Value<'static>>) {
        for t in self.copies() {
            let _ = t.insert(spg_storage::Row::new(values.clone()));
        }
    }

    /// A row at `pos` the statement has changed to `values`.
    pub(crate) fn saw_update(&mut self, pos: usize, values: Vec<Value<'static>>) {
        for t in self.copies() {
            let _ = t.update_row(pos, values.clone());
        }
    }

    /// A row at `pos` the statement has deleted.
    pub(crate) fn saw_delete(&mut self, pos: usize) {
        for t in self.copies() {
            t.mark_rows_deleted(&[pos], spg_storage::row_header::XMIN_FROZEN);
        }
    }

    /// A reader over `cat` alone, for a function an index key calls while
    /// the table is borrowed for writing: no relation is refused, and the
    /// session is a fresh one.
    pub(crate) fn over(cat: &spg_storage::Catalog) -> TriggerReader {
        TriggerReader {
            engine: Engine::over(cat),
            mysql: Vec::new(),
            target: String::new(),
            behind: true,
            ctes: Vec::new(),
        }
    }
}

impl Engine {
    /// An engine over a copy of `cat`, in a fresh session.
    pub(crate) fn over(cat: &spg_storage::Catalog) -> Engine {
        let world = crate::world::World {
            catalog: cat.clone(),
            ..crate::world::World::default()
        };
        Engine {
            world: crate::world::WorldRef::Owned(world),
            ..Engine::default()
        }
    }
}

impl Engine {
    /// Whether a trigger's WHEN condition holds, its functions called
    /// through this engine.
    pub(crate) fn when_holds(
        &self,
        when: &str,
        new: Option<&spg_storage::Row<'static>>,
        old: Option<&spg_storage::Row<'static>>,
        columns: &[spg_storage::ColumnSchema],
    ) -> Result<bool, crate::EngineError> {
        crate::triggers::trigger_when_holds(when, new, old, columns, Some(self))
    }
}

impl Engine {
    /// A reader for triggers whose bodies query, call a user function or
    /// name a type the search path shadows, which only the catalog knows;
    /// `None` when none does, so a trigger that only sets NEW costs nothing.
    pub(crate) fn reader_for<'f>(
        &self,
        table: &str,
        defs: impl IntoIterator<Item = &'f spg_storage::FunctionDef>,
    ) -> Option<TriggerReader> {
        let target = (self.active_catalog().get_written(table, false))
            .map_or_else(|| String::from(table), |t| t.schema().name.clone());
        self.reader_at(&target, defs)
    }

    /// [`Self::reader_for`] the table keyed `key`.
    pub(crate) fn reader_at<'f>(
        &self,
        key: &str,
        defs: impl IntoIterator<Item = &'f spg_storage::FunctionDef>,
    ) -> Option<TriggerReader> {
        use spg_sql::lexer::Token;
        let cat = self.active_catalog();
        let types = self.parse_types();
        let shadowed =
            |t: &Token| matches!(t, Token::Ident(n) if types.iter().any(|(b, _)| b == n));
        let reads = |def: &spg_storage::FunctionDef| {
            if def.language == crate::mysql_triggers::LANGUAGE {
                return true;
            }
            let Ok(tokens) = spg_sql::lexer::tokenize_stored(&def.body) else {
                return true;
            };
            tokens
                .iter()
                .any(|t| matches!(t, Token::Select) || shadowed(t))
                || tokens.windows(2).any(|w| match w {
                    [Token::Ident(f), Token::LParen] => !cat.functions_on_path(f).is_empty(),
                    _ => false,
                })
                || spg_sql::parse_function_body(&def.body).map_or(true, |b| may_repeat_a_name(&b))
        };
        let defs: Vec<_> = defs.into_iter().collect();
        if !defs.iter().copied().any(reads) {
            return None;
        }
        let (theirs, plain): (Vec<_>, Vec<_>) =
            (defs.into_iter()).partition(|def| def.language == crate::mysql_triggers::LANGUAGE);
        let mut engine = self.trigger_reader();
        let mut mysql: Vec<(SessionKey, Option<Engine>)> = Vec::new();
        let mut users = None;
        for fd in theirs {
            let key = session_key(fd);
            if mysql.iter().any(|(k, _)| *k == key) {
                continue;
            }
            let users = users.get_or_insert_with(|| {
                let committed = &self.world.users;
                let visible = self.effective_users();
                if core::ptr::eq(committed.as_ref(), visible) {
                    committed.clone()
                } else {
                    alloc::sync::Arc::new(visible.clone())
                }
            });
            let own = if mysql.is_empty() && plain.is_empty() {
                engine = engine.in_mysql_trigger(fd, users.clone());
                None
            } else {
                Some(self.trigger_reader().in_mysql_trigger(fd, users.clone()))
            };
            mysql.push((key, own));
        }
        Some(TriggerReader {
            engine,
            mysql,
            target: String::from(key),
            behind: true,
            ctes: Vec::new(),
        })
    }

    /// A reader for `table`'s triggers whatever their bodies do: a WHEN
    /// condition calls functions too.
    pub(crate) fn reader_always(&self, table: &str) -> TriggerReader {
        let key = self.table_key(table).unwrap_or_else(|| String::from(table));
        self.reader_with(&key, Vec::new())
    }

    /// A reader for the table keyed `key` whose queries see the transition
    /// tables `ctes`.
    pub(crate) fn reader_with(&self, key: &str, ctes: Vec<spg_sql::ast::Cte>) -> TriggerReader {
        TriggerReader {
            engine: self.trigger_reader(),
            mysql: Vec::new(),
            target: String::from(key),
            behind: true,
            ctes,
        }
    }

    /// An engine over this one's catalog and session, for reading.
    pub(crate) fn trigger_reader(&self) -> Engine {
        let mut engine = Engine {
            world: crate::world::WorldRef::Owned(crate::world::World {
                catalog: self.active_catalog().clone(),
                statistics: self.world.statistics.clone(),
                users: self.world.users.clone(),
                ..crate::world::World::default()
            }),
            clock: self.clock,
            ..Engine::default()
        };
        engine.serve_as(self);
        let mine = self.sess();
        let theirs = &mut engine.session0;
        theirs.session_params = mine.session_params.clone();
        theirs.user_vars = mine.user_vars.clone();
        theirs.row_count = mine.row_count;
        let id = mine
            .last_insert_id
            .load(core::sync::atomic::Ordering::Relaxed);
        theirs.last_insert_id = id.into();
        (theirs.names, theirs.path_role) = (mine.names.clone(), mine.path_role.clone());
        theirs.type_path = mine.type_path.copy();
        theirs.speaks_mysql = mine.speaks_mysql;
        theirs.backslash_escapes = mine.backslash_escapes;
        theirs.render_style = mine.render_style;
        theirs.temp_tables = mine.temp_tables.clone();
        theirs.temp_views = mine.temp_views.clone();
        theirs.temp_sequences = mine.temp_sequences.clone();
        engine
    }
}

/// Whether a write `block` puts off may give a FROM name twice with no
/// SELECT written in the body: UPDATE … FROM, DELETE … USING, MERGE, a
/// WITH, or dynamic SQL. Such a write is checked through the reader as
/// the body reaches it.
fn may_repeat_a_name(block: &spg_sql::ast::PlPgSqlBlock) -> bool {
    use spg_sql::ast::PlPgSqlStmtKind as K;
    let joins = |s: &Statement| match s {
        Statement::Update(u) => u.from_sources.is_some() || !u.ctes.is_empty(),
        Statement::Delete(d) => d.using.is_some() || !d.ctes.is_empty(),
        Statement::Insert(i) => !i.ctes.is_empty(),
        Statement::Merge(_) => true,
        _ => false,
    };
    crate::writing_calls::block_any(block, &|k| match k {
        K::EmbeddedSql(s) | K::DmlInto { stmt: s, .. } => joins(s),
        K::ExecuteDynamic { .. } | K::ForExecute { .. } | K::ReturnQueryExecute { .. } => true,
        _ => false,
    })
}

impl TriggerReader {
    /// Whether `stmt` may read the relation the statement writes: by name,
    /// through a view, or in the body of a function it calls. The snapshot
    /// would answer it as the relation stood before, so it is refused.
    fn reads_target(&self, stmt: &Statement) -> bool {
        use spg_sql::lexer::Token;
        let cat = self.engine.active_catalog();
        let bare = spg_sql::namespace::bare_of(&self.target);
        let names = |text: &str| spg_sql::lexer::tokenize_stored(text).unwrap_or_default();
        let tokens = names(&alloc::format!("{stmt}"));
        let relation = |n: &str| {
            cat.view(n).is_some()
                || cat
                    .get_written(n, false)
                    .is_some_and(|t| t.schema().name == self.target)
        };
        let calls_reader = |f: &str| {
            cat.functions_on_path(f).iter().any(|d| {
                names(&d.body)
                    .iter()
                    .any(|t| matches!(t, Token::Ident(n) if n.eq_ignore_ascii_case(bare)))
            })
        };
        tokens.windows(2).any(|w| match w {
            [Token::Ident(f), Token::LParen] => calls_reader(f),
            [Token::Ident(n), _] => relation(n),
            _ => false,
        }) || matches!(tokens.last(), Some(Token::Ident(n)) if relation(n))
    }

    fn rows(&self, function: &str, stmt: &Statement) -> Result<QueryResult, TriggerError> {
        self.rows_in(&self.engine, function, stmt)
    }

    fn rows_in(
        &self,
        engine: &Engine,
        function: &str,
        stmt: &Statement,
    ) -> Result<QueryResult, TriggerError> {
        let Statement::Select(s) = stmt else {
            return Err(TriggerError::EvalFailed {
                function: function.into(),
                cause: crate::eval::EvalError::TypeMismatch {
                    detail: "a trigger's query must be a SELECT".into(),
                },
            });
        };
        let with_ctes;
        let s = if self.ctes.is_empty() {
            s
        } else {
            let mut own = s.clone();
            crate::transition_tables::with_ctes_in(&mut own, &self.ctes);
            with_ctes = own;
            &with_ctes
        };
        // with the transition tables in scope, as the body names them
        (engine.refuse_duplicate_names_in_query(s))
            .map_err(|e| crate::plpgsql::errors::sql_error(function, &e))?;
        if self.behind && self.reads_target(stmt) {
            return Err(TriggerError::Sql {
                function: function.into(),
                sqlstate: alloc::borrow::Cow::Borrowed("0A000"),
                message: alloc::format!(
                    "a trigger's query of \"{}\", which its statement writes, is not supported",
                    spg_sql::namespace::display_key(&self.target)
                ),
            });
        }
        (engine.exec_select_cancel(s, CancelToken::none()))
            .map_err(|e| crate::plpgsql::errors::sql_error(function, &e))
    }

    /// `stmt`, a write the body puts off, refused as it is reached when it
    /// gives a FROM name twice, so the body's EXCEPTION clause can catch it.
    pub(crate) fn refuse_duplicate_names(
        &self,
        function: &str,
        stmt: &Statement,
    ) -> Result<(), TriggerError> {
        // with the transition tables in scope, as the write runs with them
        let with_ctes;
        let stmt = if self.ctes.is_empty() {
            stmt
        } else {
            let mut own = stmt.clone();
            crate::transition_tables::with_ctes(&mut own, &self.ctes);
            with_ctes = own;
            &with_ctes
        };
        (self.engine.refuse_duplicate_names_in_body(stmt))
            .map_err(|e| crate::plpgsql::errors::sql_error(function, &e))
    }

    /// The first variable `stmt` names where a column it can see has the
    /// name, as of the snapshot.
    pub(crate) fn conflicts(
        &self,
        stmt: &Statement,
        is_var: &crate::plpgsql::conflicts::IsVariable<'_>,
    ) -> Option<String> {
        self.engine.variable_conflict(stmt, is_var)
    }

    /// The first value of `stmt`'s first row, NULL for none.
    pub(crate) fn select_into(
        &self,
        function: &str,
        stmt: &Statement,
    ) -> Result<Value<'static>, TriggerError> {
        self.value_in(&self.engine, function, stmt)
    }

    /// [`Self::select_into`], through `engine`.
    pub(crate) fn value_in(
        &self,
        engine: &Engine,
        function: &str,
        stmt: &Statement,
    ) -> Result<Value<'static>, TriggerError> {
        Ok(match self.rows_in(engine, function, stmt)? {
            QueryResult::Rows { rows, .. } => rows
                .into_iter()
                .next()
                .and_then(|r| r.values.into_iter().next())
                .unwrap_or(Value::Null),
            QueryResult::CommandOk { .. } => Value::Null,
        })
    }

    /// `stmt`'s column names and rows.
    pub(crate) fn for_query(
        &self,
        function: &str,
        stmt: &Statement,
    ) -> Result<(Vec<String>, Vec<Vec<Value<'static>>>), TriggerError> {
        Ok(match self.rows(function, stmt)? {
            QueryResult::Rows { columns, rows } => (
                columns.into_iter().map(|c| c.name).collect(),
                rows.into_iter().map(|r| r.values).collect(),
            ),
            QueryResult::CommandOk { .. } => (Vec::new(), Vec::new()),
        })
    }
}

#[cfg(test)]
mod tests {
    /// Whether a trigger on `t` whose function has `body` gets a reader.
    fn gets_a_reader(body: &str) -> bool {
        let mut e = crate::Engine::new();
        e.execute("CREATE TABLE t (a int, ts timestamptz)").unwrap();
        e.execute("CREATE TABLE log (x int)").unwrap();
        let def =
            alloc::format!("CREATE FUNCTION f() RETURNS trigger LANGUAGE plpgsql AS $$ {body} $$");
        e.execute(&def).unwrap();
        let defs = e.active_catalog().functions_on_path("f");
        e.reader_for("t", defs).is_some()
    }

    /// A FROM inside an expression is no FROM list, so a body that only
    /// sets NEW costs no reader.
    #[test]
    fn a_from_inside_an_expression_gets_no_reader() {
        for body in [
            "begin if new.a is distinct from old.a then new.ts := now(); end if; return new; end",
            "begin new.a := extract(epoch from now())::int; return new; end",
            "begin new.a := length(substring('xyz' from 2)); return new; end",
            "begin new.a := length(trim(both from ' x ')); return new; end",
            "begin delete from log where x = 1; return new; end",
            "begin update log set x = 0 where x = 1; return new; end",
            "begin raise exception using message = 'm'; end",
        ] {
            assert!(!gets_a_reader(body), "{body}");
        }
    }

    /// A write that may give a FROM name twice gets one, to be checked as
    /// the body reaches it.
    #[test]
    fn a_write_that_may_repeat_a_name_gets_a_reader() {
        for body in [
            "begin update log set x = 0 from t, t; return new; end",
            "begin delete from log using t, t; return new; end",
            "begin merge into log using t on true when matched then delete; return new; end",
            "begin execute 'insert into log values (1)'; return new; end",
            "begin insert into log select 1 from t; return new; end",
        ] {
            assert!(gets_a_reader(body), "{body}");
        }
    }
}
