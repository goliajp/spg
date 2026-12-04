//! A column default that calls `nextval` or `currval` draws from the
//! statement's copy of the sequence, row by row, as any other call in the
//! statement does: the sequences the defaults a statement will use name
//! are held before it runs, and the default is rewritten to the draw when
//! it is evaluated.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{AlterTableTarget, Expr, InsertStatement, Literal, SelectItem, Statement};
use spg_storage::Catalog;

use super::{CURRVAL_DRAW, NEXTVAL_DRAW, Op, literal_name, with};
use crate::EngineError;

fn alias(written: &str, key: &str) {
    with(|d| d.written.insert(String::from(written), String::from(key)));
}

fn key_of(written: &str) -> Option<String> {
    with(|d| d.written.get(written).cloned())
}

/// The `nextval` / `currval` calls in `e` that name their sequence.
fn calls(e: &Expr) -> Vec<(Op, String)> {
    let mut out = Vec::new();
    let mut e = e.clone();
    let _ = e.for_each_node_mut::<()>(
        &mut |node| {
            if let Expr::FunctionCall { name, args, .. } = node
                && args.len() == 1
                && let Some(text) = literal_name(&args[0])
            {
                let bare = spg_sql::namespace::bare_of(name);
                if bare.eq_ignore_ascii_case("nextval") {
                    out.push((Op::Next, text));
                } else if bare.eq_ignore_ascii_case("currval") {
                    out.push((Op::Curr, text));
                }
            }
            Ok(())
        },
        &mut |_| Ok(()),
    );
    out
}

/// The defaults `stmt` will evaluate, as written: those of the columns
/// an INSERT leaves out or writes as DEFAULT, an UPDATE sets to DEFAULT,
/// or a column ALTER TABLE adds.
fn defaults_used(stmt: &Statement, cat: &Catalog) -> Vec<Expr> {
    if let Statement::AlterTable(alt) = stmt {
        return alt
            .targets
            .iter()
            .filter_map(|t| match t {
                AlterTableTarget::AddColumn { column, .. } => column.default.clone(),
                _ => None,
            })
            .collect();
    }
    default_texts(stmt, cat)
        .into_iter()
        .filter(|rt| rt.to_ascii_lowercase().contains("val("))
        .filter_map(|rt| spg_sql::parser::parse_expression(rt).ok())
        .collect()
}

/// The runtime defaults an INSERT or UPDATE `stmt` will evaluate, as
/// stored.
fn default_texts<'c>(stmt: &Statement, cat: &'c Catalog) -> Vec<&'c str> {
    let parsed = |cols: Vec<&'c spg_storage::ColumnSchema>| {
        cols.into_iter()
            .filter_map(|c| c.runtime_default.as_deref())
            .collect::<Vec<_>>()
    };
    let marker = crate::dml::is_column_default_marker;
    match stmt {
        Statement::Insert(ins) => insert_default_texts(ins, cat),
        Statement::Update(upd) => {
            let Some(t) = cat.get_written(&upd.table, upd.table_qualified) else {
                return Vec::new();
            };
            let set: Vec<&str> = upd
                .assignments
                .iter()
                .filter(|(_, e)| marker(e))
                .map(|(c, _)| c.as_str())
                .collect();
            parsed(
                t.schema()
                    .columns
                    .iter()
                    .filter(|c| set.contains(&c.name.as_str()))
                    .collect(),
            )
        }
        _ => Vec::new(),
    }
}

/// The runtime defaults INSERT `ins` will evaluate: those of the columns
/// it leaves out or writes as DEFAULT.
pub(super) fn insert_default_texts<'c>(ins: &InsertStatement, cat: &'c Catalog) -> Vec<&'c str> {
    let Some(t) = cat.get_written(&ins.table, ins.table_qualified) else {
        return Vec::new();
    };
    let cols = &t.schema().columns;
    let supplied: Vec<&str> = match &ins.columns {
        Some(names) => names.iter().map(String::as_str).collect(),
        None => {
            let width = match (ins.rows.first(), ins.select_source.as_deref()) {
                (Some(row), _) => row.len(),
                (None, Some(sel))
                    if sel
                        .items
                        .iter()
                        .any(|i| !matches!(i, SelectItem::Expr { .. })) =>
                {
                    cols.len()
                }
                (None, Some(sel)) => sel.items.len(),
                (None, None) => 0,
            };
            cols.iter().take(width).map(|c| c.name.as_str()).collect()
        }
    };
    let marker = crate::dml::is_column_default_marker;
    let defaulted = |name: &str| {
        let at = supplied.iter().position(|s| *s == name);
        at.is_none_or(|j| ins.rows.iter().any(|r| r.get(j).is_some_and(marker)))
    };
    cols.iter()
        .filter(|c| defaulted(&c.name))
        .filter_map(|c| c.runtime_default.as_deref())
        .collect()
}

impl crate::Engine {
    /// Hold the sequences the defaults `stmt` will evaluate name.
    pub(super) fn hold_default_sequences(&mut self, stmt: &Statement) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        let found: Vec<_> = defaults_used(stmt, cat)
            .iter()
            .flat_map(calls)
            .map(|(op, text)| {
                let key = crate::sequence::names::sequence_written_in(cat, &text);
                // an added column's default is evaluated as it is stored
                let stored = crate::sequence::names::bound(cat, &text);
                (op, text, stored, key)
            })
            .collect();
        let bodies = super::through_calls::drawing_bodies(cat, stmt);
        for (op, text, stored, key) in found {
            self.hold_sequence_for_draws(op, &key)?;
            alias(&text, &key);
            if let Some(stored) = stored {
                alias(&stored, &key);
            }
        }
        for body in bodies {
            self.hold_named_sequences(&body);
        }
        Ok(())
    }
}

/// Rewrite the calls in a default to draws from the sequences held for
/// it.
pub(crate) fn rewrite_to_draws(e: &mut Expr) {
    let _ = e.for_each_node_mut::<()>(
        &mut |node| {
            if let Expr::FunctionCall { name, args, .. } = node
                && args.len() == 1
                && let Some(text) = literal_name(&args[0])
                && let Some(key) = key_of(&text)
            {
                let bare = spg_sql::namespace::bare_of(name);
                let draw = if bare.eq_ignore_ascii_case("nextval") {
                    NEXTVAL_DRAW
                } else if bare.eq_ignore_ascii_case("currval") {
                    CURRVAL_DRAW
                } else {
                    return Ok(());
                };
                *name = String::from(draw);
                args[0] = Expr::Literal(Literal::String(key));
            }
            Ok(())
        },
        &mut |_| Ok(()),
    );
}
