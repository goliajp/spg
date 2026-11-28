//! Range types a user declares (`CREATE TYPE r AS RANGE (subtype = …)`),
//! each with the multirange type made beside it, and the columns declared
//! with either. In the image from FILE_VERSION 144:
//! `[u32 count]([str name][data type subtype][str collation][str diff]
//! [str opclass][str multirange]) × count` then
//! `[u32 count]([str table][u16 column][str type]) × count`, an empty
//! string for none. An older image has none.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use crate::codec::{Cursor, write_data_type, write_str, write_u16, write_u32};
use crate::type_table::TypeTable;
use crate::{Catalog, DataType, NonTableKind, StorageError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RangeTypeDef {
    /// the range type's key
    pub name: String,
    /// the type of a bound
    pub subtype: DataType,
    /// the key of the user type a bound is of (an enum's), when it is one
    pub subtype_type: Option<String>,
    /// the collation a text subtype's bounds are ordered by, as declared
    pub collation: Option<String>,
    pub subtype_diff: Option<String>,
    pub subtype_opclass: Option<String>,
    /// the multirange type's key
    pub multirange: String,
    /// its number among the database's range types, which its values carry
    pub number: u16,
}

impl Catalog {
    #[must_use]
    pub fn range_types(&self) -> TypeTable<'_, RangeTypeDef> {
        TypeTable(&self.range_types, self.names().database.clone())
    }

    /// The range type whose range or multirange type is keyed `key`, and
    /// whether `key` names the multirange.
    #[must_use]
    pub fn range_type_of(&self, key: &str) -> Option<(&RangeTypeDef, bool)> {
        let types = self.range_types();
        if let Some(def) = types.get(key) {
            return Some((def, false));
        }
        let def = types.values().find(|d| d.multirange == key)?;
        Some((def, true))
    }

    pub fn create_range_type(&mut self, def: RangeTypeDef) {
        self.mark_nontable_dirty(NonTableKind::RangeType, &def.name);
        self.assign_type_oids(&def.name);
        self.assign_type_oids(&def.multirange);
        self.range_types.make_mut().insert(def.name.clone(), def);
    }

    pub fn drop_range_type(&mut self, name: &str) -> bool {
        self.mark_nontable_dirty(NonTableKind::RangeType, name);
        let Some(def) = self.range_types.make_mut().remove(name) else {
            return false;
        };
        self.forget_type_oids(name);
        self.forget_type_oids(&def.multirange);
        true
    }

    /// `ALTER TYPE old RENAME TO new` of a range type or of its multirange,
    /// which keeps the other's name.
    pub(crate) fn rename_range_type(&mut self, old: &str, new: &str) -> bool {
        let Some((def, multi)) = self.range_type_of(old) else {
            return false;
        };
        let range = def.name.clone();
        self.mark_nontable_dirty(NonTableKind::RangeType, &range);
        self.mark_nontable_dirty(NonTableKind::RangeType, new);
        let Some(mut def) = self.range_types.make_mut().remove(&range) else {
            return false;
        };
        if multi {
            def.multirange = String::from(new);
            self.range_types.make_mut().insert(range, def);
        } else {
            def.name = String::from(new);
            self.range_types.make_mut().insert(String::from(new), def);
            self.move_object_owner(NonTableKind::RangeType, old, new);
        }
        self.follow_type_rename(old, new);
        self.retarget_type_uses(old, new);
        true
    }

    pub(crate) fn write_range_types(&self, out: &mut Vec<u8>) {
        write_u32(
            out,
            u32::try_from(self.range_types.len()).expect("< 4G types"),
        );
        for d in self.range_types.values() {
            write_str(out, &d.name);
            write_data_type(out, d.subtype);
            for s in [&d.collation, &d.subtype_diff, &d.subtype_opclass] {
                write_str(out, s.as_deref().unwrap_or_default());
            }
            write_str(out, &d.multirange);
            write_u16(out, d.number);
        }
        let mut uses = Vec::new();
        for t in self.tables.iter() {
            for (i, c) in t.schema().columns.iter().enumerate() {
                if let Some(r) = &c.user_range_type {
                    uses.push((&t.schema().name, i, r));
                }
            }
        }
        write_u32(out, u32::try_from(uses.len()).expect("< 4G columns"));
        for (key, i, r) in uses {
            write_str(out, key);
            write_u16(out, u16::try_from(i).expect("< 64k columns"));
            write_str(out, r);
        }
    }

    pub(crate) fn read_range_types(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        let some = |s: String| (!s.is_empty()).then_some(s);
        let mut defs = BTreeMap::new();
        for _ in 0..cur.read_u32()? {
            let name = cur.read_str()?;
            let subtype = cur.read_data_type()?;
            let collation = some(cur.read_str()?);
            let subtype_diff = some(cur.read_str()?);
            let subtype_opclass = some(cur.read_str()?);
            let multirange = cur.read_str()?;
            let number = cur.read_u16()?;
            let def = RangeTypeDef {
                name: name.clone(),
                subtype,
                collation,
                subtype_diff,
                subtype_opclass,
                subtype_type: None,
                multirange,
                number,
            };
            defs.insert(name, def);
        }
        *self.range_types.make_mut() = defs;
        for _ in 0..cur.read_u32()? {
            let key = cur.read_str()?;
            let i = usize::from(cur.read_u16()?);
            let r = cur.read_str()?;
            let table = self.tables.iter_mut().find(|t| t.schema().name == key);
            if let Some(c) = table.and_then(|t| {
                alloc::sync::Arc::make_mut(t)
                    .schema_mut()
                    .columns
                    .get_mut(i)
            }) {
                c.user_range_type = Some(r);
            }
        }
        Ok(())
    }

    /// The user type each range type's bounds are of, where they are one.
    pub(crate) fn write_range_subtypes(&self, out: &mut Vec<u8>) {
        let typed: Vec<(&String, &String)> = (self.range_types.values())
            .filter_map(|d| Some((&d.name, d.subtype_type.as_ref()?)))
            .collect();
        write_u32(out, u32::try_from(typed.len()).expect("< 4G types"));
        for (name, sub) in typed {
            write_str(out, name);
            write_str(out, sub);
        }
    }

    pub(crate) fn read_range_subtypes(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        for _ in 0..cur.read_u32()? {
            let name = cur.read_str()?;
            let sub = cur.read_str()?;
            if let Some(d) = self.range_types.make_mut().get_mut(&name) {
                d.subtype_type = Some(sub);
            }
        }
        Ok(())
    }
}
