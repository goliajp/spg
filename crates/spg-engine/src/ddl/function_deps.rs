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

mod take;

enum Dependent {
    Relation(String),
    Default(String, String),
    Check(String, String),
    Index(String, String),
    Cast(String, String),
    Operator(spg_storage::OperatorKey),
    EventTrigger(String),
    Trigger(String, String),
    /// a routine whose SQL-standard body calls the function, with what
    /// depends on the routine
    Routine(String, Vec<Dependent>),
}

/// What depends on a function, and how to take it.
#[derive(Default)]
pub(crate) struct FunctionDeps {
    /// each dependent, and the object it depends on
    pub(crate) told: Vec<(String, String)>,
    deps: Vec<Dependent>,
}

impl FunctionDeps {
    /// The DETAIL lines PostgreSQL 18.6 gives the dependents.
    pub(crate) fn lines(&self) -> Vec<String> {
        let line = |(d, on): &(String, String)| alloc::format!("{d} depends on {on}");
        self.told.iter().map(line).collect()
    }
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

    /// `f(integer)` for function `fkey`, bare when the path reaches this
    /// very function by its name.
    fn function_shown(&self, f: &spg_storage::FunctionDef, fkey: &str) -> String {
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
        let args = crate::system_catalog::canonical_arg_types(&f.args_repr);
        alloc::format!("{name}({args})")
    }

    /// What depends on function `fkey`, each dependent as a dependency
    /// line names it with the object it depends on. A routine whose body
    /// calls it brings what depends on that routine; `seen` holds the
    /// routines already walked.
    pub(crate) fn function_dependents(&self, fkey: &str, seen: &mut Vec<String>) -> FunctionDeps {
        let mut out = FunctionDeps::default();
        let Some(f) = self.active_catalog().functions().get(fkey) else {
            return out;
        };
        let on = alloc::format!("function {}", self.function_shown(f, fkey));
        let cat = self.active_catalog();
        let display_key = |k: &str| super::shown_relation(cat, k);
        for (r, shown) in self.routines_calling(fkey) {
            if seen.contains(&r) {
                continue;
            }
            seen.push(r.clone());
            out.told.push((shown, on.clone()));
            let inner = self.function_dependents(&r, seen);
            out.told.extend(inner.told);
            out.deps.push(Dependent::Routine(r, inner.deps));
        }
        let mut relations = Vec::new();
        for view in self.views_calling_function(fkey) {
            let kind = self.relation_kind(&view);
            out.told
                .push((alloc::format!("{kind} {}", display_key(&view)), on.clone()));
            for (dep, of) in self.dependent_views(&view) {
                let (dk, ok) = (self.relation_kind(&dep), self.relation_kind(&of));
                let (d, o) = (display_key(&dep), display_key(&of));
                out.told
                    .push((alloc::format!("{dk} {d}"), alloc::format!("{ok} {o}")));
                relations.push(Dependent::Relation(dep));
            }
            relations.insert(0, Dependent::Relation(view));
        }
        out.deps.extend(relations);
        let mut tell = |what: String, d: Dependent| {
            out.told.push((what, on.clone()));
            out.deps.push(d);
        };
        for d in self.table_parts_calling(fkey) {
            let what = match &d {
                Dependent::Default(t, c) => {
                    alloc::format!("default value for column {c} of table {}", display_key(t))
                }
                Dependent::Check(t, n) => {
                    alloc::format!("constraint {n} on table {}", display_key(t))
                }
                Dependent::Index(_, n) => alloc::format!("index {n}"),
                _ => continue,
            };
            tell(what, d);
        }
        for (s, t) in self.casts_calling(fkey) {
            let name = crate::user_casts::cast_shown(cat, &s, &t);
            tell(alloc::format!("cast {name}"), Dependent::Cast(s, t));
        }
        for k in self.operators_calling(fkey) {
            let name = crate::user_operators::signature(cat, &k);
            tell(alloc::format!("operator {name}"), Dependent::Operator(k));
        }
        for name in self.event_triggers_calling(fkey) {
            tell(
                alloc::format!("event trigger {name}"),
                Dependent::EventTrigger(name),
            );
        }
        for (name, table) in self.triggers_calling(fkey) {
            let what = alloc::format!("trigger {name} on table {}", display_key(&table));
            tell(what, Dependent::Trigger(name, table));
        }
        out
    }

    /// `told` with what depends on each of `routines` (its key, how a line
    /// names it, and what is found) listed after the routine's own line;
    /// the routines going together are not each other's dependents.
    pub(crate) fn with_routine_dependents(
        &self,
        told: Vec<(String, String)>,
        routines: &mut [(String, String, FunctionDeps)],
    ) -> Vec<(String, String)> {
        let mut seen: Vec<String> = routines.iter().map(|(f, ..)| f.clone()).collect();
        let mut out = Vec::new();
        for (d, on) in told {
            let at = routines.iter().position(|(_, shown, _)| *shown == d);
            out.push((d, on));
            if let Some(at) = at {
                let deps = self.function_dependents(&routines[at].0, &mut seen);
                out.extend(deps.told.iter().cloned());
                routines[at].2 = deps;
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
        let shown = self.function_shown(f, fkey);
        let found = self.function_dependents(fkey, &mut alloc::vec![String::from(fkey)]);
        if found.told.is_empty() {
            return Ok(());
        }
        if !cascade {
            return Err(EngineError::Unsupported(alloc::format!(
                "cannot drop function {shown} because other objects depend on it\nDETAIL:  {}\n\
                 HINT:  Use DROP ... CASCADE to drop the dependent objects too.",
                found.lines().join("\n")
            )));
        }
        let told: Vec<String> = found.told.iter().map(|(d, _)| d.clone()).collect();
        self.notice_dropped(&told);
        self.take_function_dependents(found.deps)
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
