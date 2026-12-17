//! How index keys order: by class, integers first and NULL last, then by
//! value. An all-zero date or timestamp belongs to the integers, just after
//! the integer its column keys `-infinity` by, so before every finite date.

use core::cmp::Ordering;

use crate::IndexKey;

impl IndexKey {
    const fn class(&self) -> u8 {
        match self {
            Self::Int(_) | Self::ZeroDate | Self::ZeroTimestamp => 0,
            Self::Text(_) => 1,
            Self::Bool(_) => 2,
            Self::Uuid(_) => 3,
            Self::Bytes(_) => 4,
            Self::Numeric(_) => 5,
            Self::Null => 6,
        }
    }

    /// A key of the integer class by its place there: an integer, then
    /// whether it is the all-zero value after it.
    const fn place(&self) -> (i64, bool) {
        match self {
            Self::Int(n) => (*n, false),
            Self::ZeroDate => (i32::MIN as i64, true),
            _ => (i64::MIN, true),
        }
    }
}

impl Ord for IndexKey {
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Int(a), Self::Int(b)) => a.cmp(b),
            (Self::Text(a), Self::Text(b)) => a.cmp(b),
            (Self::Bool(a), Self::Bool(b)) => a.cmp(b),
            (Self::Uuid(a), Self::Uuid(b)) => a.cmp(b),
            (Self::Bytes(a), Self::Bytes(b)) => a.cmp(b),
            (Self::Numeric(a), Self::Numeric(b)) => a.cmp(b),
            (a, b) => match a.class().cmp(&b.class()) {
                Ordering::Equal if a.class() == 0 => a.place().cmp(&b.place()),
                by_class => by_class,
            },
        }
    }
}

impl PartialOrd for IndexKey {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
