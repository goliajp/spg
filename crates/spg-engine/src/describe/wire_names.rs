//! The wire OIDs of a parameter's types, and their type names.

use spg_storage::DataType;

/// The PG type name for a wire OID, for a conflicting parameter's message. Only the
/// families `wire_oid_for` can produce need a name here.
pub(super) fn oid_type_name(oid: u32) -> alloc::string::String {
    alloc::string::String::from(match oid {
        16 => "boolean",
        21 => "smallint",
        23 => "integer",
        20 => "bigint",
        25 => "text",
        700 => "real",
        701 => "double precision",
        1082 => "date",
        1114 => "timestamp without time zone",
        1184 => "timestamp with time zone",
        1700 => "numeric",
        2950 => "uuid",
        17 => "bytea",
        114 => "json",
        3802 => "jsonb",
        _ => "unknown",
    })
}

/// v7.38.4 — the wire OID a bare literal gives a placeholder it is
/// compared against. PG types an undecorated integer literal `integer`,
/// which is the whole of the "integer versus bigint" conflict; anything
/// whose type is not obvious from the literal alone contributes nothing rather than a guess.
pub(super) fn literal_wire_oid(lit: &spg_sql::ast::Literal) -> Option<u32> {
    use spg_sql::ast::Literal as L;
    match lit {
        L::Integer(_) => Some(23),
        L::Float(_) => Some(701),
        L::Bool(_) => Some(16),
        _ => None,
    }
}

/// v7.39 — PG type OID for a column DataType, for ParameterDescription.
/// Only the families drivers actually bind; anything else keeps the TEXT fallback upstream.
pub(super) fn wire_oid_for(ty: DataType) -> u32 {
    match ty {
        DataType::Bool => 16,
        DataType::SmallInt => 21,
        DataType::Int => 23,
        DataType::BigInt => 20,
        DataType::Real => 700,
        DataType::Float => 701,
        DataType::Numeric { .. } => 1700,
        DataType::Date => 1082,
        DataType::Time => 1083,
        DataType::Timestamp => 1114,
        DataType::Timestamptz => 1184,
        DataType::Uuid => 2950,
        DataType::Bytes => 17,
        DataType::Json => 114,
        DataType::Jsonb => 3802,
        _ => 25,
    }
}
