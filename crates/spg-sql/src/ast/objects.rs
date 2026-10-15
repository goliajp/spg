//! Statements on the catalog objects that have no table of their own:
//! moving one to another schema, dropping several, creating a conversion,
//! a collation or a text search configuration.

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
            Self::TsConfig => "TEXT SEARCH CONFIGURATION",
            Self::TsDict => "TEXT SEARCH DICTIONARY",
            Self::Aggregate => "AGGREGATE",
            Self::Database => "DATABASE",
            Self::Statistics => "STATISTICS",
            Self::Publication => "PUBLICATION",
            Self::LargeObject => "LARGE OBJECT",
        }
    }

    /// The command tag of `ALTER <kind> …`.
    #[must_use]
    pub fn alter_tag(self) -> &'static str {
        match self {
            Self::Sequence => "ALTER SEQUENCE",
            Self::View => "ALTER VIEW",
            Self::MaterializedView => "ALTER MATERIALIZED VIEW",
            Self::Type => "ALTER TYPE",
            Self::Function => "ALTER FUNCTION",
            Self::Schema => "ALTER SCHEMA",
            Self::Conversion => "ALTER CONVERSION",
            Self::Collation => "ALTER COLLATION",
            Self::TsConfig => "ALTER TEXT SEARCH CONFIGURATION",
            Self::TsDict => "ALTER TEXT SEARCH DICTIONARY",
            Self::Aggregate => "ALTER AGGREGATE",
            Self::Database => "ALTER DATABASE",
            Self::Statistics => "ALTER STATISTICS",
            Self::Publication => "ALTER PUBLICATION",
            Self::LargeObject => "ALTER LARGE OBJECT",
        }
    }

    /// The command tag of `DROP <kind> …`.
    #[must_use]
    pub fn drop_tag(self) -> &'static str {
        match self {
            Self::Conversion => "DROP CONVERSION",
            Self::Collation => "DROP COLLATION",
            Self::TsConfig => "DROP TEXT SEARCH CONFIGURATION",
            Self::TsDict => "DROP TEXT SEARCH DICTIONARY",
            Self::Statistics => "DROP STATISTICS",
            _ => "DROP",
        }
    }
}

/// What `ALTER TEXT SEARCH CONFIGURATION` does to its mapping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TsMapping {
    /// `ADD MAPPING FOR types WITH dicts` (`add`), or `ALTER MAPPING FOR
    /// types WITH dicts`.
    Set {
        add: bool,
        types: Vec<String>,
        dicts: Vec<String>,
    },
    /// `ALTER MAPPING [FOR types] REPLACE old WITH new`.
    Replace {
        types: Option<Vec<String>>,
        old: String,
        new: String,
    },
    /// `DROP MAPPING [IF EXISTS] FOR types`.
    Drop { if_exists: bool, types: Vec<String> },
}

/// Argument types as a signature writes them; none is `*`.
fn signature(args: &[String]) -> String {
    if args.is_empty() {
        String::from("*")
    } else {
        args.join(", ")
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
        Statement::CreateTsConfig { name, options } => {
            let options: Vec<String> = options
                .iter()
                .map(|(k, v)| alloc::format!("{k} = {}", quote_ident(v)))
                .collect();
            let name = quote_ident(name);
            write!(
                f,
                "CREATE TEXT SEARCH CONFIGURATION {name} ({})",
                options.join(", ")
            )
        }
        Statement::CreateTsDictionary { name, options }
        | Statement::AlterTsDictionary { name, options } => {
            let verb = match stmt {
                Statement::CreateTsDictionary { .. } => "CREATE",
                _ => "ALTER",
            };
            let options: Vec<String> = options
                .iter()
                .map(|(k, v)| match v {
                    Some(v) => alloc::format!("{k} = {}", quote_ident(v)),
                    None => k.clone(),
                })
                .collect();
            let name = quote_ident(name);
            write!(
                f,
                "{verb} TEXT SEARCH DICTIONARY {name} ({})",
                options.join(", ")
            )
        }
        Statement::AlterTsMapping { name, action } => {
            let list = |v: &[String]| {
                v.iter()
                    .map(|n| quote_ident(n))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            write!(f, "ALTER TEXT SEARCH CONFIGURATION {} ", quote_ident(name))?;
            match action {
                TsMapping::Set { add, types, dicts } => {
                    let verb = if *add { "ADD" } else { "ALTER" };
                    write!(f, "{verb} MAPPING FOR {} WITH {}", list(types), list(dicts))
                }
                TsMapping::Replace { types, old, new } => {
                    f.write_str("ALTER MAPPING ")?;
                    if let Some(types) = types {
                        write!(f, "FOR {} ", list(types))?;
                    }
                    write!(f, "REPLACE {} WITH {}", quote_ident(old), quote_ident(new))
                }
                TsMapping::Drop { if_exists, types } => {
                    let exists = if *if_exists { "IF EXISTS " } else { "" };
                    write!(f, "DROP MAPPING {exists}FOR {}", list(types))
                }
            }
        }
        Statement::DropAggregate {
            if_exists,
            items,
            cascade,
        } => {
            let exists = if *if_exists { "IF EXISTS " } else { "" };
            let items: Vec<String> = items
                .iter()
                .map(|(n, a)| alloc::format!("{}({})", quote_ident(n), signature(a)))
                .collect();
            let cascade = if *cascade { " CASCADE" } else { "" };
            write!(f, "DROP AGGREGATE {exists}{}{cascade}", items.join(", "))
        }
        Statement::CreateAggregate {
            name,
            or_replace,
            args,
            order_by,
            options,
        } => {
            let replace = if *or_replace { "OR REPLACE " } else { "" };
            let mut sig = args
                .as_deref()
                .map_or_else(|| String::from("*"), |a| a.join(", "));
            if let Some(o) = order_by {
                sig = alloc::format!("{sig} ORDER BY {}", o.join(", "));
            }
            let options: Vec<String> = options
                .iter()
                .map(|(k, v)| match v {
                    Some(v) => alloc::format!("{k} = '{}'", v.replace('\'', "''")),
                    None => k.clone(),
                })
                .collect();
            let name = quote_ident(name);
            write!(
                f,
                "CREATE {replace}AGGREGATE {name}({sig}) ({})",
                options.join(", ")
            )
        }
        Statement::CreateStatistics {
            name,
            if_not_exists,
            kinds,
            columns,
            table,
        } => {
            let exists = if *if_not_exists { "IF NOT EXISTS " } else { "" };
            write!(f, "CREATE STATISTICS {exists}")?;
            if let Some(name) = name {
                write!(f, "{} ", quote_ident(name))?;
            }
            if !kinds.is_empty() {
                write!(f, "({}) ", kinds.join(", "))?;
            }
            write!(f, "ON {} FROM {}", columns.join(", "), quote_ident(table))
        }
        Statement::AlterStatisticsTarget {
            name,
            if_exists,
            target,
        } => {
            let exists = if *if_exists { "IF EXISTS " } else { "" };
            let target = target.map_or_else(|| String::from("DEFAULT"), |t| alloc::format!("{t}"));
            let name = quote_ident(name);
            write!(f, "ALTER STATISTICS {exists}{name} SET STATISTICS {target}")
        }
        _ => unreachable!("not an object statement"),
    }
}
