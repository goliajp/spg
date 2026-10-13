//! The casts `CREATE CAST` makes (`pg_cast`), by their source and target
//! type (FILE_VERSION 120).

use alloc::string::String;
use alloc::vec::Vec;

use crate::codec::{Cursor, write_str, write_u32};
use crate::{Catalog, OidClass, StorageError};

/// One user cast: the function it calls, `None` for WITHOUT FUNCTION or
/// WITH INOUT; when it applies (`e` explicit, `a` assignment, `i`
/// implicit); and how (`f` function, `i` in/out, `b` binary).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CastDef {
    pub function: Option<String>,
    pub context: u8,
    pub method: u8,
}

/// The key a cast is numbered under: its source and target type names.
#[must_use]
pub fn cast_key(source: &str, target: &str) -> String {
    alloc::format!("{source}\u{1f}{target}")
}

impl Catalog {
    #[must_use]
    pub fn user_cast(&self, source: &str, target: &str) -> Option<&CastDef> {
        self.user_casts
            .get(&(String::from(source), String::from(target)))
    }

    /// Every user cast, by (source, target).
    pub fn user_casts(&self) -> impl Iterator<Item = (&(String, String), &CastDef)> {
        self.user_casts.iter()
    }

    /// Make a cast and number it.
    pub fn add_user_cast(&mut self, source: &str, target: &str, def: CastDef) {
        self.user_casts
            .make_mut()
            .insert((String::from(source), String::from(target)), def);
        self.assign_oid(OidClass::Cast, &cast_key(source, target));
    }

    /// Drop a cast; `true` when there was one.
    pub fn drop_user_cast(&mut self, source: &str, target: &str) -> bool {
        let gone = self
            .user_casts
            .make_mut()
            .remove(&(String::from(source), String::from(target)))
            .is_some();
        if gone {
            self.forget_oid(OidClass::Cast, &cast_key(source, target));
        }
        gone
    }

    /// `[u32 n]([str source][str target][u8 has-fn][str fn]?[u8 ctx][u8 method] × n)`.
    pub(crate) fn write_user_casts(&self, out: &mut Vec<u8>) {
        write_u32(
            out,
            u32::try_from(self.user_casts.len()).expect("≤ 4G casts"),
        );
        for ((source, target), def) in self.user_casts.iter() {
            write_str(out, source);
            write_str(out, target);
            match &def.function {
                Some(f) => {
                    out.push(1);
                    write_str(out, f);
                }
                None => out.push(0),
            }
            out.push(def.context);
            out.push(def.method);
        }
    }

    pub(crate) fn read_user_casts(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        for _ in 0..cur.read_u32()? {
            let source = cur.read_str()?;
            let target = cur.read_str()?;
            let function = match cur.read_u8()? {
                0 => None,
                _ => Some(cur.read_str()?),
            };
            let def = CastDef {
                function,
                context: cur.read_u8()?,
                method: cur.read_u8()?,
            };
            self.user_casts.make_mut().insert((source, target), def);
        }
        Ok(())
    }
}
