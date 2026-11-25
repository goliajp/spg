//! The subtype of a range type a user declares (`CREATE TYPE r AS RANGE
//! (subtype = …)`). Such a range is continuous whatever its subtype, unlike
//! the built-in `int4range` and `daterange`, which a range over the same
//! subtype is not; and a text range orders its bounds by the collation the
//! type names, so a "C" one is its own subtype here.

use crate::{DataType, RangeKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RangeSub {
    Float8,
    Float4,
    Int2,
    Int4,
    Int8,
    Numeric,
    /// ordered by the database's collation
    Text,
    /// ordered byte by byte
    TextC,
    Varchar,
    Bytea,
    Date,
    Time,
    TimeTz,
    Timestamp,
    Timestamptz,
    Interval,
    Uuid,
    Inet,
    Bool,
    Oid,
    Name,
    Money,
}

const ALL: [RangeSub; 22] = [
    RangeSub::Float8,
    RangeSub::Float4,
    RangeSub::Int2,
    RangeSub::Int4,
    RangeSub::Int8,
    RangeSub::Numeric,
    RangeSub::Text,
    RangeSub::TextC,
    RangeSub::Varchar,
    RangeSub::Bytea,
    RangeSub::Date,
    RangeSub::Time,
    RangeSub::TimeTz,
    RangeSub::Timestamp,
    RangeSub::Timestamptz,
    RangeSub::Interval,
    RangeSub::Uuid,
    RangeSub::Inet,
    RangeSub::Bool,
    RangeSub::Oid,
    RangeSub::Name,
    RangeSub::Money,
];

impl RangeSub {
    /// The byte this subtype is stored as, after the range tags of the built-in kinds.
    #[must_use]
    pub fn tag(self) -> u8 {
        let i = ALL.iter().position(|s| *s == self).expect("listed");
        64 + u8::try_from(i).expect("fewer than 192")
    }

    #[must_use]
    pub fn from_tag(t: u8) -> Option<Self> {
        ALL.get(usize::from(t.checked_sub(64)?)).copied()
    }

    /// The type a bound has.
    #[must_use]
    pub const fn element(self) -> DataType {
        match self {
            Self::Float8 => DataType::Float,
            Self::Float4 => DataType::Real,
            Self::Int2 => DataType::SmallInt,
            Self::Int4 => DataType::Int,
            Self::Int8 => DataType::BigInt,
            Self::Numeric => DataType::Numeric {
                precision: 0,
                scale: 0,
            },
            Self::Text | Self::TextC => DataType::Text,
            Self::Varchar => DataType::Varchar(0),
            Self::Bytea => DataType::Bytes,
            Self::Date => DataType::Date,
            Self::Time => DataType::Time,
            Self::TimeTz => DataType::TimeTz,
            Self::Timestamp => DataType::Timestamp,
            Self::Timestamptz => DataType::Timestamptz,
            Self::Interval => DataType::Interval,
            Self::Uuid => DataType::Uuid,
            Self::Inet => DataType::Inet,
            Self::Bool => DataType::Bool,
            Self::Oid => DataType::Oid,
            Self::Name => DataType::Name,
            Self::Money => DataType::Money,
        }
    }

    /// The subtype for a bound of type `ty`, a text one ordered byte by byte when `c`.
    #[must_use]
    pub fn of(ty: DataType, c: bool) -> Option<Self> {
        let text = if c { Self::TextC } else { Self::Text };
        (ALL.iter().copied())
            .find(|s| {
                core::mem::discriminant(&s.element()) == core::mem::discriminant(&ty)
                    && !matches!(s, Self::Text | Self::TextC)
            })
            .or_else(|| matches!(ty, DataType::Text).then_some(text))
    }
}

impl RangeKind {
    /// The type a bound of a range of this kind has.
    #[must_use]
    pub const fn element(self) -> DataType {
        match self {
            Self::Int4 => DataType::Int,
            Self::Int8 => DataType::BigInt,
            Self::Num => DataType::Numeric {
                precision: 0,
                scale: 0,
            },
            Self::Ts => DataType::Timestamp,
            Self::TsTz => DataType::Timestamptz,
            Self::Date => DataType::Date,
            Self::Sub(s) => s.element(),
        }
    }
}
