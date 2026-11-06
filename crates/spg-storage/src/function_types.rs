//! The user types a function's signature names. A signature keeps a type by
//! its display name (`mood`, `s.mood`, `mood[]`), so a type that is renamed
//! or moved renames the word in every signature naming it, and the
//! function keeps its OID under its new key.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::namespace::display_key;

use crate::signature::function_signature_key;
use crate::{Catalog, OidClass};

/// A parameter's or result's last word with its array dimensions apart.
fn type_word(part: &str) -> Option<(usize, &str, &str)> {
    let trimmed = part.trim_end();
    let start = trimmed.rfind(char::is_whitespace).map_or(0, |i| i + 1);
    let word = &trimmed[start..];
    let base = word.trim_end_matches("[]");
    (!base.is_empty()).then_some((start, base, &word[base.len()..]))
}

/// Each parameter of `args_repr`, and the result, whose type is `shown`:
/// `true` where it is an array of it.
fn uses_of(args_repr: &str, returns: &str, shown: &str) -> Vec<bool> {
    let inner = args_repr
        .trim()
        .trim_start_matches('(')
        .trim_end_matches(')');
    inner
        .split(',')
        .chain(core::iter::once(returns))
        .filter_map(type_word)
        .filter(|(_, base, _)| base.eq_ignore_ascii_case(shown))
        .map(|(_, _, dims)| !dims.is_empty())
        .collect()
}

/// `text` with the type word of each comma-separated part that is `old`
/// spelled `new`, dimensions kept.
fn renamed(text: &str, old: &str, new: &str) -> String {
    let parts: Vec<String> = text
        .split(',')
        .map(|part| match type_word(part) {
            Some((at, base, dims)) if base.eq_ignore_ascii_case(old) => {
                alloc::format!(
                    "{}{new}{dims}{}",
                    &part[..at],
                    &part[at + base.len() + dims.len()..]
                )
            }
            _ => String::from(part),
        })
        .collect();
    parts.join(",")
}

impl Catalog {
    /// The functions whose parameters or result are of the user type keyed
    /// `key`, by key, each with whether it names the type's array.
    #[must_use]
    pub fn functions_using_type(&self, key: &str) -> Vec<(String, bool)> {
        let shown = display_key(key);
        self.functions
            .iter()
            .filter_map(|(k, f)| {
                let uses = uses_of(&f.args_repr, &f.returns, &shown);
                (!uses.is_empty()).then(|| (k.clone(), uses.iter().all(|a| *a)))
            })
            .collect()
    }

    /// The user type keyed `old` is now keyed `new`: its OIDs and the
    /// signatures naming it follow.
    pub(crate) fn follow_type_rename(&mut self, old: &str, new: &str) {
        self.move_oid(OidClass::Type, old, new);
        self.move_oid(OidClass::ArrayType, old, new);
        self.retarget_signatures(old, new);
    }

    /// The signatures naming the type keyed `old`, or its array, name `new`.
    pub(crate) fn retarget_signatures(&mut self, old: &str, new: &str) {
        let (was, now) = (display_key(old), display_key(new));
        for (key, _) in self.functions_using_type(old) {
            let Some(mut def) = self.functions.make_mut().remove(&key) else {
                continue;
            };
            let inner = def
                .args_repr
                .trim()
                .trim_start_matches('(')
                .trim_end_matches(')');
            def.args_repr = alloc::format!("({})", renamed(inner, &was, &now));
            def.returns = renamed(&def.returns, &was, &now);
            let new_key = function_signature_key(&def.name, &def.args_repr);
            self.move_oid(OidClass::Function, &key, &new_key);
            self.retarget_aggregate_functions(&key, &new_key);
            self.functions.make_mut().insert(new_key, def);
        }
    }
}
