//! A view's column defaults (`ALTER VIEW v ALTER COLUMN c SET DEFAULT e`),
//! by the view's oid and the column's position, so a rename of the view or
//! of the column, a move to another schema and `CREATE OR REPLACE VIEW`
//! keep them (FILE_VERSION 132).

use alloc::string::String;
use alloc::vec::Vec;

use crate::codec::{Cursor, write_str, write_u16, write_u32};
use crate::{Catalog, StorageError};

impl Catalog {
    /// The defaults of view `oid`: (0-based column position, source text).
    #[must_use]
    pub fn view_defaults_of(&self, oid: u32) -> &[(u16, String)] {
        self.view_defaults.get(&oid).map_or(&[], Vec::as_slice)
    }

    /// Set (`Some`) or drop (`None`) the default of column `at` of view `oid`.
    pub fn set_view_default(&mut self, oid: u32, at: u16, text: Option<String>) {
        let map = self.view_defaults.make_mut();
        let defaults = map.entry(oid).or_default();
        defaults.retain(|(p, _)| *p != at);
        if let Some(t) = text {
            defaults.push((at, t));
            defaults.sort_by_key(|(p, _)| *p);
        }
        if defaults.is_empty() {
            map.remove(&oid);
        }
    }

    pub(crate) fn forget_view_defaults(&mut self, oid: u32) {
        if self.view_defaults.contains_key(&oid) {
            self.view_defaults.make_mut().remove(&oid);
        }
    }

    /// `[u32 n]([u32 oid][u16 k]([u16 position][str text] × k) × n)`.
    pub(crate) fn write_view_defaults(&self, out: &mut Vec<u8>) {
        let n = u32::try_from(self.view_defaults.len()).expect("≤ 4G views");
        write_u32(out, n);
        for (oid, defaults) in self.view_defaults.iter() {
            write_u32(out, *oid);
            write_u16(out, u16::try_from(defaults.len()).expect("≤ 65k columns"));
            for (at, text) in defaults {
                write_u16(out, *at);
                write_str(out, text);
            }
        }
    }

    pub(crate) fn read_view_defaults(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        for _ in 0..cur.read_u32()? {
            let oid = cur.read_u32()?;
            let k = usize::from(cur.read_u16()?);
            let mut defaults = Vec::with_capacity(k);
            for _ in 0..k {
                defaults.push((cur.read_u16()?, cur.read_str()?));
            }
            self.view_defaults.make_mut().insert(oid, defaults);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use alloc::string::String;

    use crate::{Catalog, OidClass, ViewDef};

    fn with_view() -> (Catalog, u32) {
        let mut c = Catalog::new();
        let def = ViewDef {
            name: String::from("v"),
            columns: alloc::vec::Vec::new(),
            body: String::from("SELECT 1 AS a, 2 AS b"),
            check_option: 0,
            older_release: false,
            mysql_made: false,
        };
        c.create_view(def, false, false).unwrap();
        let oid = c.oid_of(OidClass::View, "v").unwrap();
        c.set_view_default(oid, 1, Some(String::from("7")));
        (c, oid)
    }

    #[test]
    fn defaults_survive_a_reload_from_v132() {
        let (c, oid) = with_view();
        let back = Catalog::deserialize(&c.serialize()).unwrap();
        assert_eq!(back.view_defaults_of(oid), &[(1, String::from("7"))]);
        let older = Catalog::deserialize(&c.serialize_at(131)).unwrap();
        assert_eq!(older.view_defaults_of(oid), &[]);
    }

    #[test]
    fn a_dropped_view_takes_its_defaults() {
        let (mut c, oid) = with_view();
        c.set_view_default(oid, 0, Some(String::from("1")));
        c.set_view_default(oid, 1, None);
        assert_eq!(c.view_defaults_of(oid), &[(0, String::from("1"))]);
        assert!(c.drop_view("v"));
        assert_eq!(c.view_defaults_of(oid), &[]);
    }
}
