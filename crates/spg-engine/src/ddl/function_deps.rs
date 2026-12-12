//! What depends on a function, for `DROP FUNCTION`: the routines and
//! aggregates that call it, the views and materialized views that call it,
//! and the column defaults, stored generated columns, CHECK constraints,
//! domain CHECKs and indexes (by a key expression or the predicate) that
//! call it, with what depends on each in turn. PostgreSQL 18.6 refuses the
//! drop under RESTRICT, naming each, and takes them under CASCADE.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Expr;

use crate::{Engine, EngineError};

mod take;
mod walk;

pub(crate) use walk::Walk;

/// An object a DROP reaches through what it depends on.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Dependent {
    Relation(String),
    Default(String, String),
    Check(String, String),
    /// a stored generated column, by its table and name
    Generated(String, String),
    /// a domain's CHECK, by the domain and the constraint's name
    DomainCheck(String, String),
    Index(String, String),
    Cast(String, String),
    Operator(spg_storage::OperatorKey),
    EventTrigger(String),
    Trigger(String, String),
    /// a routine, by its key
    Routine(String),
    /// an aggregate, by its key
    Aggregate(String),
    /// a column, composite field or domain using a relation's row type
    TypeUse(spg_storage::TypeUse),
}

impl Dependent {
    /// Whether both are one object: a generated column is also a use of its type.
    fn is(&self, other: &Self) -> bool {
        fn column(d: &Dependent) -> Option<(&String, &String)> {
            match d {
                Dependent::Generated(t, c)
                | Dependent::TypeUse(spg_storage::TypeUse::Column {
                    table: t,
                    column: c,
                }) => Some((t, c)),
                _ => None,
            }
        }
        self == other || column(self).is_some_and(|k| column(other) == Some(k))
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

    /// Whether the stored expression `text` (a default, CHECK or index
    /// expression) calls `fkey`, its names bound as [`stored_call_target`]
    /// binds them, whatever the session's path.
    pub(crate) fn text_calls(&self, text: &str, fkey: &str) -> bool {
        self.table_text_calls(text, &[], fkey)
    }

    /// [`Engine::text_calls`] for an expression stored on a table whose
    /// columns are `cols`, which type the arguments it passes.
    fn table_text_calls(&self, text: &str, cols: &[spg_storage::ColumnSchema], fkey: &str) -> bool {
        let Ok(e) = spg_sql::parser::parse_expression(text) else {
            return false;
        };
        let cat = self.active_catalog();
        let mut hit = false;
        crate::describe::walk_expr(&e, &mut |x| {
            if let Expr::FunctionCall { name, args, .. } = x {
                hit |= stored_call_target(cat, name, args, cols).is_some_and(|f| {
                    spg_storage::function_signature_key(&f.name, &f.args_repr) == fkey
                });
            }
        });
        hit
    }

    /// The defaults, generated columns, CHECK constraints and indexes
    /// calling `fkey`, table by table.
    fn table_parts_calling(&self, fkey: &str) -> Vec<Dependent> {
        let cat = self.active_catalog();
        let mut out = Vec::new();
        // another database's tables call its own functions
        for key in cat.table_names() {
            let Some(t) = cat.get(&key).filter(|_| cat.in_current_database(&key)) else {
                continue;
            };
            let cols = &t.schema().columns;
            // the columns share the table's place in the walk's order, which
            // reverses them: last first, to be listed in column order
            for c in cols.iter().rev() {
                let calls = |x: &Option<String>| {
                    x.as_deref()
                        .is_some_and(|x| self.table_text_calls(x, cols, fkey))
                };
                if calls(&c.default_text) {
                    out.push(Dependent::Default(key.clone(), c.name.clone()));
                } else if calls(&c.generated_stored_expr) {
                    out.push(Dependent::Generated(key.clone(), c.name.clone()));
                }
            }
            let checks = &t.schema().checks;
            let names = crate::system_catalog::pg_check_connames(t, &key, checks);
            for (c, n) in checks.iter().zip(names) {
                if self.table_text_calls(&c.expr, cols, fkey) {
                    out.push(Dependent::Check(key.clone(), n));
                }
            }
            for i in t.indices() {
                let parts =
                    (0..=i.extra_column_positions.len()).filter_map(|n| i.part_expression(n));
                if parts
                    .chain(i.partial_predicate.as_deref())
                    .any(|x| self.table_text_calls(x, cols, fkey))
                {
                    out.push(Dependent::Index(key.clone(), i.name.clone()));
                }
            }
        }
        out
    }

    /// The domain CHECKs calling `fkey`, each by its domain and name.
    fn domain_checks_calling(&self, fkey: &str) -> Vec<(String, String)> {
        let cat = self.active_catalog();
        let mut out = Vec::new();
        // the listing holds this database's domains alone
        for (key, d) in cat.domain_types().iter() {
            let value = [spg_storage::ColumnSchema::new("value", d.base_type, true)];
            for c in &d.checks {
                if self.table_text_calls(&c.expr, &value, fkey) {
                    out.push((key.clone(), c.name.clone()));
                }
            }
        }
        out
    }

    /// Refuse to drop the functions `keys` while anything else depends on
    /// one, or under CASCADE take what does. The functions named are one
    /// set: none is another's dependent.
    pub(crate) fn drop_functions_dependents(
        &mut self,
        keys: &[String],
        cascade: bool,
    ) -> Result<(), EngineError> {
        let named: Vec<Dependent> = keys.iter().cloned().map(Dependent::Routine).collect();
        let bodies = crate::ddl::body_collations::BodyIndex::of(self.active_catalog());
        let mut walk = Walk::named(bodies, named.iter().cloned());
        for d in &named {
            let on = self.dependent_shown(d);
            self.walk_from(d, &on, &mut walk);
        }
        if walk.is_empty() {
            return Ok(());
        }
        if !cascade {
            let (what, them) = match named.as_slice() {
                [one] => (self.dependent_shown(one), "it"),
                _ => (String::from("desired object(s)"), "them"),
            };
            return Err(EngineError::Unsupported(alloc::format!(
                "cannot drop {what} because other objects depend on {them}\nDETAIL:  {}\n\
                 HINT:  Use DROP ... CASCADE to drop the dependent objects too.",
                walk.lines().join("\n")
            )));
        }
        self.notice_dropped(&walk.dropped());
        self.take_dependents(walk.into_deps())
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
    call_reaches_written(cat, &name.to_ascii_lowercase(), args, cols, fkey)
}

/// [`call_reaches`] for a name as a stored body binds it, its quoted case
/// kept: `"MySchema".f`.
pub(crate) fn call_reaches_written(
    cat: &spg_storage::Catalog,
    name: &str,
    args: &[Expr],
    cols: &[spg_storage::ColumnSchema],
    fkey: &str,
) -> bool {
    call_target(cat, name, args, cols)
        .is_some_and(|f| spg_storage::function_signature_key(&f.name, &f.args_repr) == fkey)
}

/// The user function the call `name(args)` reaches on the path, its
/// columns typed by `cols`: the one declared with that many parameters, or
/// when none is, the one that takes that many (its defaults and a VARIADIC
/// parameter counted); among several, the one declared with the arguments'
/// own types, else the one PostgreSQL 18.6 ranks first for them, and none
/// when an argument has no type of its own.
pub(crate) fn call_target<'c>(
    cat: &'c spg_storage::Catalog,
    name: &str,
    args: &[Expr],
    cols: &[spg_storage::ColumnSchema],
) -> Option<&'c spg_storage::FunctionDef> {
    crate::bump_counter!(crate::cost_counters::BODY_CALL_RESOLUTIONS);
    let all = cat.functions_on_path(name);
    let declared = |f: &spg_storage::FunctionDef| {
        spg_storage::signature::identity_types(&f.args_repr).len() == args.len()
    };
    // f(int) answers f(a) before f(text, int DEFAULT 0) is counted
    let exact: Vec<_> = all.iter().copied().filter(|f| declared(f)).collect();
    let candidates: Vec<_> = if exact.is_empty() {
        let takes = |f: &&spg_storage::FunctionDef| crate::routine_defaults::takes(f, args.len());
        all.into_iter().filter(takes).collect()
    } else {
        exact
    };
    match candidates.as_slice() {
        [] => None,
        [one] => Some(one),
        // an untyped `$1` describes as text: among several it binds nothing
        many if !args.iter().all(|a| typed(a, cols)) => None,
        many => (many.iter().copied())
            .find(|f| {
                let declared = spg_storage::signature::identity_types(&f.args_repr);
                declared.iter().zip(args).all(|(d, a)| {
                    let dt = crate::conversions::type_name_to_data_type(d);
                    dt.is_some() && crate::describe::describe_expr_type(a, cols) == dt
                })
            })
            .or_else(|| crate::default_text::user_call_args::reached_over(cat, name, args, cols)),
    }
}

/// The user function a call in stored text reaches. A stored default,
/// CHECK, index expression or view body writes another schema's function
/// qualified and `public`'s or a built-in bare, so a bare name is looked up
/// in `public` after the built-ins, never on the session's path; overloads
/// are told apart by the arguments' types as a call is resolved.
pub(crate) fn stored_call_target<'c>(
    cat: &'c spg_storage::Catalog,
    name: &str,
    args: &[Expr],
    cols: &[spg_storage::ColumnSchema],
) -> Option<&'c spg_storage::FunctionDef> {
    use crate::default_text::user_resolve::Reached;
    let target = || match crate::default_text::user_call_args::reach(cat, name, args, cols) {
        Some((_, Ok(Reached::User(f, _)))) => Some(f),
        Some((_, Ok(_))) => None,
        _ => call_target(cat, name, args, cols),
    };
    #[cfg(feature = "std")]
    {
        let public = alloc::vec![String::from(spg_sql::namespace::PUBLIC)];
        spg_storage::name_context::with_search_path_at(public, (None, None, Vec::new()), target)
    }
    #[cfg(not(feature = "std"))]
    target()
}

/// Whether `a` has a type of its own to rank overloads by.
fn typed(a: &Expr, cols: &[spg_storage::ColumnSchema]) -> bool {
    !matches!(a, Expr::Placeholder(_)) && crate::describe::describe_expr_type(a, cols).is_some()
}
