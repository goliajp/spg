//! A text argument where a built-in takes a number: an unknown-type string
//! literal takes the parameter's type (`abs('-7')`). The ambiguous names
//! (`trunc`, `mod`, `div`) are left out to error as on PostgreSQL.

use alloc::vec::Vec;

use spg_storage::{DataType, Value};

use super::ids;

#[derive(Clone, Copy)]
enum Co {
    Numeric,
    Int,
    Float,
}

/// The arguments with each text one at a numeric parameter of built-in
/// `id` converted; `None` when there is none to convert.
pub(super) fn coerced<'a>(id: u16, args: &[Value<'a>]) -> Option<Vec<Value<'a>>> {
    use Co::{Float, Int, Numeric};
    let spec: &[Option<Co>] = match id {
        ids::abs | ids::sign | ids::ceil | ids::ceiling | ids::floor | ids::exp | ids::ln => {
            &[Some(Numeric)]
        }
        // sqrt/cbrt over an unknown string resolve to the double overload
        // (`sqrt('16')` is double `4`, not numeric `4.0000…`); a numeric
        // argument still reaches sqrt's numeric path
        ids::sqrt | ids::cbrt => &[Some(Float)],
        ids::round => &[Some(Numeric), Some(Int)],
        // likewise double: `power('2', '3')` is `8`, not numeric `8.0000…`;
        // log of two has only the numeric overload
        ids::log if args.len() == 2 => &[Some(Numeric), Some(Numeric)],
        ids::power | ids::pow | ids::log => &[Some(Float), Some(Float)],
        ids::left | ids::right | ids::repeat => &[None, Some(Int)],
        ids::lpad | ids::rpad => &[None, Some(Int), None],
        _ => return None,
    };
    let mut new_args: Option<Vec<Value<'a>>> = None;
    for (i, arg) in args.iter().enumerate() {
        if let (Value::Text(s), Some(co)) = (arg, spec.get(i).copied().flatten()) {
            let target = match co {
                Numeric => DataType::Numeric {
                    precision: 0,
                    scale: 0,
                },
                Int => DataType::Int,
                Float => DataType::Float,
            };
            if let Ok(coerced) =
                crate::conversions::coerce_value(Value::text(s.as_ref()), target, "", 0)
            {
                new_args.get_or_insert_with(|| args.to_vec())[i] = coerced;
            }
        }
    }
    new_args
}
