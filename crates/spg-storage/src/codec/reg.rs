//! An object-identifier alias value (`regclass`, `regrole`, …) in a cell:
//! its oid, and the name it read as when written.
//!
//! Tagged (self-describing) form: tag 68, the kind (a `RegKind` tag, or
//! 100–102 for regclass, regtype, regproc), the oid, the name.

use alloc::vec::Vec;

use super::{Cursor, write_str};
use crate::{StorageError, Value};

/// The name an object-identifier value carries; empty for any other.
pub(super) fn reg_name<'a>(v: &'a Value<'_>) -> &'a str {
    match v {
        Value::RegClass(_, n) | Value::RegType(_, n) | Value::RegProc(_, n) => n,
        Value::Reg(_, _, n) => n,
        _ => "",
    }
}

/// The tagged form of `v`, if it is an object-identifier value.
pub(super) fn write_tagged(out: &mut Vec<u8>, v: &Value<'_>) -> bool {
    let (kind, oid) = match v {
        Value::RegClass(oid, _) => (100, *oid),
        Value::RegType(oid, _) => (101, *oid),
        Value::RegProc(oid, _) => (102, *oid),
        Value::Reg(k, oid, _) => (k.tag(), *oid),
        _ => return false,
    };
    out.push(68);
    out.push(kind);
    out.extend_from_slice(&oid.to_le_bytes());
    write_str(out, reg_name(v));
    true
}

impl Cursor<'_> {
    /// The body after tag 68.
    pub(super) fn read_reg_tagged(&mut self) -> Result<Value<'static>, StorageError> {
        let kind = self.read_u8()?;
        let oid = self.read_i64()?;
        let name = self.read_str()?.into_boxed_str();
        Ok(match kind {
            100 => Value::RegClass(oid, name),
            101 => Value::RegType(oid, name),
            102 => Value::RegProc(oid, name),
            k => Value::Reg(
                crate::RegKind::from_tag(k).ok_or_else(|| {
                    StorageError::Corrupt(alloc::format!("unknown object-identifier kind {k}"))
                })?,
                oid,
                name,
            ),
        })
    }
}
