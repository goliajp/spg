//! The types whose arrays hold only their elements' text, and how a
//! column type is written.

use core::fmt;

use super::{ColumnTypeName, RangeKindAst, VecEncoding};

impl ColumnTypeName {
    /// The types whose arrays are only their elements' text.
    pub const PLAIN_ELEMS: [Self; 10] = [
        Self::Point,
        Self::Lseg,
        Self::Path,
        Self::PgBox,
        Self::Polygon,
        Self::Line,
        Self::Circle,
        Self::Xid,
        Self::TsVector,
        Self::TsQuery,
    ];
}

impl fmt::Display for ColumnTypeName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SmallInt => f.write_str("SMALLINT"),
            Self::Int => f.write_str("INT"),
            Self::BigInt => f.write_str("BIGINT"),
            Self::Float => f.write_str("FLOAT"),
            Self::Real => f.write_str("REAL"),
            Self::Text => f.write_str("TEXT"),
            Self::Name => f.write_str("name"),
            Self::Xid => f.write_str("xid"),
            Self::Xid8 => f.write_str("xid8"),
            Self::Reg(name) => f.write_str(name),
            Self::RegArray(name) => write!(f, "{name}[]"),
            Self::Oid => f.write_str("oid"),
            Self::Varchar(n) => write!(f, "VARCHAR({n})"),
            Self::Char(n) => write!(f, "CHAR({n})"),
            Self::Bool => f.write_str("BOOL"),
            Self::Vector { dim, encoding } => match (encoding, dim) {
                (VecEncoding::F32, 0) => f.write_str("VECTOR"),
                (VecEncoding::F32, _) => write!(f, "VECTOR({dim})"),
                (VecEncoding::Sq8, _) => write!(f, "VECTOR({dim}) USING SQ8"),
                (VecEncoding::F16, 0) => f.write_str("HALFVEC"),
                (VecEncoding::F16, _) => write!(f, "HALFVEC({dim})"),
            },
            Self::Json => f.write_str("JSON"),
            Self::Jsonb => f.write_str("JSONB"),
            Self::Bytes => f.write_str("BYTEA"),
            Self::TextArray => f.write_str("TEXT[]"),
            Self::IntArray => f.write_str("INT[]"),
            Self::BigIntArray => f.write_str("BIGINT[]"),
            Self::OidArray => f.write_str("oid[]"),
            Self::TsVector => f.write_str("TSVECTOR"),
            Self::TsQuery => f.write_str("TSQUERY"),
            Self::Uuid => f.write_str("UUID"),
            // a bare NUMERIC is held with precision 0, which no written type has
            Self::Numeric(0, _) => f.write_str("NUMERIC"),
            Self::Numeric(p, s) => {
                if *s == 0 {
                    write!(f, "NUMERIC({p})")
                } else {
                    write!(f, "NUMERIC({p}, {s})")
                }
            }
            Self::Date => f.write_str("DATE"),
            Self::Timestamp => f.write_str("TIMESTAMP"),
            Self::Timestamptz => f.write_str("TIMESTAMPTZ"),
            Self::Time => f.write_str("TIME"),
            Self::Year => f.write_str("YEAR"),
            Self::TimeTz => f.write_str("TIMETZ"),
            Self::Money => f.write_str("MONEY"),
            Self::Range(k) => f.write_str(match k {
                RangeKindAst::Int4 => "INT4RANGE",
                RangeKindAst::Int8 => "INT8RANGE",
                RangeKindAst::Num => "NUMRANGE",
                RangeKindAst::Ts => "TSRANGE",
                RangeKindAst::TsTz => "TSTZRANGE",
                RangeKindAst::Date => "DATERANGE",
            }),
            Self::Hstore => f.write_str("HSTORE"),
            Self::Interval => f.write_str("INTERVAL"),
            Self::IntervalArray => f.write_str("INTERVAL[]"),
            Self::BoolArray => f.write_str("BOOL[]"),
            Self::SmallIntArray => f.write_str("SMALLINT[]"),
            Self::FloatArray => f.write_str("FLOAT[]"),
            Self::NumericArray => f.write_str("NUMERIC[]"),
            Self::DateArray => f.write_str("DATE[]"),
            Self::TimestampArray => f.write_str("TIMESTAMP[]"),
            Self::TimestamptzArray => f.write_str("TIMESTAMPTZ[]"),
            Self::UuidArray => f.write_str("UUID[]"),
            Self::JsonArray => f.write_str("JSON[]"),
            Self::JsonbArray => f.write_str("JSONB[]"),
            Self::BytesArray => f.write_str("BYTEA[]"),
            Self::VarcharArray => f.write_str("VARCHAR[]"),
            Self::CharArray => f.write_str("CHAR[]"),
            Self::RealArray => f.write_str("REAL[]"),
            Self::TimeArray => f.write_str("TIME[]"),
            Self::TimeTzArray => f.write_str("TIMETZ[]"),
            Self::InetArray => f.write_str("INET[]"),
            Self::CidrArray => f.write_str("CIDR[]"),
            Self::MacaddrArray => f.write_str("MACADDR[]"),
            Self::Macaddr8Array => f.write_str("MACADDR8[]"),
            Self::BitArray => f.write_str("BIT[]"),
            Self::VarbitArray => f.write_str("BIT VARYING[]"),
            Self::NameArray => f.write_str("NAME[]"),
            Self::Char1Array => f.write_str("\"char\"[]"),
            Self::VectorArray(VecEncoding::F16) => f.write_str("HALFVEC[]"),
            Self::VectorArray(_) => f.write_str("VECTOR[]"),
            Self::HstoreArray => f.write_str("HSTORE[]"),
            Self::XmlArray => f.write_str("XML[]"),
            Self::Multirange(k) => f.write_str(match k {
                RangeKindAst::Int4 => "INT4MULTIRANGE",
                RangeKindAst::Int8 => "INT8MULTIRANGE",
                RangeKindAst::Num => "NUMMULTIRANGE",
                RangeKindAst::Ts => "TSMULTIRANGE",
                RangeKindAst::TsTz => "TSTZMULTIRANGE",
                RangeKindAst::Date => "DATEMULTIRANGE",
            }),
            Self::RangeArray(k) => write!(f, "{}[]", Self::Range(*k)),
            Self::MultirangeArray(k) => write!(f, "{}[]", Self::Multirange(*k)),
            Self::Point => f.write_str("POINT"),
            Self::Lseg => f.write_str("LSEG"),
            Self::Path => f.write_str("PATH"),
            Self::PgBox => f.write_str("BOX"),
            Self::Polygon => f.write_str("POLYGON"),
            Self::Line => f.write_str("LINE"),
            Self::Circle => f.write_str("CIRCLE"),
            Self::Inet => f.write_str("INET"),
            Self::Cidr => f.write_str("CIDR"),
            Self::Macaddr => f.write_str("MACADDR"),
            Self::Macaddr8 => f.write_str("MACADDR8"),
            Self::Bit(0) => f.write_str("BIT"),
            Self::Bit(n) => write!(f, "BIT({n})"),
            Self::BitVarying(0) => f.write_str("VARBIT"),
            Self::BitVarying(n) => write!(f, "VARBIT({n})"),
            Self::Xml => f.write_str("XML"),
            Self::Char1 => f.write_str("\"char\""),
            Self::MoneyArray => f.write_str("MONEY[]"),
            Self::PlainArray(e) => write!(f, "{e}[]"),
            Self::IntArray2D => f.write_str("INT[][]"),
            Self::BigIntArray2D => f.write_str("BIGINT[][]"),
            Self::TextArray2D => f.write_str("TEXT[][]"),
            Self::BoolArray2D => f.write_str("BOOL[][]"),
        }
    }
}
