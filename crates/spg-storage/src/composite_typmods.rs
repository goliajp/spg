//! The type modifier each composite field declares beyond its `DataType`
//! (`timestamp(2)`, `interval(2)`, `numeric(4,1)[]`), which
//! `pg_attribute.atttypmod` reports and a value cast to the type is
//! rounded or cut to (FILE_VERSION 157+). The catalog's section lists each
//! one that is not -1: `[u32 count]([str type][u16 field][i32 typmod]) ×
//! count`. An older image records none, and its fields read -1.

use alloc::vec::Vec;

use crate::codec::{Cursor, write_str, write_u16, write_u32};
use crate::{Catalog, StorageError};

impl Catalog {
    pub(crate) fn write_field_typmods(&self, out: &mut Vec<u8>) {
        // listed under the key the reader looks the type up by
        let listed: Vec<(&str, usize, i32)> = (self.composite_types.iter())
            .flat_map(|(key, d)| {
                (d.field_typmods.iter().enumerate())
                    .filter(|(_, t)| **t != -1)
                    .map(move |(i, t)| (key.as_str(), i, *t))
            })
            .collect();
        write_u32(out, u32::try_from(listed.len()).expect("< 4G fields"));
        for (name, i, t) in listed {
            write_str(out, name);
            write_u16(out, u16::try_from(i).expect("< 64k fields"));
            out.extend_from_slice(&t.to_le_bytes());
        }
    }

    pub(crate) fn read_field_typmods(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        let types = self.composite_types.make_mut();
        for _ in 0..cur.read_u32()? {
            let name = cur.read_str()?;
            let i = usize::from(cur.read_u16()?);
            let t = cur.read_i32()?;
            // every entry names a field the image holds: one that does not
            // is a section read at the wrong place, not data to skip
            let Some(d) = types.get_mut(&name).filter(|d| i < d.fields.len()) else {
                return Err(StorageError::Corrupt(alloc::format!(
                    "composite typmods: no field {i} of type {name:?}"
                )));
            };
            d.field_typmods.resize(d.fields.len(), -1);
            d.field_typmods[i] = t;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use alloc::string::String;
    use alloc::vec;
    use alloc::vec::Vec;

    use crate::{Catalog, CompositeDef, DataType};

    fn catalog(typmods: Vec<i32>) -> Catalog {
        let mut c = Catalog::new();
        c.create_composite_type(CompositeDef {
            name: String::from("c"),
            fields: vec![
                (String::from("t"), DataType::Timestamp),
                (String::from("n"), DataType::Int),
                (String::from("a"), DataType::NumericArray),
            ],
            field_user_types: vec![None; 3],
            field_collations: vec![None; 3],
            field_ndims: vec![Some(0); 3],
            field_typmods: typmods,
        })
        .unwrap();
        c
    }

    #[test]
    fn declared_modifiers_read_back_and_an_older_image_has_none() {
        let mut out = Vec::new();
        catalog(vec![2, -1, 262_149]).write_field_typmods(&mut out);
        let mut back = catalog(Vec::new());
        back.read_field_typmods(&mut crate::codec::Cursor::new(&out))
            .unwrap();
        assert_eq!(
            back.composite_types().get("c").unwrap().field_typmods,
            [2, -1, 262_149]
        );
        // nothing listed: the fields keep what they were made with
        let mut none = Vec::new();
        catalog(vec![-1; 3]).write_field_typmods(&mut none);
        assert_eq!(none, [0, 0, 0, 0]);
    }

    #[test]
    fn an_image_of_version_156_carries_no_modifiers() {
        let c = catalog(vec![2, -1, 262_149]);
        let full = Catalog::deserialize(&c.serialize()).unwrap();
        assert_eq!(
            full.composite_types().get("c").unwrap().field_typmods,
            [2, -1, 262_149]
        );
        let older = Catalog::deserialize(&c.serialize_at(156)).unwrap();
        assert_eq!(
            older.composite_types().get("c").unwrap().field_typmods,
            [-1, -1, -1]
        );
    }

    #[test]
    fn an_entry_naming_no_field_is_refused() {
        let mut out = Vec::new();
        catalog(vec![2, -1, 262_149]).write_field_typmods(&mut out);
        let mut other = Catalog::new();
        let read = other.read_field_typmods(&mut crate::codec::Cursor::new(&out));
        assert!(
            matches!(read, Err(crate::StorageError::Corrupt(_))),
            "{read:?}"
        );
    }
}
