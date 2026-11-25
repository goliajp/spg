//! Arrays whose elements are kept as their type's text: `cidr[]`,
//! `macaddr[]`, `macaddr8[]`, `bit[]`, `bit varying[]`, `name[]`, `"char"[]`. Each element is the
//! element type's own output form, checked by that type on the way in.

use crate::DataType;

/// The element type of a [`DataType::ElemArray`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArrayElem {
    Cidr,
    Macaddr,
    Macaddr8,
    Bit,
    Varbit,
    Name,
    /// pgvector's `vector[]` and `halfvec[]`, and hstore's `hstore[]`: an
    /// element's dimension is the column's element length. On the wire
    /// they are `text[]`, as their elements are `text`; the catalog gives
    /// their own oids, an extension's, numbered where it is installed.
    Vector,
    Halfvec,
    Hstore,
    /// The one-byte `"char"`.
    Char,
}

impl ArrayElem {
    /// Every element type, in tag order.
    pub const ALL: [Self; 10] = [
        Self::Cidr,
        Self::Macaddr,
        Self::Macaddr8,
        Self::Bit,
        Self::Varbit,
        Self::Name,
        Self::Vector,
        Self::Halfvec,
        Self::Hstore,
        Self::Char,
    ];

    /// The element's scalar type, unconstrained in length.
    #[must_use]
    pub const fn scalar(self) -> DataType {
        match self {
            Self::Cidr => DataType::Cidr,
            Self::Macaddr => DataType::Macaddr,
            Self::Macaddr8 => DataType::Macaddr8,
            Self::Bit => DataType::Bit(0),
            Self::Varbit => DataType::BitVarying(0),
            Self::Name => DataType::Name,
            Self::Vector => DataType::Vector {
                dim: 0,
                encoding: crate::VecEncoding::F32,
            },
            Self::Halfvec => DataType::Vector {
                dim: 0,
                encoding: crate::VecEncoding::F16,
            },
            Self::Hstore => DataType::Hstore,
            Self::Char => DataType::Char1,
        }
    }

    /// The element type whose scalar is `ty`, if it has such an array.
    #[must_use]
    pub fn of_scalar(ty: DataType) -> Option<Self> {
        Some(match ty {
            DataType::Cidr => Self::Cidr,
            DataType::Macaddr => Self::Macaddr,
            DataType::Macaddr8 => Self::Macaddr8,
            DataType::Bit(_) => Self::Bit,
            DataType::BitVarying(_) => Self::Varbit,
            DataType::Name => Self::Name,
            DataType::Vector {
                encoding: crate::VecEncoding::F16,
                ..
            } => Self::Halfvec,
            DataType::Vector { .. } => Self::Vector,
            DataType::Hstore => Self::Hstore,
            DataType::Char1 => Self::Char,
            _ => return None,
        })
    }

    /// The element's PostgreSQL type name.
    #[must_use]
    pub const fn pg_name(self) -> &'static str {
        match self {
            Self::Cidr => "cidr",
            Self::Macaddr => "macaddr",
            Self::Macaddr8 => "macaddr8",
            Self::Bit => "bit",
            Self::Varbit => "bit varying",
            Self::Name => "name",
            Self::Vector => "vector",
            Self::Halfvec => "halfvec",
            Self::Hstore => "hstore",
            Self::Char => "\"char\"",
        }
    }

    /// The array type's PostgreSQL name, as `pg_typeof` gives it.
    #[must_use]
    pub const fn array_pg_name(self) -> &'static str {
        match self {
            Self::Cidr => "cidr[]",
            Self::Macaddr => "macaddr[]",
            Self::Macaddr8 => "macaddr8[]",
            Self::Bit => "bit[]",
            Self::Varbit => "bit varying[]",
            Self::Name => "name[]",
            Self::Vector => "vector[]",
            Self::Halfvec => "halfvec[]",
            Self::Hstore => "hstore[]",
            Self::Char => "\"char\"[]",
        }
    }

    /// The array type's OID.
    #[must_use]
    pub const fn array_oid(self) -> u32 {
        match self {
            Self::Cidr => 651,
            Self::Macaddr => 1040,
            Self::Macaddr8 => 775,
            Self::Bit => 1561,
            Self::Varbit => 1563,
            Self::Name => 1003,
            Self::Vector | Self::Halfvec | Self::Hstore => 1009,
            Self::Char => 1002,
        }
    }

    /// The element type's OID.
    #[must_use]
    pub const fn elem_oid(self) -> u32 {
        match self {
            Self::Cidr => 650,
            Self::Macaddr => 829,
            Self::Macaddr8 => 774,
            Self::Bit => 1560,
            Self::Varbit => 1562,
            Self::Name => 19,
            Self::Vector | Self::Halfvec | Self::Hstore => 25,
            Self::Char => 18,
        }
    }

    /// The byte the image writes for it.
    #[must_use]
    pub const fn tag(self) -> u8 {
        match self {
            Self::Cidr => 0,
            Self::Macaddr => 1,
            Self::Macaddr8 => 2,
            Self::Bit => 3,
            Self::Varbit => 4,
            Self::Name => 5,
            Self::Vector => 6,
            Self::Halfvec => 7,
            Self::Hstore => 8,
            Self::Char => 9,
        }
    }

    /// The element type a tag names.
    #[must_use]
    pub fn from_tag(tag: u8) -> Option<Self> {
        Self::ALL.get(usize::from(tag)).copied()
    }
}
