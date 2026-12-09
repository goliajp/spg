//! A routine body as `pg_proc` and `pg_get_functiondef` show it. A body
//! written as a string is its text, in `prosrc`. A SQL-standard body,
//! `RETURN …` or `BEGIN ATOMIC … END`, has an empty `prosrc` and a parsed
//! `prosqlbody`, and prints from that, with its bound names written as the
//! search path needs them, so a renamed object shows under its new name.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_sql::ast::{BodyForm, SelectItem, Statement};
use spg_sql::namespace::is_qualified;
use spg_storage::{Catalog, FunctionDef};

use super::schema_rename_exprs::{Edit, edit_statement};
use crate::eval::functions::viewdef::pg_viewdef_render_in;
use spg_storage::Value;

/// `AS $tag$…$tag$` for a string body, else the SQL-standard body.
pub(crate) fn body_clause(cat: &Catalog, f: &FunctionDef, tag: &str) -> String {
    sql_body(cat, f).unwrap_or_else(|| {
        let text = super::older_spelling::routine_body(cat, f);
        alloc::format!("AS ${tag}${text}${tag}$")
    })
}

/// `pg_proc.prosrc`: empty for a SQL-standard body.
pub(crate) fn prosrc(cat: &Catalog, f: &FunctionDef) -> Value<'static> {
    if standard(f) {
        return Value::text(String::new());
    }
    Value::text(super::older_spelling::routine_body(cat, f))
}

/// `pg_proc.prosqlbody`: SPG's stored form of a SQL-standard body; NULL
/// for a string body.
pub(crate) fn prosqlbody(f: &FunctionDef) -> Value<'static> {
    if standard(f) {
        Value::text(f.body.clone())
    } else {
        Value::Null
    }
}

fn standard(f: &FunctionDef) -> bool {
    f.body_form.is_some_and(BodyForm::is_standard)
}

/// `pg_get_function_sqlbody`: `RETURN …` or `BEGIN ATOMIC … END`; `None`
/// for a string body.
pub(crate) fn sql_body(cat: &Catalog, f: &FunctionDef) -> Option<String> {
    let form = f.body_form.filter(|b| b.is_standard())?;
    let mut stmts = spg_sql::parser::parse_stored_statements(&f.body).ok()?;
    for stmt in &mut stmts {
        write_for_path(stmt, cat);
    }
    if form == BodyForm::Return {
        let [Statement::Select(sel)] = stmts.as_slice() else {
            return None;
        };
        let [SelectItem::Expr { expr, .. }] = sel.items.as_slice() else {
            return None;
        };
        let text = expr.to_string();
        let shown = crate::catalog_deparse::predicate_text_view(&text, &[], None, false, Some(cat));
        return Some(alloc::format!(
            "RETURN {}",
            one_line(&shown.unwrap_or(text))
        ));
    }
    let each: Vec<String> = stmts.iter().map(|s| statement_text(s, cat)).collect();
    Some(alloc::format!("BEGIN ATOMIC\n{}\nEND", each.join("\n")))
}

/// One statement of a `BEGIN ATOMIC` body on its own lines, as PostgreSQL
/// indents it: a query laid out as a view's, one column further in.
fn statement_text(stmt: &Statement, cat: &Catalog) -> String {
    let text = stmt.to_string();
    if !matches!(stmt, Statement::Select(_)) {
        return alloc::format!(" {text};");
    }
    // an output column with no name of its own is not given `?column?`
    let laid = pg_viewdef_render_in(&text, false, None, Some(cat)).replace(" AS \"?column?\"", "");
    laid.replace('\n', "\n ")
}

/// An expression's subqueries, laid out as a view's, on one line: a
/// `RETURN` expression is printed without indentation.
fn one_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut lines = text.split('\n');
    out.push_str(lines.next().unwrap_or_default());
    for line in lines {
        out.push(' ');
        out.push_str(line.trim_start());
    }
    out.replace("( SELECT", "(SELECT")
}

/// Each bound name in `stmt` written bare where the search path finds the
/// same object by it.
fn write_for_path(stmt: &mut Statement, cat: &Catalog) {
    let table = |t: &mut String| {
        let written = crate::qualify::written_relation_name(cat, t, is_qualified(t), false);
        if let Some(w) = written.filter(|w| w != t) {
            *t = w;
        }
        false
    };
    let node = |n: &mut spg_sql::ast::Expr| {
        super::view_routines::write_node(n, cat);
        false
    };
    let collation = |c: &mut String| {
        super::view_collations::write_collation_for_path(c, cat);
        false
    };
    edit_statement(stmt, &Edit::new(&node, &table).with_collation(&collation));
    let (target, qualified) = match stmt {
        Statement::Insert(i) => (&mut i.table, &mut i.table_qualified),
        Statement::Update(u) => (&mut u.table, &mut u.table_qualified),
        Statement::Delete(d) => (&mut d.table, &mut d.table_qualified),
        _ => return,
    };
    // a target the path reaches by its bare name is written bare
    let written = crate::qualify::written_relation_name(cat, target, *qualified, false);
    if let Some(bare) = written.filter(|w| !is_qualified(w)) {
        *target = bare;
        *qualified = false;
    }
}
