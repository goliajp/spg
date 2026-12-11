//! A procedure's OUT and INOUT parameters: a CALL passes an argument for
//! each, answers their values as one row, and inside a PL/pgSQL body puts
//! them back into the variables it passed.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, PlPgSqlDeclare, Statement};
use spg_storage::{ColumnSchema, DataType, FunctionDef, Row, Value};

use crate::eval::EvalError;
use crate::{Engine, EngineError, QueryResult};

/// Each parameter's mode, lowercased and in order: `in` when none is written.
fn modes(f: &FunctionDef) -> Vec<String> {
    let inner = f.args_repr.trim();
    let inner = inner
        .strip_prefix('(')
        .and_then(|i| i.strip_suffix(')'))
        .unwrap_or(inner);
    if inner.trim().is_empty() {
        return Vec::new();
    }
    // a stored argument list keeps no type modifiers, so no commas but
    // the separators
    let mode = |p: &str| {
        let w = p
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if ["out", "inout", "variadic"].contains(&w.as_str()) {
            w
        } else {
            String::from("in")
        }
    };
    inner.split(',').map(mode).collect()
}

/// The positions of `f`'s OUT and INOUT parameters, in a call's order.
pub(crate) fn out_slots(f: &FunctionDef) -> Vec<usize> {
    let modes = modes(f);
    let out = |(i, m): (usize, &String)| (m == "out" || m == "inout").then_some(i);
    modes.iter().enumerate().filter_map(out).collect()
}

/// A CALL's arguments without the ones it passes for OUT parameters, which
/// the procedure they fit does not read.
pub(crate) fn without_out_arguments(routines: &[FunctionDef], args: Vec<Expr>) -> Vec<Expr> {
    for f in routines.iter().filter(|f| super::is_procedure(f)) {
        let modes = modes(f);
        if modes.len() == args.len() && modes.iter().any(|m| m == "out") {
            let kept = args.into_iter().zip(modes).filter(|(_, m)| m != "out");
            return kept.map(|(a, _)| a).collect();
        }
    }
    args
}

/// Hidden declarations giving the OUT and INOUT parameters, position and
/// name, of each procedure `body` CALLs, which the interpreter has no
/// catalog to look up.
pub(crate) fn call_slot_decls(
    cat: &spg_storage::Catalog,
    body: &spg_sql::ast::PlPgSqlBlock,
) -> Vec<PlPgSqlDeclare> {
    use spg_sql::ast::{FunctionArgType, Literal, PlPgSqlStmtKind};
    let called = core::cell::RefCell::new(Vec::new());
    crate::writing_calls::block_any(body, &|k| {
        if let PlPgSqlStmtKind::EmbeddedSql(s) = k
            && let Statement::Call { name, .. } = &**s
        {
            called.borrow_mut().push(name.clone());
        }
        false
    });
    let mut out = Vec::new();
    for name in called.into_inner() {
        let Some(f) = cat
            .functions_on_path(&name)
            .into_iter()
            .find(|f| super::is_procedure(f))
        else {
            continue;
        };
        let names = param_names(f);
        let slots: Vec<String> = out_slots(f)
            .into_iter()
            .map(|i| alloc::format!("{i} {}", names.get(i).map_or("", String::as_str)))
            .collect();
        if !slots.is_empty() {
            out.push(PlPgSqlDeclare {
                name: slots_key(&name),
                ty: FunctionArgType::Raw("text".into()),
                default: Some(Expr::Literal(Literal::String(slots.join(",")))),
                constant: false,
                not_null: false,
                collation: None,
                line: 0,
                default_text: None,
            });
        }
    }
    out
}

fn param_names(f: &FunctionDef) -> Vec<String> {
    let inner = f.args_repr.trim();
    let inner = inner
        .strip_prefix('(')
        .and_then(|i| i.strip_suffix(')'))
        .unwrap_or(inner);
    let name = |p: &str| {
        let mut w = p.split_whitespace();
        let first = w.next().unwrap_or("");
        let named =
            if ["in", "out", "inout", "variadic"].contains(&first.to_ascii_lowercase().as_str()) {
                w.next()
            } else {
                Some(first)
            };
        named.unwrap_or("").to_ascii_lowercase()
    };
    inner.split(',').map(name).collect()
}

fn slots_key(name: &str) -> String {
    let bare = spg_sql::namespace::bare_of(name);
    alloc::format!("\0call {}", bare.to_ascii_lowercase())
}

/// The OUT and INOUT parameters of the procedure `name` a body CALLs:
/// position and name.
pub(crate) fn call_slots(
    locals: &alloc::collections::BTreeMap<String, Value<'static>>,
    name: &str,
) -> Option<Vec<(usize, String)>> {
    let Some(Value::Text(s)) = locals.get(&slots_key(name)) else {
        return None;
    };
    let slot = |p: &str| {
        let (i, n) = p.split_once(' ')?;
        Some((i.parse().ok()?, String::from(n)))
    };
    s.split(',').map(slot).collect()
}

/// The variable a CALL passes for each OUT or INOUT parameter, refused as
/// PG refuses an argument that is not one.
pub(crate) fn writable_targets(
    args: &[Expr],
    slots: &[(usize, String)],
) -> Result<Vec<String>, EvalError> {
    let target = |(i, name): &(usize, String)| match args.get(*i) {
        Some(Expr::Column(c)) if c.qualifier.is_none() => Ok(c.name.clone()),
        _ => Err(EvalError::Raised {
            sqlstate: alloc::borrow::Cow::Borrowed("42601"),
            message: alloc::format!(
                "procedure parameter \"{name}\" is an output parameter but corresponding argument is not writable"
            ),
        }),
    };
    slots.iter().map(target).collect()
}

impl Engine {
    /// The row a CALL answers: the procedure's OUT and INOUT parameters,
    /// named and typed as declared.
    pub(crate) fn out_row(
        &self,
        def: &FunctionDef,
        cells: Vec<Value<'static>>,
    ) -> Result<QueryResult, EngineError> {
        let types = crate::plpgsql::out_params(def);
        let row = crate::plpgsql::row_value(def, self.active_catalog(), cells)
            .map_err(EngineError::Eval)?;
        let values = match row {
            Value::Composite(fields) => fields.into_iter().map(|(_, v)| v).collect(),
            v => alloc::vec![v],
        };
        let column = |(name, ty, _): &(String, String, bool)| {
            let dt = crate::conversions::type_name_to_data_type(ty).unwrap_or(DataType::Text);
            ColumnSchema::new(name.clone(), dt, true)
        };
        Ok(QueryResult::Rows {
            columns: types.iter().map(column).collect(),
            rows: alloc::vec![Row::new(values)],
        })
    }

    /// A PL/pgSQL procedure with OUT parameters, run as a function runs so
    /// their values come back.
    pub(crate) fn call_plpgsql_with_outputs(
        &mut self,
        def: &FunctionDef,
        values: &[Value<'static>],
        mut body: spg_sql::ast::PlPgSqlBlock,
        label: &str,
    ) -> Result<QueryResult, EngineError> {
        self.with_session_facts(Some(def), &mut body);
        let _stored = crate::replay_mode::running_stored(def.older_release);
        let out = self.run_plpgsql_live((label, false), |h| {
            h.trace.body_of(def);
            let source = crate::triggers::moved_path::Source::Wrapped(def.body.trim_end());
            h.trace.reads(source, &body);
            crate::triggers::call_plpgsql_scalar_live(
                &def.name,
                &body,
                (&[], values),
                h.dts,
                Some(h.select_into),
                Some(h.for_query),
                None,
                Some(h.notices),
                (Some((h.write, h.savepoint)), Some(h.trace)),
            )
        })?;
        let cells = match out {
            Some(Value::Composite(fields)) => fields.into_iter().map(|(_, v)| v).collect(),
            Some(v) => alloc::vec![v],
            None => Vec::new(),
        };
        self.out_row(def, cells)
    }
}
