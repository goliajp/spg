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
    /// ordered by the database's collation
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
    /// ordered byte by byte
    VarcharC,
    /// an enum's labels, ordered as the enum declares them
    Enum,
}

const ALL: [RangeSub; 24] = [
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
    RangeSub::VarcharC,
    RangeSub::Enum,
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
            Self::Text | Self::TextC | Self::Enum => DataType::Text,
            Self::Varchar | Self::VarcharC => DataType::Varchar(0),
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
        let s = (ALL.iter().copied())
            .find(|s| {
                core::mem::discriminant(&s.element()) == core::mem::discriminant(&ty)
                    && !matches!(s, Self::Text | Self::TextC | Self::VarcharC | Self::Enum)
            })
            .or_else(|| matches!(ty, DataType::Text).then_some(Self::Text))?;
        Some(match (s, c) {
            (Self::Text, true) => Self::TextC,
            (Self::Varchar, true) => Self::VarcharC,
            (s, _) => s,
        })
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
            Self::Sub(s, _) => s.element(),
        }
    }
}

/// A range kind's PostgreSQL names: the range, the multirange and their
/// arrays; a user's range type is named by what holds it.
#[must_use]
pub const fn range_names(k: RangeKind) -> (&'static str, &'static str, &'static str, &'static str) {
    match k {
        RangeKind::Int4 => (
            "int4range",
            "int4multirange",
            "int4range[]",
            "int4multirange[]",
        ),
        RangeKind::Int8 => (
            "int8range",
            "int8multirange",
            "int8range[]",
            "int8multirange[]",
        ),
        RangeKind::Num => ("numrange", "nummultirange", "numrange[]", "nummultirange[]"),
        RangeKind::Ts => ("tsrange", "tsmultirange", "tsrange[]", "tsmultirange[]"),
        RangeKind::TsTz => (
            "tstzrange",
            "tstzmultirange",
            "tstzrange[]",
            "tstzmultirange[]",
        ),
        RangeKind::Date => (
            "daterange",
            "datemultirange",
            "daterange[]",
            "datemultirange[]",
        ),
        RangeKind::Sub(..) => ("anyrange", "anymultirange", "anyarray", "anyarray"),
    }
}

/// A range kind's type oids, as [`range_names`] names them.
#[must_use]
pub const fn range_oids(k: RangeKind) -> (u32, u32, u32, u32) {
    match k {
        RangeKind::Int4 => (3904, 4451, 3905, 6150),
        RangeKind::Int8 => (3926, 4536, 3927, 6157),
        RangeKind::Num => (3906, 4532, 3907, 6151),
        RangeKind::Ts => (3908, 4533, 3909, 6152),
        RangeKind::TsTz => (3910, 4534, 3911, 6153),
        RangeKind::Date => (3912, 4535, 3913, 6155),
        RangeKind::Sub(..) => (3831, 4537, 2277, 2277),
    }
}

/// The `typname` of an array of ranges or multiranges: its element's with a
/// leading underscore; `_text` for any other element type.
#[must_use]
pub fn range_array_typname(e: crate::ArrayElem) -> &'static str {
    let (k, multi) = match e {
        crate::ArrayElem::Range(k) => (k, false),
        crate::ArrayElem::Multirange(k) => (k, true),
        _ => return e.array_typname().unwrap_or("_text"),
    };
    let names: (&str, &str) = match k {
        RangeKind::Int4 => ("_int4range", "_int4multirange"),
        RangeKind::Int8 => ("_int8range", "_int8multirange"),
        RangeKind::Num => ("_numrange", "_nummultirange"),
        RangeKind::Ts => ("_tsrange", "_tsmultirange"),
        RangeKind::TsTz => ("_tstzrange", "_tstzmultirange"),
        RangeKind::Date => ("_daterange", "_datemultirange"),
        RangeKind::Sub(..) => ("_anyrange", "_anymultirange"),
    };
    if multi { names.1 } else { names.0 }
}
