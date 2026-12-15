//! A hexadecimal or bit literal where MySQL takes a truth value is the
//! unsigned number its bytes make (MySQL 9.7.4): `x'00'` is false and
//! `x'41'` true. One of more than eight bytes past its leading zeros is 0
//! with warning 1292, given once a statement where the literal is written
//! (an operand of IS, NOT, AND, OR, XOR) and each time it is read (the
//! condition of IF and of CASE WHEN). Other binary strings are still read
//! by their characters.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::Cell;
use core::fmt::Write;

use spg_sql::ast::{CastTarget, Expr, Literal, SelectStatement, Statement};
use spg_storage::Value;

use super::bytes::is_literal;
use super::kind::wrap;
use crate::EngineError;
use crate::eval::EvalError;

/// The cast target a literal too wide to read is wrapped in: a spelling
/// no parsed cast has, followed by how often it warns and where it stands.
const MARK: &str = "\u{1}hex:";

/// How often a literal too wide to read warns.
#[derive(Clone, Copy)]
pub(super) enum Place {
    /// Once a statement: an operand of IS, NOT, AND, OR or XOR.
    Once,
    /// Each time it is read: the condition of IF or of CASE WHEN.
    Each,
}

/// The literals too wide to read a statement holds.
pub(super) struct Wide {
    /// How many were met, in the order written.
    pub(super) at: Cell<u32>,
}

impl Wide {
    pub(super) fn new() -> Self {
        Self { at: Cell::new(0) }
    }
}

/// `e`, when it is such a literal, as the truth value MySQL reads in it;
/// `wide` numbers the places in the order they are written.
pub(super) fn fold(e: &mut Expr, place: Place, wide: &Wide) {
    if crate::replay_mode::older_release() || !is_literal(e) {
        return;
    }
    let Some(bytes) = literal_bytes(e) else {
        return;
    };
    let significant = bytes.iter().skip_while(|b| **b == 0).count();
    if significant <= 8 {
        let truth = (1..=8).contains(&significant);
        *e = Expr::Literal(Literal::Integer(i64::from(truth)));
        return;
    }
    let n = wide.at.get();
    wide.at.set(n + 1);
    let how = match place {
        Place::Once => "once",
        Place::Each => "each",
    };
    wrap(e, CastTarget::Named(format!("{MARK}{how}:s:{n}")));
}

fn literal_bytes(e: &Expr) -> Option<Vec<u8>> {
    let Expr::Cast { expr, .. } = e else {
        return None;
    };
    let Expr::Literal(Literal::String(hex)) = &**expr else {
        return None;
    };
    crate::conversions::decode_bytea_literal(hex).ok()
}

pub(crate) fn is_mark(name: &str) -> bool {
    name.starts_with(MARK)
}

/// The note on `e`, when it is a literal too wide to read.
pub(super) fn note_of(e: &mut Expr) -> Option<&mut String> {
    match e {
        Expr::Cast {
            target: CastTarget::Named(t),
            ..
        } if is_mark(t) => Some(t),
        _ => None,
    }
}

/// Calls MySQL evaluates again for each row.
const DRAWS: [&str; 6] = [
    "rand",
    "uuid",
    "uuid_short",
    "sleep",
    "sysdate",
    "random_bytes",
];

/// `e`, an ORDER BY or GROUP BY item that reads no column. MySQL reads
/// none of its literals when it is constant: one too wide to read is 0 and
/// warns of nothing. One that holds a subquery is read once, and one that
/// calls a function drawn again for each row is read by the rows.
pub(super) fn unread(e: &mut Expr) {
    let (mut column, mut subquery) = (false, false);
    crate::expr_analysis::visit_expr_columns_and_subqueries(e, &mut |_| column = true, &mut |_| {
        subquery = true
    });
    if column || draws(e) {
        return;
    }
    let each = format!("{MARK}each:");
    crate::expr_analysis::rewrite_nodes_mut(e, &mut |n| {
        let Some(note) = note_of(n) else {
            return false;
        };
        if !subquery {
            *n = Expr::Literal(Literal::Integer(0));
        } else if let Some(rest) = note.strip_prefix(each.as_str()) {
            *note = format!("{MARK}once:{rest}");
        }
        true
    });
}

/// Whether `e`, its subqueries included, calls one of [`DRAWS`].
fn draws(e: &Expr) -> bool {
    let found = Cell::new(false);
    let _ = e.clone().for_each_node_mut::<EngineError>(
        &mut |n| {
            if let Expr::FunctionCall { name, .. } = n {
                let bare = spg_sql::namespace::bare_of(name);
                found.set(found.get() || DRAWS.iter().any(|d| d.eq_ignore_ascii_case(bare)));
            }
            Ok(())
        },
        &mut |s| {
            crate::substitute::walk_select_exprs_mut(s, &mut |x| {
                found.set(found.get() || draws(x));
                Ok(())
            })
        },
    );
    found.get()
}

/// What a literal too wide to read answers, when `target` marks one: 0,
/// with warning 1292 or, in a write under a strict `sql_mode`, the error.
pub(crate) fn read(bytes: &[u8], target: &CastTarget) -> Result<Option<Value<'static>>, EvalError> {
    let Some(rest) = (match target {
        CastTarget::Named(n) => n.strip_prefix(MARK),
        _ => None,
    }) else {
        return Ok(None);
    };
    let (how, at) = rest.split_once(':').unwrap_or((rest, ""));
    if !crate::mysql_div_zero::is_quiet()
        && (how == "each" || crate::mysql_truncation::first_read_of(at))
    {
        let hex = bytes.iter().fold(String::new(), |mut hex, b| {
            let _ = write!(hex, "{b:02x}");
            hex
        });
        crate::mysql_truncation::note_message(format!(
            "Truncated incorrect BINARY value: 'x'{hex}''"
        ));
        crate::mysql_truncation::check()?;
    }
    Ok(Some(Value::BigInt(0)))
}

/// The text of `stmt`, a statement prepared in a MySQL session, for a log or
/// for a parser: each literal too wide to read stands in it as `0x…`, and
/// is read again when the text runs.
#[must_use]
pub fn mysql_logged_text(stmt: &Statement) -> String {
    unmarked_text(stmt, Spelling::Hex)
}

/// The text of `stmt` for PostgreSQL's lexer, which locates an error in it:
/// each literal too wide to read stands as the bytea it was parsed to, since
/// a `0x…` of more than sixteen bytes is no token there.
#[must_use]
pub fn mysql_located_text(stmt: &Statement) -> String {
    unmarked_text(stmt, Spelling::Cast)
}

#[derive(Clone, Copy)]
enum Spelling {
    /// `0x…`, which MySQL's dialect reads back as the literal.
    Hex,
    /// `'\x…'::bytea`.
    Cast,
}

fn unmarked_text(stmt: &Statement, how: Spelling) -> String {
    let text = stmt.to_string();
    if !text.contains(MARK) {
        return text;
    }
    let mut stmt = stmt.clone();
    unmark_statement(&mut stmt, how);
    stmt.to_string()
}

/// Remove internal truth markers while keeping plan expressions well typed.
pub(super) fn unmark_for_display(stmt: &mut Statement) {
    // The plan builder can inspect the literal's value before formatting it.
    unmark_statement(stmt, Spelling::Cast);
}

fn unmark_statement(stmt: &mut Statement, how: Spelling) {
    let f = &mut |e: &mut Expr| unmark(e, how);
    let _ = match stmt {
        Statement::Select(s) => unmark_select(s, how),
        Statement::Explain(e) => {
            unmark_statement(&mut e.inner, how);
            Ok(())
        }
        Statement::Insert(i) => crate::substitute::walk_insert_exprs_mut(i, f),
        Statement::Update(u) => crate::substitute::walk_update_exprs_mut(u, f),
        Statement::Delete(d) => crate::substitute::walk_delete_exprs_mut(d, f),
        Statement::SetUserVars(vars, _) => vars.iter_mut().try_for_each(|(_, e)| f(e)),
        Statement::CreateMaterializedView(m) if m.as_plain_table => unmark_select(&mut m.body, how),
        _ => Ok(()),
    };
}

fn unmark_select(s: &mut SelectStatement, how: Spelling) -> Result<(), EngineError> {
    crate::substitute::walk_select_exprs_mut(s, &mut |e| unmark(e, how))
}

fn unmark(e: &mut Expr, how: Spelling) -> Result<(), EngineError> {
    e.for_each_node_mut(
        &mut |n| {
            if let Expr::Cast {
                expr,
                target: CastTarget::Named(t),
            } = n
                && is_mark(t)
            {
                // `'\x…'::bytea` would be read back as a string cast, not as a
                // literal, and a backslash there is the session's to read
                if let Expr::Cast { expr: hex, .. } = &**expr
                    && let Expr::Literal(Literal::String(hex)) = &**hex
                {
                    *n = match how {
                        Spelling::Hex => {
                            let digits = hex.trim_start_matches("\\x");
                            Expr::Literal(Literal::NumericBig(format!("0x{digits}")))
                        }
                        Spelling::Cast => (**expr).clone(),
                    };
                }
            }
            Ok(())
        },
        &mut |s| unmark_select(s, how),
    )
}
