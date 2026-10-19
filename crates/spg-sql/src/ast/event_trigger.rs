//! `CREATE`, `ALTER` and `DROP EVENT TRIGGER`.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

/// `CREATE EVENT TRIGGER name ON event [WHEN TAG IN (…)] EXECUTE FUNCTION f()`.
#[derive(Debug, Clone, PartialEq)]
pub struct CreateEventTriggerStatement {
    pub name: String,
    pub event: String,
    /// The command tags of `WHEN TAG IN (…)`, upper-cased; empty for every tag.
    pub tags: Vec<String>,
    pub function: String,
}

/// What `ALTER EVENT TRIGGER name …` does.
#[derive(Debug, Clone, PartialEq)]
pub enum EventTriggerChange {
    /// `ENABLE` (`O`), `ENABLE REPLICA` (`R`), `ENABLE ALWAYS` (`A`) or
    /// `DISABLE` (`D`), as `pg_event_trigger.evtenabled` spells them.
    Enabled(u8),
    Owner(String),
    Rename(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct AlterEventTriggerStatement {
    pub name: String,
    pub change: EventTriggerChange,
}

/// `DROP EVENT TRIGGER [IF EXISTS] name [CASCADE | RESTRICT]`.
#[derive(Debug, Clone, PartialEq)]
pub struct DropEventTriggerStatement {
    pub name: String,
    pub if_exists: bool,
    pub cascade: bool,
}

impl fmt::Display for CreateEventTriggerStatement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CREATE EVENT TRIGGER {} ON {}", self.name, self.event)?;
        if !self.tags.is_empty() {
            let tags: Vec<String> = self.tags.iter().map(|t| alloc::format!("'{t}'")).collect();
            write!(f, " WHEN TAG IN ({})", tags.join(", "))?;
        }
        write!(f, " EXECUTE FUNCTION {}()", self.function)
    }
}

impl fmt::Display for AlterEventTriggerStatement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ALTER EVENT TRIGGER {} ", self.name)?;
        match &self.change {
            EventTriggerChange::Enabled(state) => f.write_str(firing_keywords(*state)),
            EventTriggerChange::Owner(r) => write!(f, "OWNER TO {r}"),
            EventTriggerChange::Rename(n) => write!(f, "RENAME TO {n}"),
        }
    }
}

impl fmt::Display for DropEventTriggerStatement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let if_exists = if self.if_exists { "IF EXISTS " } else { "" };
        let cascade = if self.cascade { " CASCADE" } else { "" };
        write!(f, "DROP EVENT TRIGGER {if_exists}{}{cascade}", self.name)
    }
}

/// `ENABLE [REPLICA | ALWAYS]` or `DISABLE`, for a `tgenabled` letter.
pub(crate) fn firing_keywords(enabled: u8) -> &'static str {
    match enabled {
        b'D' => "DISABLE",
        b'R' => "ENABLE REPLICA",
        b'A' => "ENABLE ALWAYS",
        _ => "ENABLE",
    }
}
