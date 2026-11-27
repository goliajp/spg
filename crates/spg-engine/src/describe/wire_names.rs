//! Type names for the wire OIDs a parameter is deduced to have.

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
