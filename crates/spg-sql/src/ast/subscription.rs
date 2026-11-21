//! `ALTER SUBSCRIPTION`'s forms but OWNER TO, which is
//! [`super::Statement::AlterObjectOwner`].

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use super::publication::write_options;
use super::{PublicationOption, quote_ident};

/// `ALTER SUBSCRIPTION name …`.
#[derive(Debug, Clone, PartialEq)]
pub struct AlterSubscriptionStatement {
    pub name: String,
    pub action: AlterSubscriptionAction,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AlterSubscriptionAction {
    Enable,
    Disable,
    Connection(String),
    /// `SET | ADD | DROP PUBLICATION names [WITH (…)]`.
    Publication {
        verb: PublicationVerb,
        names: Vec<String>,
        options: Vec<PublicationOption>,
    },
    Refresh(Vec<PublicationOption>),
    /// `SET (…)`.
    Options(Vec<PublicationOption>),
    Skip(Vec<PublicationOption>),
    Rename(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublicationVerb {
    Set,
    Add,
    Drop,
}

impl fmt::Display for AlterSubscriptionStatement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ALTER SUBSCRIPTION {} ", quote_ident(&self.name))?;
        let with = |f: &mut fmt::Formatter<'_>, o: &[PublicationOption]| {
            if o.is_empty() {
                return Ok(());
            }
            f.write_str(" WITH ")?;
            write_options(f, o)
        };
        match &self.action {
            AlterSubscriptionAction::Enable => f.write_str("ENABLE"),
            AlterSubscriptionAction::Disable => f.write_str("DISABLE"),
            AlterSubscriptionAction::Connection(c) => {
                write!(f, "CONNECTION '{}'", c.replace('\'', "''"))
            }
            AlterSubscriptionAction::Publication {
                verb,
                names,
                options,
            } => {
                let verb = match verb {
                    PublicationVerb::Set => "SET",
                    PublicationVerb::Add => "ADD",
                    PublicationVerb::Drop => "DROP",
                };
                let names: Vec<String> = names.iter().map(|n| quote_ident(n)).collect();
                write!(f, "{verb} PUBLICATION {}", names.join(", "))?;
                with(f, options)
            }
            AlterSubscriptionAction::Refresh(o) => {
                f.write_str("REFRESH PUBLICATION")?;
                with(f, o)
            }
            AlterSubscriptionAction::Options(o) => {
                f.write_str("SET ")?;
                write_options(f, o)
            }
            AlterSubscriptionAction::Skip(o) => {
                f.write_str("SKIP ")?;
                write_options(f, o)
            }
            AlterSubscriptionAction::Rename(n) => write!(f, "RENAME TO {}", quote_ident(n)),
        }
    }
}
