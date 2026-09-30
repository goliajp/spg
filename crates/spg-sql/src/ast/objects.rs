//! Statements on the catalog objects that have no table of their own:
//! moving one to another schema, dropping several, creating a conversion
//! or a collation.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use super::{AlterObjectKind, Statement, quote_ident};

impl AlterObjectKind {
    /// The words naming the kind in a statement.
    #[must_use]
    pub fn keyword(self) -> &'static str {
        match self {
            Self::Sequence => "SEQUENCE",
            Self::View => "VIEW",
            Self::MaterializedView => "MATERIALIZED VIEW",
            Self::Type => "TYPE",
            Self::Function => "FUNCTION",
            Self::Schema => "SCHEMA",
            Self::Conversion => "CONVERSION",
            Self::Collation => "COLLATION",
        }
    }
}

pub(crate) fn fmt(stmt: &Statement, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match stmt {
        Statement::AlterObjectSetSchema {
            kind,
            name,
            args,
            schema,
        } => {
            let sig = args.as_ref().map(|a| alloc::format!("({})", a.join(", ")));
            let (what, sig) = (kind.keyword(), sig.unwrap_or_default());
            let name = quote_ident(name);
            write!(
                f,
                "ALTER {what} {name}{sig} SET SCHEMA {}",
                quote_ident(schema)
            )
        }
        Statement::DropObjects {
            kind,
            names,
            if_exists,
            cascade,
        } => {
            let names: Vec<String> = names.iter().map(|n| quote_ident(n)).collect();
            write!(f, "DROP {}", kind.keyword())?;
            let exists = if *if_exists { " IF EXISTS" } else { "" };
            let cascade = if *cascade { " CASCADE" } else { "" };
            write!(f, "{exists} {}{cascade}", names.join(", "))
        }
        Statement::CreateConversion {
            name,
            is_default,
            source,
            destination,
            function,
        } => write!(
            f,
            "CREATE {}CONVERSION {} FOR '{}' TO '{}' FROM {}",
            if *is_default { "DEFAULT " } else { "" },
            quote_ident(name),
            source.replace('\'', "''"),
            destination.replace('\'', "''"),
            quote_ident(function)
        ),
        Statement::CreateCollation {
            name,
            if_not_exists,
            options,
            from,
        } => {
            let exists = if *if_not_exists { "IF NOT EXISTS " } else { "" };
            write!(f, "CREATE COLLATION {exists}{}", quote_ident(name))?;
            if let Some(from) = from {
                return write!(f, " FROM {}", quote_ident(from));
            }
            let options: Vec<String> = options
                .iter()
                .map(|(k, v)| alloc::format!("{k} = '{}'", v.replace('\'', "''")))
                .collect();
            write!(f, " ({})", options.join(", "))
        }
        Statement::RefreshCollationVersion(name) => {
            write!(f, "ALTER COLLATION {} REFRESH VERSION", quote_ident(name))
        }
        _ => unreachable!("not an object statement"),
    }
}
