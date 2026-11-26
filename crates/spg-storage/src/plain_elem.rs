//! The element types of arrays read and written by their scalar types'
//! input and output alone: the geometric types, `pg_lsn`, `xid`, `cid`,
//! `tid`, `tsvector` and `tsquery`.

use crate::DataType;

/// An element type read and written by its scalar type's input and output alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Plain {
    Point,
    Lseg,
    Path,
    PgBox,
    Polygon,
    Line,
    Circle,
    PgLsn,
    Xid,
    Cid,
    Tid,
    TsVector,
    TsQuery,
}

/// Each [`Plain`], in the order of the enum: its scalar type, its name, its
/// array's name and typname, and the oids of the two. A tag is 32 past its place.
type PlainRow = (
    Plain,
    DataType,
    &'static str,
    &'static str,
    &'static str,
    u32,
    u32,
);
const PLAIN: [PlainRow; 13] = [
    (
        Plain::Point,
        DataType::Point,
        "point",
        "point[]",
        "_point",
        600,
        1017,
    ),
    (
        Plain::Lseg,
        DataType::Lseg,
        "lseg",
        "lseg[]",
        "_lseg",
        601,
        1018,
    ),
    (
        Plain::Path,
        DataType::Path,
        "path",
        "path[]",
        "_path",
        602,
        1019,
    ),
    (
        Plain::PgBox,
        DataType::PgBox,
        "box",
        "box[]",
        "_box",
        603,
        1020,
    ),
    (
        Plain::Polygon,
        DataType::Polygon,
        "polygon",
        "polygon[]",
        "_polygon",
        604,
        1027,
    ),
    (
        Plain::Line,
        DataType::Line,
        "line",
        "line[]",
        "_line",
        628,
        629,
    ),
    (
        Plain::Circle,
        DataType::Circle,
        "circle",
        "circle[]",
        "_circle",
        718,
        719,
    ),
    (
        Plain::PgLsn,
        DataType::PgLsn,
        "pg_lsn",
        "pg_lsn[]",
        "_pg_lsn",
        3220,
        3221,
    ),
    (Plain::Xid, DataType::Xid, "xid", "xid[]", "_xid", 28, 1011),
    (Plain::Cid, DataType::Cid, "cid", "cid[]", "_cid", 29, 1012),
    (Plain::Tid, DataType::Tid, "tid", "tid[]", "_tid", 27, 1010),
    (
        Plain::TsVector,
        DataType::TsVector,
        "tsvector",
        "tsvector[]",
        "_tsvector",
        3614,
        3643,
    ),
    (
        Plain::TsQuery,
        DataType::TsQuery,
        "tsquery",
        "tsquery[]",
        "_tsquery",
        3615,
        3645,
    ),
];

impl Plain {
    /// The one whose scalar type is `ty`.
    pub(crate) fn of_scalar(ty: DataType) -> Option<Self> {
        PLAIN.iter().find(|r| r.1 == ty).map(|r| r.0)
    }

    /// The one in place `i` of [`PLAIN`].
    pub(crate) fn at(i: usize) -> Option<Self> {
        PLAIN.get(i).map(|r| r.0)
    }

    /// Its row of [`PLAIN`], which lists them in their order.
    pub(crate) const fn row(self) -> &'static PlainRow {
        &PLAIN[self as usize]
    }
}
