//! What a domain declares beside its base type: its collation, a time
//! type's precision, an interval's fields and a `char(n)[]`'s element
//! length; and the name of its NOT NULL and the CHECKs not yet validated.
//! In the image from FILE_VERSION 144, for the domains that have any:
//! `[u32 count]([str domain][str collation][u8 precision][u8 fields]
//! [u32 element length][str not-null name][u16 n]([str check]) × n) × count`:
//! an empty string, 0xff or 0 for none. An older image has none.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::interval_typmod::IntervalFields;

use crate::codec::{Cursor, write_str, write_u16, write_u32};
use crate::{Catalog, DomainDef, StorageError};

const NONE: u8 = 0xff;

fn declares_any(d: &DomainDef) -> bool {
    d.collation.is_some()
        || d.time_precision.is_some()
        || d.interval_fields.is_some()
        || d.elem_len.is_some()
        || d.not_null_name.is_some()
        || d.checks.iter().any(|c| !c.validated)
}

impl Catalog {
    pub(crate) fn write_domain_modifiers(&self, out: &mut Vec<u8>) {
        let with: Vec<_> = self
            .domain_types
            .iter()
            .filter(|(_, d)| declares_any(d))
            .collect();
        write_u32(out, u32::try_from(with.len()).expect("< 4G domains"));
        for (name, d) in with {
            write_str(out, name);
            write_str(out, d.collation.as_deref().unwrap_or_default());
            out.push(d.time_precision.unwrap_or(NONE));
            out.push(d.interval_fields.map_or(NONE, IntervalFields::code));
            write_u32(out, d.elem_len.unwrap_or(0));
            write_str(out, d.not_null_name.as_deref().unwrap_or_default());
            let unvalidated: Vec<_> = d.checks.iter().filter(|c| !c.validated).collect();
            write_u16(out, u16::try_from(unvalidated.len()).expect("< 64k checks"));
            for c in unvalidated {
                write_str(out, &c.name);
            }
        }
    }

    pub(crate) fn read_domain_modifiers(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        for _ in 0..cur.read_u32()? {
            let name = cur.read_str()?;
            let collation = cur.read_str()?;
            let precision = cur.read_u8()?;
            let fields = cur.read_u8()?;
            let elem_len = cur.read_u32()?;
            let not_null_name = cur.read_str()?;
            let mut unvalidated = Vec::new();
            for _ in 0..cur.read_u16()? {
                unvalidated.push(cur.read_str()?);
            }
            let corrupt = |what: String| Err(StorageError::Corrupt(what));
            let interval_fields = match (fields, IntervalFields::from_code(fields)) {
                (NONE, _) => None,
                (_, Some(f)) => Some(f),
                (code, None) => {
                    return corrupt(alloc::format!("domain {name}: interval fields {code}"));
                }
            };
            let Some(d) = self.domain_types.make_mut().get_mut(&name) else {
                return corrupt(alloc::format!(
                    "modifiers for domain {name}, which is not in the image"
                ));
            };
            d.collation = (!collation.is_empty()).then_some(collation);
            d.time_precision = (precision != NONE).then_some(precision);
            d.interval_fields = interval_fields;
            d.elem_len = (elem_len != 0).then_some(elem_len);
            d.not_null_name = (!not_null_name.is_empty()).then_some(not_null_name);
            for c in d
                .checks
                .iter_mut()
                .filter(|c| unvalidated.contains(&c.name))
            {
                c.validated = false;
            }
        }
        Ok(())
    }
}
