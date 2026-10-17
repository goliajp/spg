//! WAL file names from LSNs, as PostgreSQL 18 names its 16 MB segments:
//! eight hex digits each of the timeline, the high and the low half of the
//! segment number. SPG has the one timeline.

use alloc::string::String;

pub(crate) const SEGMENT: u64 = 16 * 1024 * 1024;
const PER_ID: u64 = 0x1_0000_0000 / SEGMENT;
const TIMELINE: u64 = 1;

/// The LSN a value is, written or held.
pub(crate) fn lsn_of(v: &spg_storage::Value) -> Option<u64> {
    match v {
        spg_storage::Value::PgLsn(n) => Some(*n),
        spg_storage::Value::Text(s) => crate::conversions::parse_pg_lsn_text(s),
        _ => None,
    }
}

/// The file the byte at `lsn` is in.
pub(crate) fn file_name(lsn: u64) -> String {
    let seg = lsn / SEGMENT;
    alloc::format!("{TIMELINE:08X}{:08X}{:08X}", seg / PER_ID, seg % PER_ID)
}

/// `name`'s segment number and timeline; `None` for a name that is not
/// twenty-four hex digits.
pub(crate) fn split(name: &str) -> Option<(u64, u64)> {
    if name.len() != 24 || !name.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let part = |r: core::ops::Range<usize>| u64::from_str_radix(&name[r], 16).ok();
    Some((part(8..16)? * PER_ID + part(16..24)?, part(0..8)?))
}
