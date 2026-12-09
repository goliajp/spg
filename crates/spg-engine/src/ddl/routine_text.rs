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
use crate::eval::functions::viewdef::pg_body_query_render;
use spg_storage::Value;

mod unnamed;
use unnamed::name_unnamed_subqueries;

/// `AS $tag$…$tag$` for a string body, else the SQL-standard body.
pub(crate) fn body_clause(cat: &Catalog, f: &FunctionDef, tag: &str) -> String {
    sql_body(cat, f, false).unwrap_or_else(|| {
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
/// for a string body. A standard body always has one, so `prosqlbody` and
/// an empty `prosrc` never leave a dump without the body. `public_hidden`
/// when the path leaves `public` out, as pg_dump's empty one does.
pub(crate) fn sql_body(cat: &Catalog, f: &FunctionDef, public_hidden: bool) -> Option<String> {
    let form = f.body_form.filter(|b| b.is_standard())?;
    let laid = laid_out(cat, &f.body, form, public_hidden)
        .filter(|text| reads_back(cat, &f.body, text, form));
    Some(laid.unwrap_or_else(|| as_stored(&f.body, form)))
}

/// Whether `text`, a body laid out for the path, reads the relations the
/// stored body reads when run under it, as a restore runs it; a shape
/// laid out wrong is printed as stored, every relation with its schema.
fn reads_back(cat: &Catalog, body: &str, text: &str, form: BodyForm) -> bool {
    let laid = match form {
        BodyForm::Return => text
            .strip_prefix("RETURN ")
            .map(|e| alloc::format!("SELECT {e}")),
        _ => (text.strip_prefix("BEGIN ATOMIC\n"))
            .and_then(|t| t.strip_suffix("END"))
            .map(String::from),
    };
    let laid = laid.and_then(|t| spg_sql::parser::parse_statements(&t).ok());
    let stored = spg_sql::parser::parse_stored_statements(body).ok();
    match (laid, stored) {
        (Some(mut laid), Some(mut stored)) => {
            relations_read(cat, &mut laid) == relations_read(cat, &mut stored)
        }
        _ => false,
    }
}

/// The keys of the relations each statement of `stmts` reads or writes,
/// in order: a write's target first, then what its query reads.
fn relations_read(cat: &Catalog, stmts: &mut [Statement]) -> Vec<Option<String>> {
    let mut out = Vec::new();
    let key = |name: &str, qualified| crate::qualify::stored_relation_key(cat, name, qualified);
    for stmt in stmts {
        let query = match stmt {
            Statement::Select(sel) => Some(sel),
            Statement::Insert(i) => {
                out.push(key(&i.table, i.table_qualified));
                i.select_source.as_deref_mut()
            }
            Statement::Update(u) => {
                out.push(key(&u.table, u.table_qualified));
                None
            }
            Statement::Delete(d) => {
                out.push(key(&d.table, d.table_qualified));
                None
            }
            _ => None,
        };
        if let Some(sel) = query {
            crate::qualify::for_each_relation_ref(sel, &[], &mut |t, _| {
                out.push(key(&t.name, t.qualified));
            });
        }
    }
    out
}

fn laid_out(cat: &Catalog, body: &str, form: BodyForm, hidden: bool) -> Option<String> {
    let mut stmts = spg_sql::parser::parse_stored_statements(body).ok()?;
    for stmt in &mut stmts {
        if let Statement::Select(sel) = stmt {
            name_unnamed_subqueries(sel);
        }
        // a query is written for the path as it is laid out, from its keys
        if form == BodyForm::Return || !matches!(stmt, Statement::Select(_)) {
            write_for_path(stmt, cat, hidden);
        }
    }
    if form == BodyForm::Return {
        let [Statement::Select(sel)] = stmts.as_mut_slice() else {
            return None;
        };
        // a relation bound in `public` keeps its schema once the path hides
        // `public`; under one that shows it, only a name written with its
        // schema above keeps one
        if !hidden {
            crate::qualify::for_each_relation_ref(sel, &[], &mut |t, _| {
                t.qualified = is_qualified(&t.name);
            });
        }
        crate::eval::functions::viewdef::qualify_body_subqueries(sel, cat);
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
    Some(atomic(&each))
}

/// `BEGIN ATOMIC` around `each`, one per line; an empty body is the two
/// words alone.
fn atomic(each: &[String]) -> String {
    let mut out = String::from("BEGIN ATOMIC\n");
    for s in each {
        out.push_str(s);
        out.push('\n');
    }
    out.push_str("END");
    out
}

/// The body as stored, for one that does not read back as written: a
/// `RETURN` keeps its expression, each atomic statement its line.
fn as_stored(body: &str, form: BodyForm) -> String {
    if form == BodyForm::Return {
        return alloc::format!("RETURN {}", body.strip_prefix("SELECT ").unwrap_or(body));
    }
    let each: Vec<String> = (body.split(";\n").filter(|s| !s.is_empty()))
        .map(|s| alloc::format!(" {s};"))
        .collect();
    atomic(&each)
}

/// One statement of a `BEGIN ATOMIC` body on its own lines, as PostgreSQL
/// indents it: a query laid out as a view's, one column further in.
fn statement_text(stmt: &Statement, cat: &Catalog) -> String {
    let text = stmt.to_string();
    if !matches!(stmt, Statement::Select(_)) {
        return alloc::format!(" {text};");
    }
    // an output column with no name of its own is not given `?column?`
    let laid = pg_body_query_render(&text, cat).replace(" AS \"?column?\"", "");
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
fn write_for_path(stmt: &mut Statement, cat: &Catalog, hidden: bool) {
    let table = |t: &mut String| {
        let written = crate::qualify::written_relation_name(cat, t, is_qualified(t), hidden);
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
    // the edit writes the target too, by its name alone; it is written
    // once, below, from its stored name
    let stored = dml_target(stmt).map(|(t, _)| t.clone());
    // a WITH query keeps its own name
    super::body_collations::scope::mask_ctes(stmt);
    edit_statement(stmt, &Edit::new(&node, &table).with_collation(&collation));
    super::body_collations::scope::unmask_ctes(stmt);
    let (Some((target, qualified)), Some(stored)) = (dml_target(stmt), stored) else {
        return;
    };
    *target = stored;
    // a target the path reaches by its bare name is written bare
    if let Some(w) = crate::qualify::written_relation_name(cat, target, *qualified, hidden) {
        *qualified = is_qualified(&w);
        *target = w;
    }
}

fn dml_target(stmt: &mut Statement) -> Option<(&mut String, &mut bool)> {
    match stmt {
        Statement::Insert(i) => Some((&mut i.table, &mut i.table_qualified)),
        Statement::Update(u) => Some((&mut u.table, &mut u.table_qualified)),
        Statement::Delete(d) => Some((&mut d.table, &mut d.table_qualified)),
        _ => None,
    }
}
