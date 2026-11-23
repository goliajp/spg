//! `WHERE CURRENT OF`: the row of a table a cursor is on. A cursor over
//! tables keeps, after each row's columns, the OID of the table and the
//! RowId each came from.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, Expr, Literal, SelectItem, SelectStatement, Statement};
use spg_storage::row_header::RowId;
use spg_storage::{OidClass, Row, Table, Value};

use super::OpenCursor;
use super::declaration::refused;
use crate::{ColumnSchema, Engine, EngineError};

/// A table of the cursor's query.
#[derive(Debug, Clone)]
pub(crate) struct Source {
    /// its catalog key
    table: String,
    /// the query locks its rows
    locked: bool,
}

impl Source {
    /// The one table a lazy cursor scans.
    pub(super) fn scanned(cat: &spg_storage::Catalog, name: &str) -> Vec<Self> {
        let key = cat.get(name).map(|t| t.schema().name.clone());
        let source = |table| Self {
            table,
            locked: false,
        };
        key.map(source).into_iter().collect()
    }
}

/// The tables whose rows each row of `s` stands for one of: the one it
/// scans, or those its FOR UPDATE names.
fn updatable(cat: &spg_storage::Catalog, s: &SelectStatement) -> Vec<(String, Source)> {
    let Some(from) = &s.from else {
        return Vec::new();
    };
    let folds = s.distinct
        || !s.distinct_on.is_empty()
        || s.group_by.is_some()
        || s.group_by_all
        || s.having.is_some()
        || !s.unions.is_empty()
        || !s.ctes.is_empty()
        || crate::aggregate::uses_aggregate(s);
    if folds || (s.locking.is_none() && !from.joins.is_empty()) || needs_the_plain_query(cat, s) {
        return Vec::new();
    }
    let refs = core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table));
    refs.filter(|t| t.names_a_relation())
        .filter_map(|t| {
            let shown = (t.alias.clone())
                .unwrap_or_else(|| String::from(spg_sql::namespace::relname(&t.name)));
            let locked = s.locking.as_ref().is_some_and(|l| {
                l.of_tables.is_empty() || l.of_tables.iter().any(|n| n.eq_ignore_ascii_case(&shown))
            });
            let table = cat.get_written(&t.name, t.qualified)?.schema().name.clone();
            (locked || s.locking.is_none()).then_some((shown, Source { table, locked }))
        })
        .collect()
}

/// Whether the query reads a row whole or calls a function of the
/// database's, which the system columns beside them would change.
fn needs_the_plain_query(cat: &spg_storage::Catalog, s: &SelectStatement) -> bool {
    let froms = s
        .from
        .iter()
        .flat_map(|f| core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)));
    let names: Vec<&str> = froms
        .map(|t| (t.alias.as_deref()).unwrap_or_else(|| spg_sql::namespace::relname(&t.name)))
        .collect();
    let items = s.items.iter().filter_map(|i| match i {
        SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    });
    let mut plain = false;
    for e in items.chain(&s.where_) {
        crate::describe::walk_expr(e, &mut |n| match n {
            Expr::Column(c) if c.qualifier.is_none() => {
                plain |= names.iter().any(|t| t.eq_ignore_ascii_case(&c.name));
            }
            Expr::FunctionCall { name, .. } => {
                let bare = spg_sql::namespace::relname(name);
                plain |= cat
                    .functions()
                    .values()
                    .any(|f| f.name.eq_ignore_ascii_case(bare));
            }
            _ => {}
        });
    }
    plain
}

/// `s` with each updatable table's `tableoid` and `ctid` after its columns.
fn with_positions(
    cat: &spg_storage::Catalog,
    s: &SelectStatement,
) -> (SelectStatement, Vec<Source>) {
    let mut out = s.clone();
    let mut sources = Vec::new();
    for (shown, source) in updatable(cat, s) {
        for column in ["tableoid", "ctid"] {
            out.items.push(SelectItem::Expr {
                expr: Expr::Column(ColumnName {
                    qualifier: Some(shown.clone()),
                    ..ColumnName::bare(String::from(column))
                }),
                alias: None,
            });
        }
        sources.push(source);
    }
    (out, sources)
}

/// The table and slot a row's hidden columns name, as its OID and RowId.
fn position_of(table: Option<&Table>, oid: &Value<'_>, tid: &Value<'_>) -> [Value<'static>; 2] {
    let rowid = match (table, tid) {
        (Some(t), Value::Tid(_, n)) => t.rowids().get((*n as usize).wrapping_sub(1)).map(|r| r.0),
        _ => None,
    };
    match (oid_of(oid), rowid) {
        (Some(oid), Some(id)) => hidden(oid, id),
        _ => [Value::Null, Value::Null],
    }
}

pub(super) fn hidden(oid: u32, id: u64) -> [Value<'static>; 2] {
    [
        Value::BigInt(i64::from(oid)),
        Value::BigInt(i64::from_ne_bytes(id.to_ne_bytes())),
    ]
}

fn oid_of(v: &Value<'_>) -> Option<u32> {
    match v {
        Value::BigInt(n) => u32::try_from(*n).ok(),
        Value::Int(n) => u32::try_from(*n).ok(),
        _ => None,
    }
}

impl Engine {
    /// The columns and rows of a cursor's query, each row with where it
    /// came from after them.
    pub(super) fn positioned_rows(
        &mut self,
        query: Statement,
    ) -> Result<(Vec<ColumnSchema>, Vec<Row<'static>>, Vec<Source>), EngineError> {
        let (query, sources) = match query {
            Statement::Select(s) => {
                let (s, sources) = with_positions(self.active_catalog(), &s);
                (Statement::Select(s), sources)
            }
            q => (q, Vec::new()),
        };
        let (mut columns, mut rows) = self.cursor_rows(query)?;
        columns.truncate(columns.len() - 2 * sources.len());
        let cat = self.active_catalog();
        for row in &mut rows {
            let (_, tail) = row.values.split_at_mut(columns.len());
            for pair in tail.as_chunks_mut::<2>().0 {
                let table = oid_of(&pair[0])
                    .and_then(|o| cat.object_for_oid(OidClass::Table, o))
                    .and_then(|k| cat.get_by_key(k));
                let at = position_of(table, &pair[0], &pair[1]);
                pair.clone_from_slice(&at);
            }
        }
        Ok((columns, rows, sources))
    }

    /// The condition that is the row of table `key` `cursor` is on: its
    /// primary key, or else where it is.
    pub(super) fn row_of_cursor(
        &self,
        cursor: &str,
        key: &str,
        shown: &str,
    ) -> Result<Expr, EngineError> {
        let Some(c) = self.sess().cursors.get(cursor) else {
            return Err(super::no_such_cursor(cursor));
        };
        if c.held {
            return Err(refused(
                "24000",
                format!("cursor \"{cursor}\" is held from a previous transaction"),
            ));
        }
        let cat = self.active_catalog();
        let within = |t: &str| {
            t == key
                || crate::partition::children_of_parent(cat, key)
                    .iter()
                    .any(|k| k == t)
                || crate::partition::children_of_parent(cat, t)
                    .iter()
                    .any(|k| k == key)
        };
        let mine: Vec<usize> = (c.sources.iter().enumerate())
            .filter(|(_, s)| within(&s.table))
            .map(|(i, _)| i)
            .collect();
        let locks = c.sources.iter().any(|s| s.locked);
        let nth = match (mine.as_slice(), locks) {
            ([one], _) => *one,
            ([], false) => {
                let msg = format!(
                    "cursor \"{cursor}\" is not a simply updatable scan of table \"{shown}\""
                );
                return Err(refused("24000", msg));
            }
            ([], true) => {
                let msg = format!(
                    "cursor \"{cursor}\" does not have a FOR UPDATE/SHARE reference to table \"{shown}\""
                );
                return Err(refused("24000", msg));
            }
            (_, _) => {
                let msg = format!(
                    "cursor \"{cursor}\" has multiple FOR UPDATE/SHARE references to table \"{shown}\""
                );
                return Err(refused("24000", msg));
            }
        };
        let Some(row) = c.pos.checked_sub(1).and_then(|i| c.rows.get(i)) else {
            return Err(refused(
                "24000",
                format!("cursor \"{cursor}\" is not positioned on a row"),
            ));
        };
        let nowhere = || Expr::Literal(Literal::Bool(false));
        let at = c.columns.len() + 2 * nth;
        let (Some(oid), Some(Value::BigInt(id))) =
            (row.values.get(at).and_then(oid_of), row.values.get(at + 1))
        else {
            return Ok(nowhere());
        };
        let Some(leaf) = cat
            .object_for_oid(OidClass::Table, oid)
            .and_then(|k| cat.get_by_key(k))
        else {
            return Ok(nowhere());
        };
        let id = RowId(u64::from_ne_bytes(id.to_ne_bytes()));
        let Some(slot) = self.visible_version(leaf, id) else {
            return Ok(nowhere());
        };
        let q = crate::select::quote_ident_for_sql(shown);
        let mut place = format!("{q}.ctid = '(0,{})'", slot + 1);
        if leaf.schema().name != key || crate::partition::has_children(cat, key) {
            place.push_str(&format!(" AND {q}.tableoid = {oid}"));
        }
        let place = self.key_condition(leaf, slot, &q).unwrap_or(place);
        spg_sql::parser::parse_expression(&place).map_err(EngineError::Parse)
    }

    /// The slot of row `id`, or of what the session's own updates made of
    /// it: the one it sees.
    fn visible_version(&self, table: &Table, id: RowId) -> Option<usize> {
        let key = &table.schema().name;
        let mut versions = alloc::vec![id];
        for (name, old, new) in &self.sess().moved_rows {
            if name == key && versions.contains(old) {
                versions.push(*new);
            }
        }
        let seen = self.current_snapshot();
        let mut slots = versions
            .iter()
            .rev()
            .filter_map(|v| table.rowid_position(*v));
        slots.find(|&slot| {
            let next = table.scan_visible_from(slot, &seen).next();
            next.is_some_and(|(i, _)| i == slot)
        })
    }

    /// Note the rows an update moved, while a cursor may be on one.
    pub(crate) fn note_moved_rows(&mut self, table: &str, pairs: &[(RowId, RowId)]) {
        if self.sess().cursors.is_empty() {
            return;
        }
        let key = self
            .active_catalog()
            .get(table)
            .map(|t| t.schema().name.clone());
        let Some(key) = key else {
            return;
        };
        let moved = pairs.iter().map(|(old, new)| (key.clone(), *old, *new));
        self.sess_mut().moved_rows.extend(moved);
    }

    /// `pk = value` for each primary key column of the row in `slot`.
    fn key_condition(&self, table: &Table, slot: usize, q: &str) -> Option<String> {
        let keys = &table.schema().uniqueness_constraints;
        let key = &keys.iter().find(|u| u.is_primary_key)?.columns;
        let row = table.rows().get(slot)?;
        let parts: Option<Vec<String>> = key
            .iter()
            .map(|&i| {
                let v = row.values.get(i)?.clone();
                let lit = crate::substitute::value_to_literal_expr_typed(
                    v,
                    Some(table.schema().columns[i].ty),
                )
                .ok()?;
                let name = crate::select::quote_ident_for_sql(&table.schema().columns[i].name);
                Some(format!("{q}.{name} = {lit}"))
            })
            .collect();
        parts.map(|p| p.join(" AND "))
    }
}

impl OpenCursor {
    /// A row as the client reads it.
    pub(super) fn shown(&self, mut row: Row<'static>) -> Row<'static> {
        row.values.truncate(self.columns.len());
        row
    }
}
