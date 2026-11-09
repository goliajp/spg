//! 9.2.0 — an array whose shape is not one dimension counted from 1, as
//! PostgreSQL's `'[0:1]={1,2}'::int[]`. Its elements stay in the element
//! type's one-dimensional value, so a plain array keeps its own variant and
//! every path that does not know about shapes refuses this one instead of
//! reading it with the wrong bounds.

use alloc::boxed::Box;
use alloc::vec::Vec;

use crate::{DataType, Value};

/// One dimension: its lower bound and its length.
pub type ArrayDim = (i32, u32);

#[derive(Debug, Clone, PartialEq)]
pub struct ShapedArray {
    /// outermost first
    pub dims: Vec<ArrayDim>,
    /// every element in row-major order, as the one-dimensional array value
    pub items: Value<'static>,
}

impl Value<'_> {
    /// `items` laid out as `dims`: the plain value itself when that is one
    /// dimension from 1.
    #[must_use]
    pub fn shaped(dims: Vec<ArrayDim>, items: Value<'static>) -> Value<'static> {
        if matches!(dims.as_slice(), [(1, _)]) {
            return items;
        }
        Value::Shaped(Box::new(ShapedArray { dims, items }))
    }
}

/// The one-dimensional array types a shape can be given: their stored body
/// opens with an element count, which a shape's header stands in front of.
pub const fn shapeable(ty: DataType) -> bool {
    matches!(
        ty,
        DataType::TextArray
            | DataType::IntArray
            | DataType::BigIntArray
            | DataType::OidArray
            | DataType::IntervalArray
            | DataType::BoolArray
            | DataType::SmallIntArray
            | DataType::FloatArray
            | DataType::NumericArray
            | DataType::DateArray
            | DataType::TimestampArray
            | DataType::TimestamptzArray
            | DataType::RealArray
            | DataType::TimeArray
            | DataType::TimeTzArray
            | DataType::InetArray
            | DataType::UuidArray
            | DataType::JsonArray
            | DataType::JsonbArray
            | DataType::VarcharArray
            | DataType::XmlArray
            | DataType::ElemArray(_)
            | DataType::CharArray
            | DataType::BytesArray
            | DataType::MoneyArray
            | DataType::RegArray(_)
    )
}
