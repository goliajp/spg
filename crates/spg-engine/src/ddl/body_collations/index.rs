//! What each SQL-standard routine body names, read once per DROP: the
//! relations it reads, the functions it calls and the user types its
//! values are of. A body is bound when its routine is made (a user
//! function, type or relation kept with its schema), so only a qualified
//! name is a user object; a bare one reached a built-in then, whatever
//! the search path reaches now, as PostgreSQL 18.6 records it.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{BodyForm, CastTarget, Expr, Literal};
use spg_sql::namespace::{is_qualified, key_from_text, written_key};
use spg_storage::{Catalog, FunctionDef};

use super::scope::{reads_relation, unbound_qualifiers};
use crate::statement_calls::Seen;

/// One routine's body, by what it names.
struct Body {
    key: String,
    /// each relation read, as its written key
    reads: Vec<String>,
    /// each bound call, its name and arguments
    calls: Vec<(String, Vec<Expr>)>,
    /// each user type a value is of, and whether the value is its array
    types: Vec<(String, bool)>,
    /// each name a column is read through, `x` of `x.a` or `(x).a`
    fields: Vec<String>,
    /// the statements, as parsed
    stmts: Vec<spg_sql::ast::Statement>,
}

/// What one body names, as [`BodyIndex::each`] lends it.
pub(crate) struct BodyNames<'s> {
    pub(crate) key: &'s str,
    pub(crate) reads: &'s [String],
    pub(crate) calls: &'s [(String, Vec<Expr>)],
    pub(crate) types: &'s [(String, bool)],
    pub(crate) stmts: &'s [spg_sql::ast::Statement],
}

impl BodyNames<'_> {
    /// The functions the body's calls reach, each call resolved once.
    pub(crate) fn called<'c>(&self, cat: &'c Catalog) -> Vec<&'c FunctionDef> {
        (self.calls.iter())
            .filter_map(|(n, a)| crate::ddl::function_deps::call_target(cat, n, a, &[]))
            .collect()
    }
}

/// The SQL-standard bodies, each read once.
pub(crate) struct BodyIndex {
    bodies: Vec<Body>,
}

impl BodyIndex {
    /// The bodies of the session's database.
    pub(crate) fn of(cat: &Catalog) -> Self {
        Self::read_all(cat, true)
    }

    /// The bodies of every database, for what a run's end takes.
    pub(crate) fn everywhere(cat: &Catalog) -> Self {
        Self::read_all(cat, false)
    }

    fn read_all(cat: &Catalog, here: bool) -> Self {
        // a database with no standard body parses nothing
        let standard = (cat.functions().iter())
            .filter(|(k, _)| !here || cat.in_current_database(k))
            .filter(|(_, f)| f.language.eq_ignore_ascii_case("sql"))
            .filter(|(_, f)| f.body_form.is_some_and(BodyForm::is_standard));
        let bodies = standard.filter_map(|(k, f)| read(cat, k, f)).collect();
        Self { bodies }
    }

    /// The bodies of routines still in `cat`, the first made first.
    fn live<'s>(&'s self, cat: &'s Catalog) -> impl Iterator<Item = &'s Body> {
        self.bodies
            .iter()
            .filter(|b| cat.functions().contains_key(&b.key))
    }

    /// Each live body: its routine's key, the relations it reads, its bound
    /// calls and the user types it holds a value of.
    pub(crate) fn each<'s>(&'s self, cat: &'s Catalog) -> impl Iterator<Item = BodyNames<'s>> {
        (self.live(cat)).map(|b| BodyNames {
            key: &b.key,
            reads: &b.reads,
            calls: &b.calls,
            types: &b.types,
            stmts: &b.stmts,
        })
    }

    /// The routines whose body reads a relation `named` picks out.
    pub(crate) fn reading(&self, cat: &Catalog, named: &dyn Fn(&str) -> bool) -> Vec<String> {
        (self.live(cat))
            .filter(|b| b.reads.iter().any(|r| named(r)))
            .map(|b| b.key.clone())
            .collect()
    }

    /// The routines other than `fkey` whose body has a call `reaches`.
    pub(crate) fn calling(
        &self,
        cat: &Catalog,
        fkey: &str,
        reaches: &dyn Fn(&str, &[Expr]) -> bool,
    ) -> Vec<String> {
        (self.live(cat))
            .filter(|b| b.key != fkey && b.calls.iter().any(|(n, a)| reaches(n, a)))
            .map(|b| b.key.clone())
            .collect()
    }

    /// The routines whose body reads a column of a parameter of row type
    /// `shown`, as a signature names the type.
    pub(crate) fn reading_fields(&self, cat: &Catalog, shown: &str) -> Vec<String> {
        (self.live(cat))
            .filter(|b| {
                let params = parameters(&cat.functions()[&b.key].args_repr);
                params.iter().any(|(name, ty)| {
                    ty.eq_ignore_ascii_case(shown)
                        && b.fields.iter().any(|f| f.eq_ignore_ascii_case(name))
                })
            })
            .map(|b| b.key.clone())
            .collect()
    }

    /// The routines whose body holds a value of user type `key`, each
    /// with whether every such value is its array.
    pub(crate) fn using_type(&self, cat: &Catalog, key: &str) -> Vec<(String, bool)> {
        (self.live(cat))
            .filter_map(|b| {
                let array = b.types.iter().filter(|(t, _)| t == key).map(|(_, a)| *a);
                array.min().map(|a| (b.key.clone(), a))
            })
            .collect()
    }
}

fn read(cat: &Catalog, key: &str, f: &FunctionDef) -> Option<Body> {
    crate::bump_counter!(crate::cost_counters::ROUTINE_BODY_PARSES);
    let mut stmts = spg_sql::parser::parse_stored_statements(&f.body).ok()?;
    let reads = core::cell::RefCell::new(Vec::new());
    let mut calls: Vec<(String, Vec<Expr>)> = Vec::new();
    let mut types: Vec<(String, bool)> = Vec::new();
    let mut fields: Vec<String> = Vec::new();
    for s in &mut stmts {
        reads_relation(s, &|name| {
            reads.borrow_mut().push(written_key(name));
            false
        });
        crate::statement_calls::each_seen_in_statement(s, &mut |x| match x {
            Seen::Node(Expr::Cast {
                target: CastTarget::Named(ty),
                expr,
            }) if is_qualified(ty) => {
                let (base, array) = crate::ddl::view_routines::element_of(cat, ty);
                // `ARRAY['sad']::mood[]` casts each element to the type
                let elements = matches!(**expr, Expr::Array(_));
                held(cat, base, !array.is_empty() && !elements, &mut types);
            }
            Seen::Call(name, args) if is_qualified(name) => {
                literal_types(cat, name, args, &mut types);
                calls.push((String::from(name), args.to_vec()));
            }
            Seen::Node(_) | Seen::Call(..) => {}
        });
        unbound_qualifiers(s, &mut |q| fields.push(String::from(q)));
    }
    Some(Body {
        key: String::from(key),
        reads: reads.into_inner(),
        calls,
        types,
        fields,
        stmts,
    })
}

/// Each named parameter of `args_repr` with its type as written.
fn parameters(args_repr: &str) -> Vec<(&str, &str)> {
    let inner = args_repr.trim();
    let inner = inner.strip_prefix('(').unwrap_or(inner);
    let inner = inner.strip_suffix(')').unwrap_or(inner);
    let mode = |w: &&str| ["in", "out", "inout", "variadic"].contains(&&*w.to_ascii_lowercase());
    (inner.split(','))
        .filter_map(|p| {
            let words: Vec<&str> = p.split_whitespace().skip_while(mode).collect();
            match words[..] {
                [name, ty] => Some((name, ty)),
                _ => None,
            }
        })
        .collect()
}

/// The types of the parameters a call `name(args)` passes a string
/// literal for, when one function of that arity answers to the name.
fn literal_types(cat: &Catalog, name: &str, args: &[Expr], types: &mut Vec<(String, bool)>) {
    let arity =
        |g: &&FunctionDef| spg_storage::signature::identity_types(&g.args_repr).len() == args.len();
    let all = cat.functions_on_path(name);
    let [one] = all.into_iter().filter(arity).collect::<Vec<_>>()[..] else {
        return;
    };
    let declared = spg_storage::signature::identity_types(&one.args_repr);
    for (d, a) in declared.iter().zip(args) {
        let d = d.trim();
        let base = d.trim_end_matches("[]").trim_end();
        // a signature shows public's type and a built-in bare alike
        let builtin =
            !base.contains('.') && crate::conversions::regtype_name_to_oid(base).is_some();
        if matches!(a, Expr::Literal(Literal::String(_))) && !builtin {
            let key = written_key(&key_from_text(base));
            held(cat, &key, base.len() < d.len(), types);
        }
    }
}

/// User type `written`, qualified, and under a domain the types it is
/// over: each value held, an array only of the first.
fn held(cat: &Catalog, written: &str, mut array: bool, out: &mut Vec<(String, bool)>) {
    let mut at = cat.typename_key(written);
    while let Some(k) = at {
        at = (cat.domain_types().get(&k)).and_then(|d| d.base_domain.clone());
        out.push((k, array));
        array = false;
    }
}
