//! A ZEROFILL column read as a string, in a MySQL session. Measured on MySQL
//! 9.7: the text of an `int(5) zerofill` holding 7 is `00007` wherever a
//! function takes it as a string (`concat(z)`, `length(z)` 5, `cast(z as
//! char)`, `z like '000%'`), and a value wider than the column stays whole;
//! where the number is taken (`z + 0`, `hex(z)`, `coalesce(z, 0)`) it is 7.
//! The padding is written into the statement before it is planned.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::Cell;

use spg_sql::ast::{
    CallSyntax, CastTarget, ColumnName, Cte, CteBody, Expr, Literal, OnConflictAction, SelectItem,
    SelectStatement, Statement, TableRef,
};
use spg_sql::lexer::Dialect;
use spg_storage::{Catalog, MysqlZerofill};

use crate::mysql_origins::Ctx;

/// Each ZEROFILL column `stmt` reads as a string, padded.
pub(crate) fn rewrite(stmt: &mut Statement, cat: &Catalog, dialect: Dialect) {
    let env = Env {
        cat,
        dialect,
        any: Cell::new(None),
    };
    let target = |table: &str, alias: &Option<String>| TableRef {
        name: String::from(table),
        alias: alias.clone(),
        ..TableRef::default()
    };
    match stmt {
        Statement::Select(s) => select(s, &env, &[], &[]),
        Statement::Explain(x) => rewrite(&mut x.inner, cat, dialect),
        Statement::CreateMaterializedView(m) if m.as_plain_table => {
            select(&mut m.body, &env, &[], &[]);
        }
        Statement::Insert(i) => {
            if let Some(q) = &mut i.select_source {
                select(q, &env, &[], &[]);
            }
            let none = Reads::new(&env, &[], &[]);
            i.rows.iter_mut().flatten().for_each(|e| none.rewrite(e));
            if let Some(OnConflictAction::Update { assignments, .. }) =
                i.on_conflict.as_mut().map(|c| &mut c.action)
            {
                let t = target(&i.table, &i.alias);
                let scope = [&t];
                let row = Reads::new(&env, &[], &scope);
                assignments.iter_mut().for_each(|(_, e)| row.rewrite(e));
            }
        }
        Statement::Update(u) => {
            let t = target(&u.table, &u.alias);
            let scope = [&t];
            let row = Reads::new(&env, &[], &scope);
            let order = u.order_limit.iter_mut().flat_map(|o| &mut o.order_by);
            (u.assignments.iter_mut().map(|(_, e)| e))
                .chain(u.where_.iter_mut())
                .chain(order.map(|o| &mut o.expr))
                .for_each(|e| row.rewrite(e));
        }
        Statement::Delete(d) => {
            let t = target(&d.table, &d.alias);
            let scope = [&t];
            let row = Reads::new(&env, &[], &scope);
            let order = d.order_limit.iter_mut().flat_map(|o| &mut o.order_by);
            (d.where_.iter_mut())
                .chain(order.map(|o| &mut o.expr))
                .for_each(|e| row.rewrite(e));
        }
        _ => {}
    }
}

/// What the whole statement shares: the catalog it runs against, and
/// whether any table of it has a ZEROFILL column at all. That is asked
/// once, at the first column read as a string, so a statement reading
/// none costs only the walk, and when no table has one no column is
/// traced to its source.
struct Env<'a> {
    cat: &'a Catalog,
    dialect: Dialect,
    any: Cell<Option<bool>>,
}

impl Env<'_> {
    fn any_zerofill(&self) -> bool {
        if let Some(any) = self.any.get() {
            return any;
        }
        let any = (self.cat.iter_tables())
            .flat_map(|t| &t.schema().columns)
            .any(|c| c.mysql.as_ref().is_some_and(|m| m.zerofill.is_some()));
        self.any.set(Some(any));
        any
    }
}

/// The FROM items a query reads, then those of the queries around it.
type Scope<'a> = [&'a TableRef];

fn select(s: &mut SelectStatement, env: &Env<'_>, outer_ctes: &[&Cte], outer: &Scope<'_>) {
    for i in 0..s.ctes.len() {
        let (before, rest) = s.ctes.split_at_mut(i);
        let (this, after) = rest.split_first_mut().expect("i < len");
        if let CteBody::Select(body) = &mut this.body {
            let seen: Vec<&Cte> = (before.iter().chain(after.iter()))
                .chain(outer_ctes.iter().copied())
                .collect();
            select(body, env, &seen, outer);
        }
    }
    let ctes: Vec<&Cte> = s.ctes.iter().chain(outer_ctes.iter().copied()).collect();
    for (_, arm) in &mut s.unions {
        select(arm, env, &ctes, outer);
    }
    if let Some(from) = &mut s.from {
        let tables =
            core::iter::once(&mut from.primary).chain(from.joins.iter_mut().map(|j| &mut j.table));
        for q in tables.filter_map(|t| t.lateral_subquery.as_deref_mut()) {
            select(q, env, &ctes, outer);
        }
    }
    // the ON clauses leave the FROM while its items are read
    let mut ons: Vec<Option<Expr>> = (s.from.iter_mut())
        .flat_map(|f| f.joins.iter_mut().map(|j| j.on.take()))
        .collect();
    let here: Vec<&TableRef> = (s.from.iter())
        .flat_map(|f| core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)))
        .chain(outer.iter().copied())
        .collect();
    let reads = Reads::new(env, &ctes, &here);
    let items = s.items.iter_mut().filter_map(|i| match i {
        SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    });
    let clauses = (s.where_.iter_mut())
        .chain(s.group_by.iter_mut().flatten())
        .chain(s.order_by.iter_mut().map(|o| &mut o.expr))
        .chain(ons.iter_mut().flatten());
    for e in items.chain(clauses) {
        reads.rewrite(e);
    }
    // a name in HAVING reads the select item it aliases before a column,
    // unless the query groups by that column
    let grouped = |a: &str| {
        (s.group_by.iter().flatten())
            .any(|g| matches!(g, Expr::Column(c) if c.name.eq_ignore_ascii_case(a)))
    };
    let aliases: Vec<&str> = (s.items.iter())
        .filter_map(|i| match i {
            SelectItem::Expr { alias, .. } => alias.as_deref(),
            _ => None,
        })
        .filter(|a| !grouped(a))
        .collect();
    let having = Reads {
        aliases: &aliases,
        ..reads
    };
    s.having.iter_mut().for_each(|e| having.rewrite(e));
    let joins = s.from.iter_mut().flat_map(|f| f.joins.iter_mut());
    for (j, on) in joins.zip(ons) {
        j.on = on;
    }
}

#[derive(Clone, Copy)]
struct Reads<'a> {
    env: &'a Env<'a>,
    ctes: &'a [&'a Cte],
    scope: &'a Scope<'a>,
    /// Names that read a select item, not a column.
    aliases: &'a [&'a str],
}

impl<'a> Reads<'a> {
    fn new(env: &'a Env<'a>, ctes: &'a [&'a Cte], scope: &'a Scope<'a>) -> Self {
        Reads {
            env,
            ctes,
            scope,
            aliases: &[],
        }
    }

    fn rewrite(&self, e: &mut Expr) {
        // what is padded is not walked again, or its own cast would be padded
        crate::expr_analysis::rewrite_nodes_mut(e, &mut |n| {
            match n {
                Expr::FunctionCall { name, args, .. } => {
                    let name = name.to_ascii_lowercase();
                    for (i, a) in args.iter_mut().enumerate() {
                        self.read(a, string_arg(&name, i));
                    }
                }
                Expr::Cast { expr, target } => {
                    let text = to_string(target);
                    self.read(expr, text);
                }
                Expr::Like { expr, pattern, .. } => {
                    self.read(expr, true);
                    self.read(pattern, true);
                }
                Expr::ScalarSubquery(q) | Expr::Exists { subquery: q, .. } => self.nested(q),
                Expr::InSubquery { expr, subquery, .. } => {
                    self.rewrite(expr);
                    self.nested(subquery);
                }
                _ => return false,
            }
            true
        });
    }

    /// `e`, padded when it is a ZEROFILL column read as a string.
    fn read(&self, e: &mut Expr, as_string: bool) {
        if !(as_string && self.pad(e)) {
            self.rewrite(e);
        }
    }

    fn nested(&self, q: &mut SelectStatement) {
        select(q, self.env, self.ctes, self.scope);
    }

    /// `e`, a ZEROFILL column, as its padded text; whether it was one.
    fn pad(&self, e: &mut Expr) -> bool {
        let Some(z) = (match e {
            Expr::Column(c) => self.zerofill(c),
            _ => None,
        }) else {
            return false;
        };
        let col = core::mem::replace(e, Expr::Literal(Literal::Null));
        *e = padded(col, z);
        true
    }

    fn zerofill(&self, c: &ColumnName) -> Option<MysqlZerofill> {
        let aliased =
            c.qualifier.is_none() && (self.aliases.iter()).any(|a| a.eq_ignore_ascii_case(&c.name));
        if aliased || !self.env.any_zerofill() {
            return None;
        }
        let cx = Ctx {
            cat: self.env.cat,
            db: "",
            dialect: self.env.dialect,
            ctes: self.ctes,
            connection: crate::collate::MYSQL_DEFAULT_CONNECTION_COLLATION,
        };
        crate::mysql_origins::column(c, self.scope, &cx, 0)?.zerofill
    }
}

/// `lpad(t, greatest(width, char_length(t)), '0')` over the column's text `t`,
/// a `FLOAT(m,d)`'s at its `d` places.
fn padded(col: Expr, z: MysqlZerofill) -> Expr {
    let text = || {
        let read = match z.places {
            Some(d) => cast(
                col.clone(),
                CastTarget::Named(alloc::format!("decimal({},{d})", z.width)),
            ),
            None => col.clone(),
        };
        cast(read, CastTarget::Text)
    };
    let width = Expr::Literal(Literal::Integer(i64::from(z.width)));
    let wide = call("greatest", vec![width, call("char_length", vec![text()])]);
    call(
        "lpad",
        vec![text(), wide, Expr::Literal(Literal::String("0".into()))],
    )
}

fn cast(e: Expr, target: CastTarget) -> Expr {
    Expr::Cast {
        expr: Box::new(e),
        target,
    }
}

fn call(name: &str, args: Vec<Expr>) -> Expr {
    Expr::FunctionCall {
        syntax: CallSyntax::Written,
        name: String::from(name),
        args,
    }
}

/// A cast whose result is a string, which reads its operand as one.
fn to_string(target: &CastTarget) -> bool {
    match target {
        CastTarget::Text => true,
        CastTarget::Named(n) => {
            let base = n.split('(').next().unwrap_or("").trim();
            [
                "char",
                "varchar",
                "nchar",
                "character",
                "binary",
                "varbinary",
            ]
            .iter()
            .any(|t| base.eq_ignore_ascii_case(t))
        }
        _ => false,
    }
}

/// Whether argument `i` of function `name` is read as a string.
fn string_arg(name: &str, i: usize) -> bool {
    match name {
        "concat" | "concat_ws" | "group_concat" | "strcmp" | "replace" | "instr" | "upper"
        | "ucase" | "lower" | "lcase" | "length" | "octet_length" | "char_length"
        | "character_length" | "bit_length" | "reverse" | "trim" | "btrim" | "ltrim" | "rtrim"
        | "quote" | "ascii" | "ord" | "soundex" | "md5" | "sha" | "sha1" | "to_base64" => true,
        "lpad" | "rpad" => i == 0 || i == 2,
        "substr" | "substring" | "mid" | "left" | "right" | "repeat" | "sha2" => i == 0,
        "substring_index" | "locate" => i <= 1,
        "insert" => i == 0 || i == 3,
        "elt" => i > 0,
        _ => false,
    }
}
