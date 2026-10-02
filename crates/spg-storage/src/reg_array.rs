//! 9.2.0 — arrays of object-identifier aliases: `regclass[]` and the ten
//! others. An element keeps its oid and the name it read as, as a scalar
//! [`Value::RegClass`] does, so a built-in object still has a name to show.

use alloc::boxed::Box;
use alloc::vec::Vec;

use crate::codec::{Cursor, write_str};
use crate::{RegKind, StorageError, Value};

/// Which reg* type an array's elements are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RegElem {
    Class,
    Proc,
    Type,
    Other(RegKind),
}

/// One element: the oid and the name it read as.
pub type RegItem = Option<(i64, Box<str>)>;

impl RegElem {
    /// The element type and the element of a scalar reg* value.
    #[must_use]
    pub fn of<'v>(v: &'v Value<'_>) -> Option<(Self, i64, &'v str)> {
        Some(match v {
            Value::RegClass(oid, n) => (Self::Class, *oid, n),
            Value::RegProc(oid, n) => (Self::Proc, *oid, n),
            Value::RegType(oid, n) => (Self::Type, *oid, n),
            Value::Reg(k, oid, n) => (Self::Other(*k), *oid, n),
            _ => return None,
        })
    }

    /// The scalar value of one element.
    #[must_use]
    pub fn value(self, oid: i64, name: Box<str>) -> Value<'static> {
        match self {
            Self::Class => Value::RegClass(oid, name),
            Self::Proc => Value::RegProc(oid, name),
            Self::Type => Value::RegType(oid, name),
            Self::Other(k) => Value::Reg(k, oid, name),
        }
    }

    /// The element type's name, as `pg_typeof` prints it.
    #[must_use]
    pub const fn type_name(self) -> &'static str {
        match self {
            Self::Class => "regclass",
            Self::Proc => "regproc",
            Self::Type => "regtype",
            Self::Other(k) => k.type_name(),
        }
    }

    /// The array type's name, as `pg_typeof` and `format_type` write it.
    #[must_use]
    pub const fn array_type_name(self) -> &'static str {
        match self {
            Self::Class => "regclass[]",
            Self::Proc => "regproc[]",
            Self::Type => "regtype[]",
            Self::Other(RegKind::Procedure) => "regprocedure[]",
            Self::Other(RegKind::Oper) => "regoper[]",
            Self::Other(RegKind::Operator) => "regoperator[]",
            Self::Other(RegKind::Namespace) => "regnamespace[]",
            Self::Other(RegKind::Role) => "regrole[]",
            Self::Other(RegKind::Config) => "regconfig[]",
            Self::Other(RegKind::Dictionary) => "regdictionary[]",
            Self::Other(RegKind::Collation) => "regcollation[]",
        }
    }

    #[must_use]
    pub fn from_type_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "regclass" => Some(Self::Class),
            "regproc" => Some(Self::Proc),
            "regtype" => Some(Self::Type),
            other => RegKind::from_type_name(other).map(Self::Other),
        }
    }

    /// The array type's oid in `pg_type` (PostgreSQL 18.6).
    #[must_use]
    pub const fn array_oid(self) -> u32 {
        match self {
            Self::Class => 2210,
            Self::Proc => 1008,
            Self::Type => 2211,
            Self::Other(RegKind::Procedure) => 2207,
            Self::Other(RegKind::Oper) => 2208,
            Self::Other(RegKind::Operator) => 2209,
            Self::Other(RegKind::Namespace) => 4090,
            Self::Other(RegKind::Role) => 4097,
            Self::Other(RegKind::Config) => 3735,
            Self::Other(RegKind::Dictionary) => 3770,
            Self::Other(RegKind::Collation) => 4192,
        }
    }

    /// The element type's oid in `pg_type`.
    #[must_use]
    pub const fn type_oid(self) -> u32 {
        match self {
            Self::Class => 2205,
            Self::Proc => 24,
            Self::Type => 2206,
            Self::Other(k) => k.type_oid(),
        }
    }

    /// The byte the codecs write for it: the tags scalar reg values use.
    pub(crate) const fn tag(self) -> u8 {
        match self {
            Self::Class => 100,
            Self::Type => 101,
            Self::Proc => 102,
            Self::Other(k) => k.tag(),
        }
    }

    pub(crate) fn from_tag(tag: u8) -> Option<Self> {
        match tag {
            100 => Some(Self::Class),
            101 => Some(Self::Type),
            102 => Some(Self::Proc),
            k => RegKind::from_tag(k).map(Self::Other),
        }
    }
}

/// A column's type: 93 was `regtype[]` alone, 95 names the element type.
pub(crate) fn write_type(out: &mut Vec<u8>, elem: RegElem) {
    if elem == RegElem::Type {
        out.push(93);
    } else {
        out.push(95);
        out.push(elem.tag());
    }
}

/// The tagged (self-describing) form: tag 69, then the body.
pub(crate) fn write_tagged(out: &mut Vec<u8>, elem: RegElem, items: &[RegItem]) {
    out.push(69);
    write_body(out, elem, items);
}

/// The element type, the count, and each element as presence, oid, name.
pub(crate) fn write_body(out: &mut Vec<u8>, elem: RegElem, items: &[RegItem]) {
    out.push(elem.tag());
    out.extend_from_slice(&(items.len() as u32).to_le_bytes());
    for item in items {
        match item {
            None => out.push(0),
            Some((oid, name)) => {
                out.push(1);
                out.extend_from_slice(&oid.to_le_bytes());
                write_str(out, name);
            }
        }
    }
}

pub(crate) fn tagged_len(items: &[RegItem]) -> usize {
    1 + 1
        + 4
        + items
            .iter()
            .map(|i| i.as_ref().map_or(1, |(_, n)| 1 + 8 + 4 + n.len()))
            .sum::<usize>()
}

impl Cursor<'_> {
    /// A column type after its tag (93 or 95).
    pub(crate) fn read_reg_array_type(&mut self, tag: u8) -> Result<crate::DataType, StorageError> {
        let elem = if tag == 93 {
            Some(RegElem::Type)
        } else {
            let t = self.read_u8()?;
            RegElem::from_tag(t)
        };
        elem.map(crate::DataType::RegArray)
            .ok_or_else(|| StorageError::Corrupt(alloc::string::String::from("reg array type")))
    }

    /// The body after tag 69.
    pub(crate) fn read_reg_array_tagged(&mut self) -> Result<Value<'static>, StorageError> {
        let tag = self.read_u8()?;
        let elem = RegElem::from_tag(tag).ok_or_else(|| {
            StorageError::Corrupt(alloc::format!("unknown object-identifier kind {tag}"))
        })?;
        let n = self.read_u32()? as usize;
        let mut items = Vec::with_capacity(n);
        for _ in 0..n {
            items.push(if self.read_u8()? == 0 {
                None
            } else {
                let oid = self.read_i64()?;
                Some((oid, self.read_str()?.into_boxed_str()))
            });
        }
        Ok(Value::RegArray(elem, items))
    }
}
