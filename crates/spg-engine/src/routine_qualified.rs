//! A SQL routine body's parameter written with a qualifier: `r.x` is field
//! `x` of the composite parameter `r`, `f.r` is parameter `r` of routine
//! `f`, and `f.r.x` both. A relation the statement lists under that name
//! wins, as in PostgreSQL 18.6. A reference so written is the parameter
//! even where a column of the body's tables has its name, so it becomes
//! the parameter's `$n`, which no column hides.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, FromSlot, SelectItem, SelectStatement, Statement, TableRef};

use crate::EngineError;
use crate::substitute::{
    walk_delete_exprs_mut, walk_insert_exprs_mut, walk_select_exprs_mut, walk_update_exprs_mut,
};

pub(crate) type Walk<'a> = &'a mut dyn FnMut(&mut Expr) -> Result<(), EngineError>;

/// Every expression of a statement the body check analyses.
pub(crate) fn walk_statement(stmt: &mut Statement, f: Walk<'_>) -> Result<(), EngineError> {
    let mut f = |e: &mut Expr| f(e);
    match stmt {
        Statement::Select(q) => walk_select_exprs_mut(q, &mut f),
        Statement::Insert(i) => walk_insert_exprs_mut(i, &mut f),
        Statement::Update(u) => walk_update_exprs_mut(u, &mut f),
        Statement::Delete(d) => walk_delete_exprs_mut(d, &mut f),
        _ => Ok(()),
    }
}

/// Every SELECT nested in an expression, a subquery's own subqueries too.
fn each_subquery(e: &mut Expr, on: &mut dyn FnMut(&mut SelectStatement)) {
    let _ = e.for_each_node_mut(&mut |_| Ok::<(), EngineError>(()), &mut |sub| {
        on(sub);
        walk_select_exprs_mut(sub, &mut |inner| {
            each_subquery(inner, on);
            Ok(())
        })
    });
}

fn add_ref(t: &mut TableRef, out: &mut Vec<String>) {
    out.push(
        t.alias
            .clone()
            .unwrap_or_else(|| String::from(spg_sql::namespace::relname(&t.name))),
    );
    let _ = t.try_for_each_slot_mut(&mut |slot| {
        if let FromSlot::Select(sub) = slot {
            select_relations(sub, out);
        }
        Ok::<(), EngineError>(())
    });
}

/// The names a SELECT and the SELECTs inside it list relations under.
fn select_relations(s: &mut SelectStatement, out: &mut Vec<String>) {
    for cte in &mut s.ctes {
        out.push(cte.name.clone());
    }
    if let Some(from) = &mut s.from {
        add_ref(&mut from.primary, out);
        for j in &mut from.joins {
            add_ref(&mut j.table, out);
        }
    }
    for (_, peer) in &mut s.unions {
        select_relations(peer, out);
    }
}

fn relations(stmt: &mut Statement) -> Vec<String> {
    let mut out = Vec::new();
    let target = |table: &str, alias: &Option<String>| {
        alias
            .clone()
            .unwrap_or_else(|| String::from(spg_sql::namespace::relname(table)))
    };
    match stmt {
        Statement::Select(q) => select_relations(q, &mut out),
        Statement::Insert(i) => out.push(target(&i.table, &i.alias)),
        Statement::Update(u) => out.push(target(&u.table, &u.alias)),
        Statement::Delete(d) => out.push(target(&d.table, &d.alias)),
        _ => {}
    }
    let _ = walk_statement(stmt, &mut |e| {
        each_subquery(e, &mut |sub| select_relations(sub, &mut out));
        Ok(())
    });
    out
}

/// Whether `stmt` lists a relation under `name`, which a qualifier then means.
pub(crate) fn lists(stmt: &mut Statement, name: &str) -> bool {
    relations(stmt).iter().any(|r| r.eq_ignore_ascii_case(name))
}

/// A field of a parameter the body wrote qualified: which parameter and
/// field, and the words it was written as.
pub(crate) struct FieldRef {
    pub(crate) param: String,
    pub(crate) field: String,
    pub(crate) written: Vec<String>,
}

struct Scope<'a> {
    routine: &'a str,
    params: &'a [String],
    taken: Vec<String>,
    fields: core::cell::RefCell<Vec<FieldRef>>,
}

/// `stmt` with each qualified reference to a parameter of routine
/// `routine` written as its `$n`, and a field of it as `($n).field`;
/// `params` are the parameters' names by position, an unnamed one empty.
/// The fields so written are handed back.
pub(crate) fn unqualify_parameters(
    stmt: &mut Statement,
    routine: &str,
    params: &[String],
) -> Vec<FieldRef> {
    let scope = Scope {
        routine,
        params,
        taken: relations(stmt),
        fields: Default::default(),
    };
    let _ = walk_statement(stmt, &mut |e| {
        rewrite_expr(e, &scope);
        Ok(())
    });
    scope.fields.into_inner()
}

/// A body's statement made ready to run for a call: its parameters
/// unqualified, and the bare name of each unaliased `schema.table` item it
/// reads by written as that item's key, which the executor matches.
pub(crate) fn for_call(
    cat: &spg_storage::Catalog,
    stmt: &mut Statement,
    routine: &str,
    params: &[String],
) {
    unqualify_parameters(stmt, routine, params);
    crate::implicit_alias::bind_implicit_aliases(cat, false, stmt);
}

/// [`for_call`] for a body that is one expression, its subqueries'
/// `schema.table` items among those it binds.
pub(crate) fn for_call_expr(
    cat: &spg_storage::Catalog,
    e: &mut Expr,
    routine: &str,
    params: &[String],
) {
    unqualify_in_expr(e, routine, params);
    let mut whole = Statement::Select(SelectStatement {
        items: alloc::vec![SelectItem::Expr {
            expr: e.clone(),
            alias: None,
        }],
        ..Default::default()
    });
    crate::implicit_alias::bind_implicit_aliases(cat, false, &mut whole);
    if let Statement::Select(s) = whole
        && let Some(SelectItem::Expr { expr, .. }) = s.items.into_iter().next()
    {
        *e = expr;
    }
}

/// [`unqualify_parameters`] for a body that is one expression.
pub(crate) fn unqualify_in_expr(e: &mut Expr, routine: &str, params: &[String]) {
    let mut taken = Vec::new();
    each_subquery(e, &mut |sub| select_relations(sub, &mut taken));
    rewrite_expr(
        e,
        &Scope {
            routine,
            params,
            taken,
            fields: Default::default(),
        },
    );
}

fn rewrite_expr(e: &mut Expr, scope: &Scope<'_>) {
    let on = &mut |n: &mut Expr| {
        rewrite_node(n, scope);
        Ok::<(), EngineError>(())
    };
    let _ = e.for_each_node_mut(on, &mut |sub| {
        walk_select_exprs_mut(sub, &mut |inner| {
            rewrite_expr(inner, scope);
            Ok(())
        })
    });
}

fn rewrite_node(n: &mut Expr, scope: &Scope<'_>) {
    let (routine, params, taken) = (scope.routine, scope.params, &scope.taken);
    let free = |q: &str| !taken.iter().any(|t| t.eq_ignore_ascii_case(q));
    let param = |n: &str| {
        params
            .iter()
            .position(|p| !p.is_empty() && p.eq_ignore_ascii_case(n))
    };
    let Expr::Column(c) = n else { return };
    let Some(q) = c.qualifier.as_deref() else {
        return;
    };
    // `f.r.x` keeps `f.r` as a qualified key
    let split = if spg_sql::namespace::is_qualified(q) {
        Some((
            spg_sql::namespace::schema_of(q),
            spg_sql::namespace::bare_of(q),
        ))
    } else {
        q.split_once('.')
    };
    let (base, field) = match split {
        // `f.r.x`
        Some((f, p)) if f.eq_ignore_ascii_case(routine) && free(f) => match param(p) {
            Some(p) => (p, Some(c.name.clone())),
            None => return,
        },
        Some(_) => return,
        // `f.r`
        None if q.eq_ignore_ascii_case(routine) && free(q) => match param(&c.name) {
            Some(p) => (p, None),
            None => return,
        },
        // `r.x`
        None if free(q) => match param(q) {
            Some(p) => (p, Some(c.name.clone())),
            None => return,
        },
        None => return,
    };
    if let Some(field) = &field {
        let written = match split {
            Some((f, p)) => alloc::vec![String::from(f), String::from(p)],
            None => alloc::vec![String::from(q)],
        };
        scope.fields.borrow_mut().push(FieldRef {
            param: params[base].clone(),
            field: field.clone(),
            written: written.into_iter().chain([field.clone()]).collect(),
        });
    }
    let Ok(at) = u16::try_from(base + 1) else {
        return;
    };
    let column = Expr::Placeholder(at);
    *n = match field {
        Some(field) => Expr::FieldAccess {
            base: Box::new(column),
            field,
        },
        None => column,
    };
}

impl crate::Engine {
    /// A field `CREATE FUNCTION` names on a parameter whose type has no
    /// such field, or no fields at all, is PostgreSQL 18.6's missing
    /// relation, the cursor on the first word of the reference.
    pub(crate) fn refuse_missing_fields(
        &self,
        s: &spg_sql::ast::CreateFunctionStatement,
        body: &str,
        fields: &[FieldRef],
    ) -> Result<(), EngineError> {
        for f in fields {
            let named = |a: &&spg_sql::ast::FunctionArg| {
                a.name
                    .as_deref()
                    .is_some_and(|n| n.eq_ignore_ascii_case(&f.param))
            };
            let Some(arg) = s.args.iter().find(named) else {
                continue;
            };
            let ty = match &arg.ty {
                spg_sql::ast::FunctionArgType::Typed(t) => alloc::format!("{t}"),
                spg_sql::ast::FunctionArgType::Raw(r) => r.clone(),
            };
            // a polymorphic parameter's fields are its call's
            if ty
                .trim()
                .get(..3)
                .is_some_and(|w| w.eq_ignore_ascii_case("any"))
            {
                continue;
            }
            let row = crate::plpgsql::row_type(self.active_catalog(), &ty);
            if row.is_some_and(|c| c.fields.iter().any(|(n, _)| *n == f.field)) {
                continue;
            }
            return Err(EngineError::Parse(spg_sql::parser::ParseError {
                message: alloc::format!("missing FROM-clause entry for table \"{}\"", f.param),
                token_pos: 0,
                body_pos: written_at(body, &f.written).and_then(|at| u32::try_from(at).ok()),
            }));
        }
        Ok(())
    }
}

/// Where `body` first writes the dotted words `path`.
fn written_at(body: &str, path: &[String]) -> Option<usize> {
    use spg_sql::lexer::Token;
    let (tokens, offsets) = spg_sql::lexer::tokenize_stored_with_offsets(body).ok()?;
    let len = path.len() * 2 - 1;
    let at = tokens.windows(len).position(|w| {
        w.iter().enumerate().all(|(i, t)| match (i % 2, t) {
            (1, Token::Dot) => true,
            (0, Token::Ident(s)) => s.eq_ignore_ascii_case(&path[i / 2]),
            _ => false,
        })
    })?;
    offsets.get(at).copied()
}
