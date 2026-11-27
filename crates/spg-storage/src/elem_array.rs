//! Arrays whose elements are kept as their type's text: `cidr[]`,
//! `macaddr[]`, `macaddr8[]`, `bit[]`, `bit varying[]`, `name[]`, `"char"[]`,
//! the range types', the geometric types', `pg_lsn[]`, `xid[]`, `cid[]`,
//! `tid[]`, `tsvector[]` and `tsquery[]`. Each element is the element
//! type's own output form, checked by that type on the way in.

use crate::DataType;
pub use crate::plain_elem::Plain;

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
    /// A range of this kind, or a multirange; a user's range type is named
    /// by the column holding the array.
    Range(crate::RangeKind),
    Multirange(crate::RangeKind),
    /// A geometric, `pg_lsn`, `xid`, `cid`, `tid` or text-search type.
    Plain(Plain),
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
            Self::Range(k) => DataType::Range(k),
            Self::Multirange(k) => DataType::Multirange(k),
            Self::Plain(p) => p.row().1,
        }
    }

    /// The array of `ty` that keeps its elements as text, if it has one.
    #[must_use]
    pub fn array_of(ty: DataType) -> Option<DataType> {
        Self::of_scalar(ty).map(DataType::ElemArray)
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
            DataType::Range(k) => Self::Range(k),
            DataType::Multirange(k) => Self::Multirange(k),
            _ => Self::Plain(Plain::of_scalar(ty)?),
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
            Self::Range(k) => crate::range_sub::range_names(k).0,
            Self::Multirange(k) => crate::range_sub::range_names(k).1,
            Self::Plain(p) => p.row().2,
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
            Self::Range(k) => crate::range_sub::range_names(k).2,
            Self::Multirange(k) => crate::range_sub::range_names(k).3,
            Self::Plain(p) => p.row().3,
        }
    }

    /// The byte between its elements in an array's text: `;` for `box`, whose
    /// own text holds commas, else `,`.
    #[must_use]
    pub const fn delimiter(self) -> u8 {
        if matches!(self, Self::Plain(Plain::PgBox)) {
            b';'
        } else {
            b','
        }
    }

    /// The array type's `typname`, for one whose array is named after it.
    #[must_use]
    pub const fn array_typname(self) -> Option<&'static str> {
        match self {
            Self::Plain(p) => Some(p.row().4),
            _ => None,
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
            Self::Range(k) => crate::range_sub::range_oids(k).2,
            Self::Multirange(k) => crate::range_sub::range_oids(k).3,
            Self::Plain(p) => p.row().6,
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
            Self::Range(k) => crate::range_sub::range_oids(k).0,
            Self::Multirange(k) => crate::range_sub::range_oids(k).1,
            Self::Plain(p) => p.row().5,
        }
    }

    /// The byte the image writes for it: a range's 16 past its kind's, a
    /// multirange's 128 past it.
    #[must_use]
    pub fn tag(self) -> u8 {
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
            Self::Range(k) => 16 + k.tag(),
            Self::Multirange(k) => 128 + k.tag(),
            Self::Plain(p) => 32 + p as u8,
        }
    }

    /// The number of a user range type this is an array of, which its
    /// encoding writes after the tag.
    #[must_use]
    pub fn range_number(self) -> Option<u16> {
        match self {
            Self::Range(k) | Self::Multirange(k) => k.number(),
            _ => None,
        }
    }

    /// The element type with the number read after its tag.
    #[must_use]
    pub fn range_numbered(self, n: u16) -> Self {
        match self {
            Self::Range(k) => Self::Range(k.numbered(n)),
            Self::Multirange(k) => Self::Multirange(k.numbered(n)),
            e => e,
        }
    }

    /// The element type a tag names.
    #[must_use]
    pub fn from_tag(tag: u8) -> Option<Self> {
        match tag {
            128.. => crate::RangeKind::from_tag(tag - 128).map(Self::Multirange),
            32..=79 => Plain::at(usize::from(tag - 32)).map(Self::Plain),
            16.. => crate::RangeKind::from_tag(tag - 16).map(Self::Range),
            _ => Self::ALL.get(usize::from(tag)).copied(),
        }
    }
}
