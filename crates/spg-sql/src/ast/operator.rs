//! `CREATE OPERATOR` and `DROP OPERATOR`.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

/// `CREATE OPERATOR name (LEFTARG = …, RIGHTARG = …, FUNCTION = f, …)`:
/// `name` is the operator's key (schema-qualified when written so), the
/// argument types as written, `None` for a prefix operator's left one;
/// `options` the other attributes (RESTRICT, JOIN, HASHES, MERGES, …),
/// keys folded, `None` for one written without a value.
#[derive(Debug, Clone, PartialEq)]
pub struct CreateOperatorStatement {
    pub name: String,
    pub left: Option<String>,
    pub right: Option<String>,
    pub function: Option<String>,
    pub commutator: Option<String>,
    pub negator: Option<String>,
    pub options: Vec<(String, Option<String>)>,
}

/// `DROP OPERATOR [IF EXISTS] name (left | NONE, right) [, …] [CASCADE]`.
#[derive(Debug, Clone, PartialEq)]
pub struct DropOperatorStatement {
    pub operators: Vec<(String, Option<String>, String)>,
    pub if_exists: bool,
    pub cascade: bool,
}

/// What `ALTER OPERATOR name (left, right)` does.
#[derive(Debug, Clone, PartialEq)]
pub enum AlterOperatorAction {
    Owner(super::RoleSpec),
    Schema(String),
    /// `SET (option = value | option = NONE, …)`, keys folded.
    Set(Vec<(String, Option<String>)>),
}

/// `ALTER OPERATOR name (left | NONE, right) …`.
#[derive(Debug, Clone, PartialEq)]
pub struct AlterOperatorStatement {
    pub name: String,
    pub left: Option<String>,
    pub right: String,
    pub action: AlterOperatorAction,
}

fn shown(key: &str) -> String {
    match key.split_once(crate::namespace::SEP) {
        Some((schema, op)) => alloc::format!("{schema}.{op}"),
        None => String::from(key),
    }
}

impl fmt::Display for CreateOperatorStatement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CREATE OPERATOR {} (", shown(&self.name))?;
        let mut parts = Vec::new();
        let named = [
            ("LEFTARG", &self.left),
            ("RIGHTARG", &self.right),
            ("FUNCTION", &self.function),
            ("COMMUTATOR", &self.commutator),
            ("NEGATOR", &self.negator),
        ];
        for (word, v) in named {
            if let Some(v) = v {
                parts.push(alloc::format!("{word} = {v}"));
            }
        }
        for (word, v) in &self.options {
            parts.push(match v {
                Some(v) => alloc::format!("{word} = {v}"),
                None => word.clone(),
            });
        }
        write!(f, "{})", parts.join(", "))
    }
}

impl fmt::Display for DropOperatorStatement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DROP OPERATOR ")?;
        if self.if_exists {
            f.write_str("IF EXISTS ")?;
        }
        let each: Vec<String> = self
            .operators
            .iter()
            .map(|(name, l, r)| {
                let l = l.as_deref().unwrap_or("NONE");
                alloc::format!("{} ({l}, {r})", shown(name))
            })
            .collect();
        f.write_str(&each.join(", "))?;
        if self.cascade {
            f.write_str(" CASCADE")?;
        }
        Ok(())
    }
}

impl fmt::Display for AlterOperatorStatement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let left = self.left.as_deref().unwrap_or("NONE");
        write!(
            f,
            "ALTER OPERATOR {} ({left}, {}) ",
            shown(&self.name),
            self.right
        )?;
        match &self.action {
            AlterOperatorAction::Owner(r) => write!(f, "OWNER TO {r}"),
            AlterOperatorAction::Schema(s) => write!(f, "SET SCHEMA {s}"),
            AlterOperatorAction::Set(opts) => {
                let each: Vec<String> = opts
                    .iter()
                    .map(|(k, v)| alloc::format!("{k} = {}", v.as_deref().unwrap_or("NONE")))
                    .collect();
                write!(f, "SET ({})", each.join(", "))
            }
        }
    }
}
