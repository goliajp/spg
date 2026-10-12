//! A block's or loop's label, which qualifies the variables it declares:
//! `blk.x`, `lp.i`, and a function's name before its parameters. An inner
//! block that declares the name again hides the variable, which the label
//! still reaches, so its value moves to a hidden local until that block ends.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::Value;

fn key(label: &str) -> String {
    alloc::format!("\0label {}", label.to_ascii_lowercase())
}

fn hidden_key(label: &str, name: &str) -> String {
    alloc::format!("\0hidden {label} {name}")
}

/// Each name the label's scope declares, and the local that holds it.
fn entries(locals: &BTreeMap<String, Value<'_>>, label: &str) -> Vec<(String, String)> {
    let Some(Value::Text(s)) = locals.get(&key(label)) else {
        return Vec::new();
    };
    let pair = |l: &str| {
        l.split_once('\t')
            .map(|(n, k)| (String::from(n), String::from(k)))
    };
    s.lines().filter_map(pair).collect()
}

fn store(locals: &mut BTreeMap<String, Value<'static>>, label: &str, e: &[(String, String)]) {
    let lines: Vec<String> = e.iter().map(|(n, k)| alloc::format!("{n}\t{k}")).collect();
    locals.insert(key(label), Value::text(lines.join("\n")));
}

fn labels(locals: &BTreeMap<String, Value<'_>>) -> Vec<String> {
    let prefix = "\0label ";
    let label = |k: &String| k.strip_prefix(prefix).map(String::from);
    locals.keys().filter_map(label).collect()
}

/// The local that `label.name` reads and writes, when `label` is a scope
/// around it that declares `name`.
pub(crate) fn resolve(
    locals: &BTreeMap<String, Value<'_>>,
    label: &str,
    name: &str,
) -> Option<String> {
    let name = name.to_ascii_lowercase();
    entries(locals, label)
        .into_iter()
        .find(|(n, _)| *n == name)
        .map(|(_, k)| k)
}

/// What a scope's start changed, for [`leave`] to put back.
pub(crate) struct Scope {
    label: Option<String>,
    prior: Option<Value<'static>>,
    hidden: Vec<(String, String)>,
}

/// A scope starts: an outer variable it declares again moves aside, where
/// its label still finds it (`hide`; a loop variable does not), and its
/// own label names what it declares.
pub(crate) fn enter(
    locals: &mut BTreeMap<String, Value<'static>>,
    label: Option<&str>,
    names: &[String],
    hide: bool,
) -> Scope {
    let names: Vec<String> = names.iter().map(|n| n.to_ascii_lowercase()).collect();
    let mut hidden = Vec::new();
    if hide {
        for l in labels(locals) {
            let mut e = entries(locals, &l);
            for (n, k) in e.iter_mut().filter(|(n, k)| names.contains(n) && n == k) {
                *k = hidden_key(&l, n);
                if let Some(v) = locals.get(n.as_str()).cloned() {
                    locals.insert(k.clone(), v);
                }
                hidden.push((l.clone(), n.clone()));
            }
            store(locals, &l, &e);
        }
    }
    let label = label.map(str::to_ascii_lowercase);
    let prior = label.as_ref().and_then(|l| locals.get(&key(l)).cloned());
    if let Some(l) = &label {
        let own: Vec<(String, String)> = names.iter().map(|n| (n.clone(), n.clone())).collect();
        store(locals, l, &own);
    }
    Scope {
        label,
        prior,
        hidden,
    }
}

/// The scope [`enter`] started ends, after its own variables are put back:
/// an outer variable it hid returns with what was assigned to it meanwhile.
pub(crate) fn leave(locals: &mut BTreeMap<String, Value<'static>>, scope: Scope) {
    if let Some(l) = &scope.label {
        match scope.prior {
            Some(p) => locals.insert(key(l), p),
            None => locals.remove(&key(l)),
        };
    }
    for (l, n) in scope.hidden {
        let mut e = entries(locals, &l);
        if let Some(v) = locals.remove(&hidden_key(&l, &n)) {
            locals.insert(n.clone(), v);
        }
        for entry in e.iter_mut().filter(|(name, _)| *name == n) {
            entry.1 = n.clone();
        }
        store(locals, &l, &e);
    }
}

/// The outermost block's label, over what it declares.
pub(crate) fn top(
    locals: &mut BTreeMap<String, Value<'static>>,
    block: &spg_sql::ast::PlPgSqlBlock,
) {
    let names: Vec<String> = block.declarations.iter().map(|d| d.name.clone()).collect();
    enter(locals, block.label.as_deref(), &names, false);
}

/// `e` with a parameter qualified by its function's name (`f.x`) read as
/// the parameter, for a body evaluated without the interpreter.
pub(crate) fn unqualify_params(
    def: &spg_storage::FunctionDef,
    mut e: spg_sql::ast::Expr,
) -> spg_sql::ast::Expr {
    let label = spg_sql::namespace::bare_of(&def.name);
    let params =
        spg_storage::function_arg_names(&spg_storage::signature::input_args(&def.args_repr));
    crate::expr_analysis::rewrite_nodes_mut(&mut e, &mut |n| {
        if let spg_sql::ast::Expr::Column(c) = n
            && c.qualifier
                .as_deref()
                .is_some_and(|q| q.eq_ignore_ascii_case(label))
            && params.iter().any(|p| p.eq_ignore_ascii_case(&c.name))
        {
            c.qualifier = None;
        }
        false
    });
    e
}
