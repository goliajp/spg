//! Comparing two records, as PostgreSQL 18.6 does: field by field, stopping
//! at the first that differs. A field whose type on one side is not its type
//! on the other cannot be compared, nor a field both sides leave `unknown`,
//! nor records of two lengths whose common fields are equal; but a field
//! after one that differs is never looked at.

use alloc::string::String;
use alloc::vec::Vec;
use core::cmp::Ordering;

use spg_sql::ast::BinOp;
use spg_storage::Value;

use crate::eval::EvalError;

mod database;
mod written;
pub(crate) use database::set_statement;
pub(crate) use written::{binary, check_any_all, rebuilt, refuse_constants, written};

/// The type of each field an expression's records have, as far as it is known.
type Fields = Vec<Option<String>>;

fn raised(sqlstate: &'static str, message: String) -> EvalError {
    EvalError::Raised {
        sqlstate: sqlstate.into(),
        message,
    }
}

/// The name of a value's type, where the value alone tells it.
fn own_type(v: &Value<'_>) -> Option<&'static str> {
    Some(match v {
        Value::SmallInt(_) => "smallint",
        Value::Int(_) => "integer",
        Value::BigInt(_) => "bigint",
        Value::Bool(_) => "boolean",
        Value::Text(_) => "text",
        _ => return None,
    })
}

const OWN_TYPES: [&str; 6] = [
    "smallint", "integer", "bigint", "boolean", "text", "unknown",
];

/// Two field types that differ. A type read off a value is compared with a
/// declared one only where the value alone tells its type.
fn dissimilar(
    (declared_a, a): (Option<&str>, &Value<'_>),
    (declared_b, b): (Option<&str>, &Value<'_>),
) -> Option<(String, String)> {
    let (x, y) = match (declared_a, declared_b) {
        (Some(x), Some(y)) => (x, y),
        _ => {
            let x = declared_a.or_else(|| own_type(a))?;
            let y = declared_b.or_else(|| own_type(b))?;
            if !OWN_TYPES.contains(&x) || !OWN_TYPES.contains(&y) {
                return None;
            }
            (x, y)
        }
    };
    (x != y).then(|| (x.into(), y.into()))
}

/// The order of two fields by `cmp`, NULL after any value.
fn field_order<'a>(
    a: &'a Value<'static>,
    b: &'a Value<'static>,
    cmp: impl Fn(&'a Value<'static>, &'a Value<'static>) -> Ordering,
) -> Ordering {
    match (a.is_null(), b.is_null()) {
        (false, false) => cmp(a, b),
        (x, y) => x.cmp(&y),
    }
}

/// Two records by `cmp` of each pair of fields, given the field's place.
fn fields_order(
    x: &[(String, Value<'static>)],
    y: &[(String, Value<'static>)],
    cmp: impl Fn(usize, &Value<'static>, &Value<'static>) -> Ordering,
) -> Ordering {
    (x.iter().zip(y).enumerate())
        .map(|(i, ((_, a), (_, b)))| field_order(a, b, |a, b| cmp(i, a, b)))
        .find(|o| o.is_ne())
        .unwrap_or_else(|| x.len().cmp(&y.len()))
}

/// The order of two records everywhere one is compared — a sort, an
/// aggregate, a range bound, `<`: field by field, a text field under the
/// collation its type declares or else the database's, a NULL field after
/// any value.
pub(crate) fn record_order(
    x: &[(String, Value<'static>)],
    y: &[(String, Value<'static>)],
) -> Ordering {
    database::with(|c| c.order(x, y))
}

/// Hash a record so that records [`record_order`] finds equal hash alike,
/// `field` hashing each field as it would alone. Equal records have equal
/// fields: a collated text field breaks ties by its bytes. Every record in
/// one bucket made `DISTINCT r` compare each row with every record kept so
/// far, minutes for 300,000 rows of 5,200 distinct records.
pub(crate) fn hash<H: core::hash::Hasher>(
    x: &[(String, Value<'static>)],
    h: &mut H,
    field: fn(&Value<'static>, &mut H),
) {
    h.write_u8(0xfe);
    h.write_usize(x.len());
    for (_, v) in x {
        field(&crate::eval::record_tz::untagged(v), h);
    }
}

/// The sort key of a record, which orders as [`record_order`] does.
pub(crate) fn record_key(
    x: &[(String, Value<'static>)],
) -> Result<crate::orderby::OrderKey, crate::EngineError> {
    database::with(|c| c.key(x))
}

/// The order of two records, their field types `ta` and `tb` where an
/// expression declares them.
fn records(
    x: &[(String, Value<'static>)],
    ta: &Fields,
    y: &[(String, Value<'static>)],
    tb: &Fields,
    ordering: bool,
) -> Result<Ordering, EvalError> {
    let declared = |t: &'_ Fields, i: usize| t.get(i).cloned().flatten();
    for (i, ((_, a), (_, b))) in x.iter().zip(y).enumerate() {
        let (da, db) = (declared(ta, i), declared(tb, i));
        if let Some((l, r)) = dissimilar((da.as_deref(), a), (db.as_deref(), b)) {
            return Err(raised(
                "42804",
                alloc::format!(
                    "cannot compare dissimilar column types {l} and {r} at record column {}",
                    i + 1
                ),
            ));
        }
        if da.as_deref() == Some("unknown") && db.as_deref() == Some("unknown") {
            let what = if ordering {
                "a comparison function"
            } else {
                "an equality operator"
            };
            return Err(raised(
                "42883",
                alloc::format!("could not identify {what} for type unknown"),
            ));
        }
        let ord = match (a, b) {
            (Value::Composite(p), Value::Composite(q)) => {
                records(p, &Vec::new(), q, &Vec::new(), ordering)?
            }
            _ => database::with(|c| field_order(a, b, |a, b| c.field(c.declared_for(x), i, a, b))),
        };
        if ord != Ordering::Equal {
            return Ok(ord);
        }
    }
    if x.len() != y.len() {
        return Err(raised(
            "42804",
            "cannot compare record types with different numbers of columns".into(),
        ));
    }
    Ok(Ordering::Equal)
}

fn orders(op: BinOp) -> bool {
    matches!(op, BinOp::Lt | BinOp::LtEq | BinOp::Gt | BinOp::GtEq)
}

/// Two array elements, each a record or NULL, NULL after any record.
fn elements(
    (a, ta): (&Value<'static>, &Fields),
    (b, tb): (&Value<'static>, &Fields),
    ordering: bool,
) -> Result<Ordering, EvalError> {
    Ok(match (a, b) {
        (Value::Composite(x), Value::Composite(y)) => records(x, ta, y, tb, ordering)?,
        (a, b) => a.is_null().cmp(&b.is_null()),
    })
}

/// The field types of each element of an array, or of the one record.
struct Types(Vec<Fields>);

impl Types {
    fn at(&self, i: usize) -> Fields {
        self.0.get(i).cloned().unwrap_or_default()
    }
}

const UNTYPED: Types = Types(Vec::new());

/// `l op r` of two records or two arrays of them; `None` for other values
/// and other operators.
fn apply(
    op: BinOp,
    (l, tl): (&Value<'_>, &Types),
    (r, tr): (&Value<'_>, &Types),
) -> Option<Result<Value<'static>, EvalError>> {
    let ordered = |o: Result<Ordering, EvalError>| {
        o.map(|o| {
            Value::Bool(match op {
                BinOp::Eq | BinOp::IsNotDistinctFrom => o.is_eq(),
                BinOp::NotEq | BinOp::IsDistinctFrom => o.is_ne(),
                BinOp::Lt => o.is_lt(),
                BinOp::LtEq => o.is_le(),
                BinOp::Gt => o.is_gt(),
                _ => o.is_ge(),
            })
        })
    };
    let comparison = orders(op)
        || matches!(
            op,
            BinOp::Eq | BinOp::NotEq | BinOp::IsDistinctFrom | BinOp::IsNotDistinctFrom
        );
    match (l, r) {
        (Value::Composite(x), Value::Composite(y)) if comparison => {
            Some(ordered(records(x, &tl.at(0), y, &tr.at(0), orders(op))))
        }
        (Value::RecordArray(x), Value::RecordArray(y)) if comparison => {
            Some(ordered(arrays((x, tl), (y, tr), orders(op))))
        }
        (Value::RecordArray(x), Value::RecordArray(y)) => Some(match op {
            BinOp::JsonContains => within((y, tr), (x, tl), true),
            BinOp::JsonContainedBy => within((x, tl), (y, tr), true),
            BinOp::InetOverlap => within((x, tl), (y, tr), false),
            _ => return None,
        }),
        _ => None,
    }
}

/// The order of two arrays. Equality reads no element of arrays of two
/// lengths.
fn arrays(
    (x, tx): (&[Value<'static>], &Types),
    (y, ty): (&[Value<'static>], &Types),
    ordering: bool,
) -> Result<Ordering, EvalError> {
    let lengths = x.len().cmp(&y.len());
    if !ordering && lengths != Ordering::Equal {
        return Ok(lengths);
    }
    for (i, (a, b)) in x.iter().zip(y).enumerate() {
        let ord = elements((a, &tx.at(i)), (b, &ty.at(i)), ordering)?;
        if ord != Ordering::Equal {
            return Ok(ord);
        }
    }
    Ok(lengths)
}

/// Whether every (or any) record of `x` is among those of `y`; NULL is none.
fn within(
    (x, tx): (&[Value<'static>], &Types),
    (y, ty): (&[Value<'static>], &Types),
    every: bool,
) -> Result<Value<'static>, EvalError> {
    for (i, a) in x.iter().enumerate() {
        let mut found = false;
        if !a.is_null() {
            for (j, b) in y.iter().enumerate().filter(|(_, b)| !b.is_null()) {
                if elements((a, &tx.at(i)), (b, &ty.at(j)), false)? == Ordering::Equal {
                    found = true;
                    break;
                }
            }
        }
        if found != every {
            return Ok(Value::Bool(found));
        }
    }
    Ok(Value::Bool(every))
}

/// `l op r` of two records or two arrays of them, by their values alone.
pub(crate) fn values(
    op: BinOp,
    l: &Value<'_>,
    r: &Value<'_>,
) -> Option<Result<Value<'static>, EvalError>> {
    apply(op, (l, &UNTYPED), (r, &UNTYPED))
}
