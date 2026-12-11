//! The built-in range and multirange constructors' types, and `lower` and
//! `upper` of a range or multirange: a bound is of the range's element type.

use spg_storage::{DataType, RangeKind};

pub(super) fn function(name: &str, arg: DataType) -> Option<DataType> {
    match arg {
        DataType::Range(k) | DataType::Multirange(k) if matches!(name, "lower" | "upper") => {
            Some(k.element())
        }
        _ => None,
    }
}

/// The type a built-in range or multirange constructor named `name` makes.
pub(super) fn constructor(name: &str) -> Option<DataType> {
    let (kind, multi) = match name {
        "int4range" => (RangeKind::Int4, false),
        "int8range" => (RangeKind::Int8, false),
        "numrange" => (RangeKind::Num, false),
        "tsrange" => (RangeKind::Ts, false),
        "tstzrange" => (RangeKind::TsTz, false),
        "daterange" => (RangeKind::Date, false),
        "int4multirange" => (RangeKind::Int4, true),
        "int8multirange" => (RangeKind::Int8, true),
        "nummultirange" => (RangeKind::Num, true),
        "tsmultirange" => (RangeKind::Ts, true),
        "tstzmultirange" => (RangeKind::TsTz, true),
        "datemultirange" => (RangeKind::Date, true),
        _ => return None,
    };
    Some(if multi {
        DataType::Multirange(kind)
    } else {
        DataType::Range(kind)
    })
}
