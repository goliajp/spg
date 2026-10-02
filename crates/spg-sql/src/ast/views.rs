//! A view's `WITH (name = value, …)` options and `ALTER VIEW … SET | RESET (…)`.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use super::quote_ident;

/// `name = value`, the name folded to lower case; a bare name is `true`.
pub type RelOption = (String, String);

/// ` WITH (a = x, b = y)`, or nothing for no options.
pub(super) fn write_options(f: &mut fmt::Formatter<'_>, opts: &[RelOption]) -> fmt::Result {
    if opts.is_empty() {
        return Ok(());
    }
    let items: Vec<String> = opts
        .iter()
        .map(|(n, v)| alloc::format!("{n} = '{}'", v.replace('\'', "''")))
        .collect();
    write!(f, " WITH ({})", items.join(", "))
}

/// `ALTER VIEW [IF EXISTS] name SET (…)` / `RESET (…)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlterViewOptions {
    pub name: String,
    pub if_exists: bool,
    pub set: Vec<RelOption>,
    pub reset: Vec<String>,
}

impl fmt::Display for AlterViewOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ALTER VIEW ")?;
        if self.if_exists {
            f.write_str("IF EXISTS ")?;
        }
        write!(f, "{}", quote_ident(&self.name))?;
        if self.set.is_empty() {
            let names: Vec<String> = self.reset.iter().map(|n| quote_ident(n)).collect();
            write!(f, " RESET ({})", names.join(", "))
        } else {
            let mut set = String::new();
            for (i, (n, v)) in self.set.iter().enumerate() {
                if i > 0 {
                    set.push_str(", ");
                }
                set.push_str(&alloc::format!("{n} = '{}'", v.replace('\'', "''")));
            }
            write!(f, " SET ({set})")
        }
    }
}
