//! `CREATE PUBLICATION` and `ALTER PUBLICATION`.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use super::{Expr, SrcToken, quote_ident};

/// `CREATE PUBLICATION name [FOR …] [WITH (…)]`.
#[derive(Debug, Clone, PartialEq)]
pub struct CreatePublicationStatement {
    pub name: String,
    pub scope: PublicationScope,
    pub options: Vec<PublicationOption>,
}

/// What a publication covers.
#[derive(Debug, Clone, PartialEq)]
pub enum PublicationScope {
    AllTables,
    /// `FOR ALL TABLES EXCEPT t, …`, an SPG extension.
    AllTablesExcept(Vec<String>),
    /// Tables and schemas listed; no FOR clause is the empty list.
    Objects(Vec<PublicationObject>),
}

/// One element of a publication's object list.
#[derive(Debug, Clone, PartialEq)]
pub enum PublicationObject {
    Table(PublicationTable),
    /// `TABLES IN SCHEMA s`; `None` is `CURRENT_SCHEMA`.
    Schema(Option<String>),
}

/// `TABLE [ONLY] t [*] [(col, …)] [WHERE (expr)]`.
#[derive(Debug, Clone, PartialEq)]
pub struct PublicationTable {
    pub name: String,
    pub only: bool,
    pub columns: Option<Vec<String>>,
    pub filter: Option<alloc::boxed::Box<Expr>>,
    /// Where the row filter starts, for an error about it.
    pub filter_at: SrcToken,
}

/// `name [= value]` in a publication's `WITH (…)` or `SET (…)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicationOption {
    pub name: String,
    pub value: Option<String>,
    pub at: SrcToken,
}

/// `ALTER PUBLICATION name ADD | DROP | SET …`; renames and owner changes
/// are [`super::Statement::AlterObjectRename`] and `AlterObjectOwner`.
#[derive(Debug, Clone, PartialEq)]
pub struct AlterPublicationStatement {
    pub name: String,
    pub action: AlterPublicationAction,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AlterPublicationAction {
    Add(Vec<PublicationObject>),
    Drop(Vec<PublicationObject>),
    Set(Vec<PublicationObject>),
    Options(Vec<PublicationOption>),
}

fn write_list<T>(
    f: &mut fmt::Formatter<'_>,
    items: &[T],
    one: impl Fn(&mut fmt::Formatter<'_>, &T) -> fmt::Result,
) -> fmt::Result {
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            f.write_str(", ")?;
        }
        one(f, item)?;
    }
    Ok(())
}

pub(super) fn write_options(
    f: &mut fmt::Formatter<'_>,
    options: &[PublicationOption],
) -> fmt::Result {
    f.write_str("(")?;
    write_list(f, options, |f, o| {
        f.write_str(&quote_ident(&o.name))?;
        match &o.value {
            Some(v) => write!(f, " = '{}'", v.replace('\'', "''")),
            None => Ok(()),
        }
    })?;
    f.write_str(")")
}

impl fmt::Display for PublicationObject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Schema(Some(s)) => write!(f, "TABLES IN SCHEMA {}", quote_ident(s)),
            Self::Schema(None) => f.write_str("TABLES IN SCHEMA CURRENT_SCHEMA"),
            Self::Table(t) => {
                let only = if t.only { "ONLY " } else { "" };
                write!(f, "TABLE {only}{}", quote_ident(&t.name))?;
                if let Some(cols) = &t.columns {
                    f.write_str(" (")?;
                    write_list(f, cols, |f, c| f.write_str(&quote_ident(c)))?;
                    f.write_str(")")?;
                }
                match &t.filter {
                    Some(e) => write!(f, " WHERE ({e})"),
                    None => Ok(()),
                }
            }
        }
    }
}

impl fmt::Display for CreatePublicationStatement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CREATE PUBLICATION {}", quote_ident(&self.name))?;
        match &self.scope {
            PublicationScope::AllTables => f.write_str(" FOR ALL TABLES")?,
            PublicationScope::AllTablesExcept(ts) => {
                f.write_str(" FOR ALL TABLES EXCEPT ")?;
                write_list(f, ts, |f, t| f.write_str(&quote_ident(t)))?;
            }
            PublicationScope::Objects(objs) if objs.is_empty() => {}
            PublicationScope::Objects(objs) => {
                f.write_str(" FOR ")?;
                write_list(f, objs, |f, o| write!(f, "{o}"))?;
            }
        }
        if !self.options.is_empty() {
            f.write_str(" WITH ")?;
            write_options(f, &self.options)?;
        }
        Ok(())
    }
}

impl fmt::Display for AlterPublicationStatement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ALTER PUBLICATION {} ", quote_ident(&self.name))?;
        let (verb, objs) = match &self.action {
            AlterPublicationAction::Options(o) => {
                f.write_str("SET ")?;
                return write_options(f, o);
            }
            AlterPublicationAction::Add(o) => ("ADD", o),
            AlterPublicationAction::Drop(o) => ("DROP", o),
            AlterPublicationAction::Set(o) => ("SET", o),
        };
        write!(f, "{verb} ")?;
        write_list(f, objs, |f, o| write!(f, "{o}"))
    }
}
