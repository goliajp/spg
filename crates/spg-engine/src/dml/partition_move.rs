//! An UPDATE of a partitioned table's key: each row moves to the partition
//! its new key belongs to.
//!
//! The victims are taken with `DELETE … RETURNING` (one statement, so the
//! pre-image and the removal cannot disagree), SET is evaluated against the
//! pre-image, and the post-images go back through the parent's routing,
//! which places each row or refuses it. If that insert fails, the
//! pre-images go back into the partition they came from first.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    ColumnName, DeleteStatement, Expr, InsertStatement, Overriding, SelectItem, SrcToken,
    UpdateStatement,
};
use spg_storage::{ColumnSchema, Row, Value};

use super::implicit_null::NullRule;
use super::returning::{Images, Version};
use super::row_warnings::RowWarnings;
use super::source_rows::SourceRows;
use super::update_set::{self, SetItems};
use crate::{CancelToken, Engine, EngineError, QueryResult};

/// The rows one partition gave up: their columns, and each with the source
/// row it joined after its own columns.
struct Taken {
    child: String,
    columns: Vec<ColumnSchema>,
    rows: Vec<Row<'static>>,
}

/// An INSERT into the table keyed `table`.
fn insert(table: String, columns: Vec<String>, rows: Vec<Vec<Expr>>) -> InsertStatement {
    InsertStatement {
        table_qualified: true,
        ctes: Vec::new(),
        table,
        alias: None,
        columns: Some(columns),
        rows,
        select_source: None,
        on_conflict: None,
        returning: None,
        overriding: Overriding::None,
        mysql_ignore: false,
    }
}

/// The rows before and after SET, as the parent has them, and the source
/// columns each was read with.
struct Moved(
    Vec<Vec<Value<'static>>>,
    Vec<Vec<Value<'static>>>,
    Vec<(Vec<ColumnSchema>, Vec<Value<'static>>)>,
);

fn literals(row: &[Value<'static>]) -> Result<Vec<Expr>, EngineError> {
    row.iter()
        .map(|v| crate::substitute::value_to_literal_expr_permissive(v.clone()))
        .collect()
}

impl Engine {
    pub(super) fn exec_partition_key_update(
        &mut self,
        stmt: &UpdateStatement,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        let parent = self.target_key(&stmt.table, stmt.table_qualified);
        let parent_cols = crate::partition::keyed(self.active_catalog(), &parent)
            .map(|t| t.schema().columns.clone())
            .unwrap_or_default();
        let resolved = self.resolve_update_from_leaves(stmt, &parent_cols)?;
        let stmt = resolved.as_ref().unwrap_or(stmt);
        let alias = (stmt.alias.clone())
            .unwrap_or_else(|| String::from(spg_sql::namespace::bare_of(&parent)));
        let mut sources = SourceRows::of(
            stmt.from_sources.as_deref(),
            &stmt.assignments,
            stmt.returning.as_ref(),
        );
        let mut taken = Vec::new();
        for child in crate::partition::children_of_parent(self.active_catalog(), &parent) {
            taken.extend(self.take_victims(stmt, &alias, child, sources.as_ref(), cancel)?);
        }
        let width = parent_cols.len();
        let set: Vec<&Expr> = match &sources {
            Some(s) => s.set.iter().collect(),
            None => stmt.assignments.iter().map(|(_, e)| e).collect(),
        };
        let mut bent = RowWarnings::default();
        let moved = self.moved_rows(
            (stmt, &set),
            (&parent, &parent_cols, &alias),
            &taken,
            cancel,
            &mut bent,
        );
        let (computed, (pre, mut post, read)) = match moved {
            Ok(Moved(pre, post, read)) => {
                (self.sess_mut().mysql_stmt_warnings).extend(bent.all());
                let rows = (post.iter().map(|r| literals(r))).collect::<Result<Vec<_>, _>>();
                (rows, (pre, post, read))
            }
            Err(e) => (Err(e), Default::default()),
        };
        // A system column is the new version's, which only the reinsert
        // that writes it can answer, in the partition it lands in.
        let sys_returning = stmt.returning.as_ref().filter(|r| {
            r.iter().any(|i| {
                matches!(i, SelectItem::Expr { expr, .. } if crate::select::expr_references_ctid(expr))
            })
        });
        let names = |cols: &[ColumnSchema]| cols.iter().map(|c| c.name.clone()).collect::<Vec<_>>();
        let outcome = match computed {
            Ok(rows) if !rows.is_empty() => {
                let mut back = insert(parent.clone(), names(&parent_cols), rows);
                back.alias = sys_returning.map(|_| alias.clone());
                back.returning = sys_returning.cloned();
                match sources.as_ref().filter(|_| sys_returning.is_some()) {
                    Some(src) => self.insert_each(&back, src, &read),
                    None => self.exec_insert(back),
                }
                .map(Some)
            }
            other => other.map(|_| None),
        };
        match outcome {
            Ok(Some(rows @ QueryResult::Rows { .. })) => return Ok(rows),
            Ok(_) => {}
            Err(e) => {
                for t in taken {
                    let rows = (t.rows.iter())
                        .map(|r| literals(&r.values[..width]))
                        .collect::<Result<Vec<_>, _>>()?;
                    let _ = self.exec_insert(insert(t.child, names(&t.columns[..width]), rows));
                }
                return Err(e);
            }
        }
        let Some(items) = &stmt.returning else {
            let changed = pre.iter().zip(&post).filter(|(old, new)| old != new);
            let affected = if self.follows_mysql() {
                self.mysql_note_update(pre.len(), changed.count())
            } else {
                pre.len()
            };
            return Ok(QueryResult::CommandOk {
                affected,
                modified_catalog: false,
            });
        };
        if let Some(src) = &mut sources {
            for (n, (cols, values)) in read.into_iter().enumerate() {
                src.columns = cols;
                src.rows.insert(n, values);
            }
        }
        for row in &mut post {
            for (k, (v, c)) in row.iter_mut().zip(&parent_cols).enumerate() {
                let taken = core::mem::replace(v, Value::Null);
                *v = crate::eval::cast::interval::coerce_for_column(taken, c, k)?;
            }
        }
        let n = post.len();
        let images = Images {
            old: Some(pre),
            new: Some(post.clone()),
            xmax: alloc::vec![0; n],
            versions: (0..n).map(Version::unread).collect(),
            old_versions: (0..n).map(|i| Some((Version::unread(i), 0))).collect(),
            sources,
        };
        let parent = crate::bind_names::exact_name(self.active_catalog(), &parent);
        self.build_returning(&parent, stmt.alias.as_deref(), items, post, images)
    }

    fn follows_mysql(&self) -> bool {
        self.sess().speaks_mysql && !crate::replay_mode::older_release()
    }

    /// The rows of `taken` before and after SET.
    fn moved_rows(
        &self,
        (stmt, set): (&UpdateStatement, &[&Expr]),
        (parent, parent_cols, alias): (&str, &[ColumnSchema], &str),
        taken: &[Taken],
        cancel: CancelToken<'_>,
        bent: &mut RowWarnings,
    ) -> Result<Moved, EngineError> {
        let width = parent_cols.len();
        let (mut pre, mut post) = (Vec::new(), Vec::new());
        let mut read = Vec::new();
        let (mysql, sess) = (self.follows_mysql(), self.dml_session());
        for t in taken {
            let ctx = self.ev_ctx(&t.columns, Some(alias));
            let mut memo = crate::memoize::MemoizeCache::default();
            // the parent's columns, where the partition keeps them
            let at: Vec<Option<usize>> = (parent_cols.iter())
                .map(|p| t.columns[..width].iter().position(|c| c.name == p.name))
                .collect();
            let own = &t.columns[..width];
            let targets: Vec<(usize, &Expr)> = (stmt.assignments.iter().zip(set))
                .filter_map(|((name, _), e)| {
                    let at = own.iter().position(|c| c.name.eq_ignore_ascii_case(name));
                    at.map(|i| (i, *e))
                })
                .collect();
            let non_strict = !self.sess().mysql_strict;
            let items = mysql.then(|| SetItems {
                cols: &t.columns,
                targets: &targets,
                auto: update_set::auto_columns(own, &targets),
                now: self.default_now_micros(),
                sess: &sess,
                mysql,
                non_strict,
                in_order: stmt.from_sources.is_none(),
                nulls: Some(NullRule {
                    table: parent,
                    strict: !non_strict,
                }),
                hold_nulls: false,
            });
            for row in &t.rows {
                let old: Vec<Value<'static>> = (at.iter())
                    .map(|i| i.map_or(Value::Null, |i| row.values[i].clone()))
                    .collect();
                let mut new = old.clone();
                if let Some(items) = &items {
                    let (n, at_end) = (pre.len(), (&ctx, cancel));
                    let set = self.set_row(items, (n, n + 1, width), row, None, at_end, bent)?;
                    new = (at.iter())
                        .map(|i| i.map_or(Value::Null, |i| set[i].clone()))
                        .collect();
                }
                let each = stmt.assignments.iter().zip(set).filter(|_| !mysql);
                for ((name, _), expr) in each {
                    let Some(k) =
                        (parent_cols.iter()).position(|c| c.name.eq_ignore_ascii_case(name))
                    else {
                        continue;
                    };
                    new[k] =
                        self.eval_expr_with_correlated(expr, row, &ctx, cancel, Some(&mut memo))?;
                }
                pre.push(old);
                post.push(new);
                read.push((t.columns[width..].to_vec(), row.values[width..].to_vec()));
            }
        }
        Ok(Moved(pre, post, read))
    }

    /// Insert the rows of `all` one by one, RETURNING reading each one's
    /// own source row.
    fn insert_each(
        &mut self,
        all: &InsertStatement,
        src: &SourceRows,
        read: &[(Vec<ColumnSchema>, Vec<Value<'static>>)],
    ) -> Result<QueryResult, EngineError> {
        let mut out: Option<(Vec<ColumnSchema>, Vec<Row<'static>>)> = None;
        for (row, (cols, values)) in all.rows.iter().zip(read) {
            let mut one = all.clone();
            one.rows = alloc::vec![row.clone()];
            one.returning = Some(src.returning_of(cols, values)?);
            if let QueryResult::Rows { columns, rows } = self.exec_insert(one)? {
                out.get_or_insert((columns, Vec::new())).1.extend(rows);
            }
        }
        let (columns, rows) = out.unwrap_or_default();
        Ok(QueryResult::Rows { columns, rows })
    }

    /// Delete the rows of `child` the UPDATE matches, and what they were.
    fn take_victims(
        &mut self,
        stmt: &UpdateStatement,
        alias: &str,
        child: String,
        sources: Option<&SourceRows>,
        cancel: CancelToken<'_>,
    ) -> Result<Option<Taken>, EngineError> {
        let cols = (self.active_catalog().get_by_key(&child))
            .map(|t| t.schema().columns.clone())
            .unwrap_or_default();
        let own = cols.iter().map(|c| SelectItem::Expr {
            expr: Expr::Column(ColumnName {
                token: SrcToken::NONE,
                qualifier: Some(alias.into()),
                name: c.name.clone(),
            }),
            alias: Some(c.name.clone()),
        });
        let read = sources.iter().flat_map(|s| s.reads());
        let del = DeleteStatement {
            table_qualified: true,
            ctes: Vec::new(),
            table: child.clone(),
            only: false,
            alias: Some(alias.into()),
            where_: stmt.where_.clone(),
            order_limit: None,
            returning: Some(own.chain(read).collect()),
            using: stmt.from_sources.clone(),
            mysql_ignore: stmt.mysql_ignore,
        };
        let QueryResult::Rows { columns, rows } = self.exec_delete_cancel(&del, cancel)? else {
            return Ok(None);
        };
        // the partition's own columns as it declares them
        let read = columns.into_iter().skip(cols.len());
        let columns: Vec<ColumnSchema> = cols.iter().cloned().chain(read).collect();
        Ok((!rows.is_empty()).then(|| Taken {
            child,
            columns,
            rows,
        }))
    }
}
