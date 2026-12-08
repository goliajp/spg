//! `ts_stat(query [, weights])`: for each lexeme of the tsvectors `query`
//! returns, how many of them hold it (`ndoc`) and how often (`nentry`), as
//! PostgreSQL 18.6 counts: a lexeme with no positions is one entry; with
//! weights given only positions of those weights count, and a lexeme with
//! none counts nowhere. Letters other than A to D are ignored.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, Statement};
use spg_storage::{ColumnSchema, DataType, Row, Value};

use crate::eval::{self, EvalContext};
use crate::{CancelToken, Engine, EngineError, QueryResult};

pub(crate) fn columns() -> Vec<ColumnSchema> {
    alloc::vec![
        ColumnSchema::new("word", DataType::Text, true),
        ColumnSchema::new("ndoc", DataType::Int, true),
        ColumnSchema::new("nentry", DataType::Int, true),
    ]
}

fn refused() -> EngineError {
    EngineError::Raised {
        sqlstate: alloc::borrow::Cow::Borrowed("22023"),
        message: String::from("ts_stat query must return one tsvector column"),
    }
}

/// The rows of `ts_stat(args)`.
pub(crate) fn rows(
    engine: &Engine,
    args: &[Expr],
    ctx: &EvalContext<'_>,
) -> Result<Vec<Row<'static>>, EngineError> {
    let row = Row::new(Vec::new());
    let mut text = |i: usize| -> Result<Option<String>, EngineError> {
        let Some(e) = args.get(i) else {
            return Ok(None);
        };
        match eval::eval_expr(e, &row, ctx).map_err(EngineError::Eval)? {
            Value::Null => Ok(None),
            v => Ok(Some(eval::value_to_text(&v))),
        }
    };
    let Some(query) = text(0)? else {
        return Ok(Vec::new());
    };
    // the weights asked for, A to D as tsvector stores them (3 to 0)
    let mask: u8 = text(1)?.map_or(0, |w| {
        w.chars().fold(0, |m, c| match c.to_ascii_lowercase() {
            'a' => m | 1 << 3,
            'b' => m | 1 << 2,
            'c' => m | 1 << 1,
            'd' => m | 1,
            _ => m,
        })
    });
    let Statement::Select(stmt) =
        spg_sql::parser::parse_statement_with(&query, spg_sql::lexer::Dialect::PG)?
    else {
        return Err(refused());
    };
    let QueryResult::Rows { columns, rows } =
        engine.exec_select_cancel(&stmt, CancelToken::none())?
    else {
        return Err(refused());
    };
    if columns.len() != 1 || columns[0].ty != DataType::TsVector {
        return Err(refused());
    }
    let mut stats: BTreeMap<String, (i32, i32)> = BTreeMap::new();
    for r in rows {
        let Some(Value::TsVector(lexemes)) = r.values.into_iter().next() else {
            continue;
        };
        for l in lexemes {
            // with a weight mask only the positions of those weights count
            let weighed = l
                .positions
                .iter()
                .filter(|p| crate::fts::weighs(mask, p))
                .count();
            let entries = if mask == 0 && l.positions.is_empty() {
                1
            } else {
                weighed
            };
            if entries == 0 {
                continue;
            }
            let s = stats.entry(l.word).or_insert((0, 0));
            s.0 += 1;
            s.1 += i32::try_from(entries).unwrap_or(i32::MAX);
        }
    }
    Ok(stats
        .into_iter()
        .map(|(w, (ndoc, nentry))| {
            Row::new(alloc::vec![
                Value::text(w),
                Value::Int(ndoc),
                Value::Int(nentry)
            ])
        })
        .collect())
}
