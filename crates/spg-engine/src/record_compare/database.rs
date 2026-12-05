//! The collations a statement's records compare their text fields under:
//! the one a composite type declares for a field, else the database's.
//!
//! A record value does not carry its type, only its field names, so a
//! declared collation is found by the field names of the type that
//! declares it. Names two types share, where the types do not declare the
//! same collations, pick neither and leave the database's.

#[cfg(feature = "std")]
extern crate std;

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::cmp::Ordering;

use spg_storage::Value;

use crate::collate::Collated;
use crate::eval::record_tz::untagged;

type Declared = Vec<Option<Arc<Collated>>>;

#[derive(Default)]
pub(crate) struct Collations {
    /// the database collation's name, `None` for byte order
    database: Option<String>,
    default: Option<Arc<Collated>>,
    /// the field names of a composite type and the collation each field declares
    declared: Vec<(Vec<String>, Declared)>,
}

#[cfg(feature = "std")]
std::thread_local! {
    static COLLATIONS: core::cell::RefCell<Collations> =
        core::cell::RefCell::new(Collations::default());
}

/// Read the database collation and the declared field collations of `cat`
/// for the statement about to run on this thread.
pub(crate) fn set_statement(cat: &spg_storage::Catalog) {
    #[cfg(feature = "std")]
    COLLATIONS.with(|c| {
        let mut c = c.borrow_mut();
        let name = cat.db_collation();
        let wanted = (!crate::collate::is_byte_wise(name)).then_some(name);
        if c.database.as_deref() != wanted {
            c.database = wanted.map(String::from);
            c.default = wanted.and_then(Collated::shared);
        }
        c.declared.clear();
        let types = cat.composite_types();
        if types
            .values()
            .all(|d| d.field_collations.iter().all(Option::is_none))
        {
            return;
        }
        let same_names = |a: &spg_storage::CompositeDef, b: &spg_storage::CompositeDef| {
            a.fields.len() == b.fields.len()
                && a.fields
                    .iter()
                    .zip(&b.fields)
                    .all(|((m, _), (n, _))| m == n)
        };
        for d in types.values() {
            let declares = d.field_collations.iter().any(Option::is_some);
            let agreed = (types.values())
                .all(|o| !same_names(d, o) || o.field_collations == d.field_collations);
            let names: Vec<String> = d.fields.iter().map(|(n, _)| n.clone()).collect();
            if declares && agreed && !c.declared.iter().any(|(m, _)| *m == names) {
                let own = (d.field_collations.iter())
                    .map(|c| {
                        (c.as_deref())
                            .filter(|c| !c.eq_ignore_ascii_case("default"))
                            .and_then(Collated::shared)
                    })
                    .collect();
                c.declared.push((names, own));
            }
        }
    });
    #[cfg(not(feature = "std"))]
    let _ = cat;
}

/// `f` of the statement's collations.
pub(crate) fn with<R>(f: impl FnOnce(&Collations) -> R) -> R {
    #[cfg(feature = "std")]
    return COLLATIONS.with(|c| f(&c.borrow()));
    #[cfg(not(feature = "std"))]
    f(&Collations::default())
}

impl Collations {
    /// The collations a record with the field names of `x` declares.
    pub(crate) fn declared_for(
        &self,
        x: &[(String, Value<'static>)],
    ) -> Option<&[Option<Arc<Collated>>]> {
        if self.declared.is_empty() {
            return None;
        }
        (self.declared.iter())
            .find(|(n, _)| n.len() == x.len() && n.iter().zip(x).all(|(n, (m, _))| n == m))
            .map(|(_, d)| d.as_slice())
    }

    /// Two values of field `i` of a record that declares `declared`; a
    /// record field compares as a record.
    pub(crate) fn field(
        &self,
        declared: Option<&[Option<Arc<Collated>>]>,
        i: usize,
        a: &Value<'static>,
        b: &Value<'static>,
    ) -> Ordering {
        match (a, b) {
            (Value::Text(p), Value::Text(q)) => {
                let own = declared.and_then(|d| d.get(i)?.as_deref());
                match own.or(self.default.as_deref()) {
                    Some(c) => c.compare(p, q),
                    None => p.as_bytes().cmp(q.as_bytes()),
                }
            }
            (Value::Composite(x), Value::Composite(y)) => self.order(x, y),
            _ => crate::orderby::value_cmp(&untagged(a), &untagged(b)),
        }
    }

    /// The sort key of a record, which orders as [`Self::order`] does:
    /// each text field by its collation's key.
    pub(crate) fn key(
        &self,
        x: &[(String, Value<'static>)],
    ) -> Result<crate::orderby::OrderKey, crate::EngineError> {
        use crate::orderby::{CompactText, OrderKey};
        let declared = self.declared_for(x);
        let field = |(i, (_, v)): (usize, &(String, Value<'static>))| match v {
            Value::Text(s) => {
                let own = declared.and_then(|d| d.get(i)?.as_deref());
                let key = own
                    .or(self.default.as_deref())
                    .and_then(|c| c.sort_key_of(s));
                Ok(key.map_or_else(
                    || OrderKey::Text(CompactText::new(s)),
                    |k| OrderKey::Bytes(k.into()),
                ))
            }
            Value::Composite(f) => self.key(f),
            v => crate::value_to_order_key(&untagged(v)),
        };
        Ok(OrderKey::Array(
            x.iter().enumerate().map(field).collect::<Result<_, _>>()?,
        ))
    }

    /// The order of two records.
    pub(crate) fn order(
        &self,
        x: &[(String, Value<'static>)],
        y: &[(String, Value<'static>)],
    ) -> Ordering {
        let declared = self.declared_for(x);
        super::fields_order(x, y, |i, a, b| self.field(declared, i, a, b))
    }
}
