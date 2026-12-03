//! What depends on a function, for `DROP FUNCTION`: the views and
//! materialized views that call it and the views that read those, and the
//! column defaults, CHECK constraints and expression indexes that call it.
//! PostgreSQL 18.6 refuses the drop under RESTRICT, naming each, and takes
//! them under CASCADE.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Expr;
use spg_sql::namespace::{bare_of, schema_of};

use crate::{Engine, EngineError};

enum Dependent {
    Relation(String),
    Default(String, String),
    Check(String, String),
    Index(String, String),
    Cast(String, String),
    Operator(spg_storage::OperatorKey),
    EventTrigger(String),
    Trigger(String, String),
}

impl Engine {
    /// Whether the call `name(args)` resolves to the function keyed
    /// `fkey`: the one overload of that arity, or among several the one
    /// whose declared types are the arguments' own. A call whose argument
    /// types are not settled resolves to none of several.
    pub(crate) fn call_resolves_to(&self, name: &str, args: &[Expr], fkey: &str) -> bool {
        call_reaches(self.active_catalog(), name, args, &[], fkey)
    }

    fn calls(&self, e: &Expr, fkey: &str) -> bool {
        let mut hit = false;
        crate::describe::walk_expr(e, &mut |x| {
            if let Expr::FunctionCall { name, args, .. } = x {
                hit |= self.call_resolves_to(name, args, fkey);
            }
        });
        hit
    }

    /// The triggers whose function is `fkey`: each one's name and table.
    pub(crate) fn triggers_calling(&self, fkey: &str) -> Vec<(String, String)> {
        let cat = self.active_catalog();
        let key = |g: &spg_storage::FunctionDef| {
            spg_storage::function_signature_key(&g.name, &g.args_repr)
        };
        (cat.triggers().iter())
            .filter(|t| {
                cat.functions_named(&t.function)
                    .first()
                    .is_some_and(|f| key(f) == fkey)
            })
            .map(|t| (t.name.clone(), t.table.clone()))
            .collect()
    }

    pub(crate) fn text_calls(&self, text: &str, fkey: &str) -> bool {
        spg_sql::parser::parse_expression(text).is_ok_and(|e| self.calls(&e, fkey))
    }

    /// The defaults, CHECK constraints and expression indexes calling
    /// `fkey`, table by table.
    fn table_parts_calling(&self, fkey: &str) -> Vec<Dependent> {
        let cat = self.active_catalog();
        let mut out = Vec::new();
        // another database's tables call its own functions
        for key in cat.table_names() {
            let Some(t) = cat.get(&key).filter(|_| cat.in_current_database(&key)) else {
                continue;
            };
            for c in &t.schema().columns {
                if c.default_text
                    .as_deref()
                    .is_some_and(|d| self.text_calls(d, fkey))
                {
                    out.push(Dependent::Default(key.clone(), c.name.clone()));
                }
            }
            let checks = &t.schema().checks;
            let names = crate::system_catalog::pg_check_connames(t, &key, checks);
            for (c, n) in checks.iter().zip(names) {
                if self.text_calls(&c.expr, fkey) {
                    out.push(Dependent::Check(key.clone(), n));
                }
            }
            for i in t.indices() {
                if i.expression
                    .as_deref()
                    .is_some_and(|x| self.text_calls(x, fkey))
                {
                    out.push(Dependent::Index(key.clone(), i.name.clone()));
                }
            }
        }
        out
    }

    /// Refuse to drop function `fkey` while anything depends on it, or
    /// under CASCADE take what does.
    pub(crate) fn drop_function_dependents(
        &mut self,
        fkey: &str,
        cascade: bool,
    ) -> Result<(), EngineError> {
        let Some(f) = self.active_catalog().functions().get(fkey) else {
            return Ok(());
        };
        // bare when the path reaches this very function by its name
        let cat = self.active_catalog();
        let bare = bare_of(&f.name);
        let key = |g: &spg_storage::FunctionDef| {
            spg_storage::function_signature_key(&g.name, &g.args_repr)
        };
        let name = if cat.functions_on_path(bare).iter().any(|g| key(g) == fkey) {
            String::from(bare)
        } else {
            alloc::format!("{}.{bare}", schema_of(&f.name))
        };
        let shown = alloc::format!(
            "{name}({})",
            crate::system_catalog::canonical_arg_types(&f.args_repr)
        );
        let display_key = |k: &str| super::shown_relation(cat, k);
        let mut deps: Vec<Dependent> = Vec::new();
        let (mut detail, mut listed) = (Vec::new(), Vec::new());
        for view in self.views_calling_function(fkey) {
            let kind = self.relation_kind(&view);
            detail.push(alloc::format!(
                "{kind} {} depends on function {shown}",
                display_key(&view)
            ));
            listed.push((kind, display_key(&view)));
            for (dep, on) in self.dependent_views(&view) {
                let (dk, ok) = (self.relation_kind(&dep), self.relation_kind(&on));
                let (d, o) = (display_key(&dep), display_key(&on));
                detail.push(alloc::format!("{dk} {d} depends on {ok} {o}"));
                listed.push((dk, d));
                deps.push(Dependent::Relation(dep));
            }
            deps.insert(0, Dependent::Relation(view));
        }
        for d in self.table_parts_calling(fkey) {
            let (kind, name) = match &d {
                Dependent::Default(t, c) => (
                    "default value",
                    alloc::format!("for column {c} of table {}", display_key(t)),
                ),
                Dependent::Check(t, n) => (
                    "constraint",
                    alloc::format!("{n} on table {}", display_key(t)),
                ),
                Dependent::Index(_, n) => ("index", n.clone()),
                Dependent::Relation(_)
                | Dependent::Cast(..)
                | Dependent::Operator(_)
                | Dependent::EventTrigger(_)
                | Dependent::Trigger(..) => continue,
            };
            detail.push(alloc::format!("{kind} {name} depends on function {shown}"));
            listed.push((kind, name));
            deps.push(d);
        }
        for (s, t) in self.casts_calling(fkey) {
            let name = crate::user_casts::cast_shown(self.active_catalog(), &s, &t);
            detail.push(alloc::format!("cast {name} depends on function {shown}"));
            listed.push(("cast", name));
            deps.push(Dependent::Cast(s, t));
        }
        for k in self.operators_calling(fkey) {
            let name = crate::user_operators::signature(self.active_catalog(), &k);
            detail.push(alloc::format!(
                "operator {name} depends on function {shown}"
            ));
            listed.push(("operator", name));
            deps.push(Dependent::Operator(k));
        }
        for name in self.event_triggers_calling(fkey) {
            detail.push(alloc::format!(
                "event trigger {name} depends on function {shown}"
            ));
            listed.push(("event trigger", name.clone()));
            deps.push(Dependent::EventTrigger(name));
        }
        for (name, table) in self.triggers_calling(fkey) {
            let on = alloc::format!("{name} on table {}", display_key(&table));
            detail.push(alloc::format!("trigger {on} depends on function {shown}"));
            listed.push(("trigger", on));
            deps.push(Dependent::Trigger(name, table));
        }
        if detail.is_empty() {
            return Ok(());
        }
        if !cascade {
            return Err(EngineError::Unsupported(alloc::format!(
                "cannot drop function {shown} because other objects depend on it\nDETAIL:  {}\n\
                 HINT:  Use DROP ... CASCADE to drop the dependent objects too.",
                detail.join("\n")
            )));
        }
        self.notice_cascade(&listed);
        // the views that read others go first
        for d in deps.iter().rev() {
            if let Dependent::Relation(key) = d {
                self.drop_relation_key(key);
            }
        }
        for d in deps {
            match d {
                Dependent::Default(t, c) => self.alter_column_drop_default(&t, c)?,
                Dependent::Check(t, n) => self.alter_drop_foreign_key(&t, n, false)?,
                Dependent::Index(t, n) => {
                    self.exec_drop_index(n, false, Some(t))?;
                }
                Dependent::Cast(s, t) => {
                    self.active_catalog_mut().drop_user_cast(&s, &t);
                }
                Dependent::Operator(k) => {
                    self.active_catalog_mut().drop_user_operator(&k);
                }
                Dependent::EventTrigger(name) => {
                    self.active_catalog_mut().drop_event_trigger(&name);
                }
                Dependent::Trigger(name, table) => {
                    self.active_catalog_mut().drop_trigger(&name, &table);
                }
                Dependent::Relation(_) => {}
            }
        }
        Ok(())
    }
}

/// Whether the call `name(args)`, its columns typed by `cols`, resolves in
/// `cat` to the function keyed `fkey`, as [`Engine::call_resolves_to`].
pub(crate) fn call_reaches(
    cat: &spg_storage::Catalog,
    name: &str,
    args: &[Expr],
    cols: &[spg_storage::ColumnSchema],
    fkey: &str,
) -> bool {
    let arity = |f: &&spg_storage::FunctionDef| {
        spg_storage::signature::identity_types(&f.args_repr).len() == args.len()
    };
    let all = cat.functions_on_path(&name.to_ascii_lowercase());
    let candidates: Vec<_> = all.iter().copied().filter(arity).collect();
    let key =
        |f: &spg_storage::FunctionDef| spg_storage::function_signature_key(&f.name, &f.args_repr);
    match candidates.as_slice() {
        [] => false,
        [one] => key(one) == fkey,
        many => many.iter().any(|f| {
            let declared = spg_storage::signature::identity_types(&f.args_repr);
            key(f) == fkey
                && declared.iter().zip(args).all(|(d, a)| {
                    let dt = crate::conversions::type_name_to_data_type(d);
                    dt.is_some() && crate::describe::describe_expr_type(a, cols) == dt
                })
        }),
    }
}
