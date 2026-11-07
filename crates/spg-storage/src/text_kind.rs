//! Types whose cells are the text PostgreSQL prints for them, each with its
//! own type identity: what a column declares, `pg_typeof` and the catalogs
//! report, and what an assignment from another type is checked against.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextKind {
    JsonPath,
    RefCursor,
    PgSnapshot,
    TxidSnapshot,
}

impl TextKind {
    pub const ALL: [Self; 4] = [
        Self::JsonPath,
        Self::RefCursor,
        Self::PgSnapshot,
        Self::TxidSnapshot,
    ];

    pub const fn type_name(self) -> &'static str {
        match self {
            Self::JsonPath => "jsonpath",
            Self::RefCursor => "refcursor",
            Self::PgSnapshot => "pg_snapshot",
            Self::TxidSnapshot => "txid_snapshot",
        }
    }

    /// The type's oid in `pg_type`.
    pub const fn type_oid(self) -> u32 {
        match self {
            Self::JsonPath => 4072,
            Self::RefCursor => 1790,
            Self::PgSnapshot => 5038,
            Self::TxidSnapshot => 2970,
        }
    }

    pub fn from_type_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|k| k.type_name().eq_ignore_ascii_case(name))
    }

    pub(crate) const fn tag(self) -> u8 {
        self as u8
    }

    pub(crate) fn from_tag(tag: u8) -> Option<Self> {
        Self::ALL.get(usize::from(tag)).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::TextKind;
    use crate::DataType;
    use crate::codec::{Cursor, write_data_type};

    #[test]
    fn every_text_kind_reads_back_as_written() {
        for kind in TextKind::ALL {
            let mut out = alloc::vec::Vec::new();
            write_data_type(&mut out, DataType::TextTyped(kind));
            let mut cur = Cursor::new(&out);
            assert_eq!(cur.read_data_type().unwrap(), DataType::TextTyped(kind));
        }
    }
}
