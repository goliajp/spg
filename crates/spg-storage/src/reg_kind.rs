//! The reg* types beyond `regclass`, `regtype` and `regproc`: an oid that
//! names a function by signature, an operator, a schema, a role, a text
//! search configuration or dictionary, or a collation.

/// Which object a [`crate::Value::Reg`] names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RegKind {
    Procedure,
    Oper,
    Operator,
    Namespace,
    Role,
    Config,
    Dictionary,
    Collation,
}

impl RegKind {
    pub const ALL: [Self; 8] = [
        Self::Procedure,
        Self::Oper,
        Self::Operator,
        Self::Namespace,
        Self::Role,
        Self::Config,
        Self::Dictionary,
        Self::Collation,
    ];

    /// The type's name, as `pg_typeof` prints it.
    pub const fn type_name(self) -> &'static str {
        match self {
            Self::Procedure => "regprocedure",
            Self::Oper => "regoper",
            Self::Operator => "regoperator",
            Self::Namespace => "regnamespace",
            Self::Role => "regrole",
            Self::Config => "regconfig",
            Self::Dictionary => "regdictionary",
            Self::Collation => "regcollation",
        }
    }

    /// The type's oid in `pg_type`.
    pub const fn type_oid(self) -> u32 {
        match self {
            Self::Procedure => 2202,
            Self::Oper => 2203,
            Self::Operator => 2204,
            Self::Namespace => 4089,
            Self::Role => 4096,
            Self::Config => 3734,
            Self::Dictionary => 3769,
            Self::Collation => 4191,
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
    use super::RegKind;
    use crate::DataType;
    use crate::codec::{Cursor, write_data_type};

    #[test]
    fn every_reg_type_and_regtype_array_read_back_as_written() {
        let types: alloc::vec::Vec<DataType> = RegKind::ALL
            .into_iter()
            .map(DataType::Reg)
            .chain([
                DataType::RegArray(crate::RegElem::Type),
                DataType::RegArray(crate::RegElem::Class),
                DataType::RegArray(crate::RegElem::Other(RegKind::Role)),
            ])
            .collect();
        for ty in types {
            let mut out = alloc::vec::Vec::new();
            write_data_type(&mut out, ty);
            let mut cur = Cursor::new(&out);
            assert_eq!(cur.read_data_type().unwrap(), ty);
        }
    }
}
