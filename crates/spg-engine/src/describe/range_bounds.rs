//! `lower` and `upper` of a range: a bound of a range of instants with a
//! zone is one too, and is shown with its zone.

use spg_storage::{DataType, RangeKind};

pub(super) fn function(name: &str, arg: DataType) -> Option<DataType> {
    (matches!(name, "lower" | "upper") && arg == DataType::Range(RangeKind::TsTz))
        .then_some(DataType::Timestamptz)
}
