//! The column type of a set-returning function with one column.

use spg_storage::DataType;

/// The type a set-returning function's single column carries, for the names this build knows.
///
/// v7.40.10 — one place, because Describe and the executor disagreeing
/// about it is the failure being fixed, pointed the other way. Anything
/// unknown is TEXT, which is what the SRFs outside this list return.
pub(super) fn srf_column_type(fname: &str) -> DataType {
    match fname.to_ascii_lowercase().as_str() {
        "generate_series" | "generate_subscripts" => DataType::BigInt,
        "jsonb_array_elements" | "json_array_elements" => DataType::Json,
        _ => DataType::Text,
    }
}
