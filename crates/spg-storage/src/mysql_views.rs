//! Which views a MySQL client made, in the image from FILE_VERSION 158:
//! `[u32 n]([str view key] × n)`. A view an older image holds reads as a
//! PostgreSQL client's, which no DDL may leave broken.

use alloc::vec::Vec;

use crate::codec::{Cursor, write_str, write_u32};
use crate::{Catalog, StorageError};

impl Catalog {
    pub(crate) fn write_mysql_views(&self, out: &mut Vec<u8>) {
        let keys: Vec<&str> = (self.views.iter())
            .filter(|(_, v)| v.mysql_made)
            .map(|(k, _)| k.as_str())
            .collect();
        write_u32(out, u32::try_from(keys.len()).expect("≤ 4G views"));
        for key in keys {
            write_str(out, key);
        }
    }

    pub(crate) fn read_mysql_views(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        for _ in 0..cur.read_u32()? {
            let key = cur.read_str()?;
            if let Some(v) = self.views.make_mut().get_mut(&key) {
                v.mysql_made = true;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use alloc::string::String;
    use alloc::vec::Vec;

    use crate::{Catalog, ViewDef};

    fn view(name: &str, mysql_made: bool) -> ViewDef {
        ViewDef {
            name: String::from(name),
            columns: Vec::new(),
            body: String::from("SELECT 1 AS a"),
            check_option: 0,
            older_release: false,
            mysql_made,
        }
    }

    fn made(c: &Catalog) -> Vec<(String, bool)> {
        (c.views_all().iter())
            .map(|(n, v)| (n.clone(), v.mysql_made))
            .collect()
    }

    #[test]
    fn a_mysql_view_reads_back_and_an_image_of_version_157_holds_none() {
        let mut c = Catalog::new();
        c.create_view(view("v_my", true), false, false).unwrap();
        c.create_view(view("v_pg", false), false, false).unwrap();
        let back = Catalog::deserialize(&c.serialize()).unwrap();
        assert_eq!(made(&back), made(&c));
        assert_eq!(made(&c).iter().filter(|(_, m)| *m).count(), 1);
        let older = Catalog::deserialize(&c.serialize_at(157)).unwrap();
        assert!(made(&older).iter().all(|(_, m)| !*m), "{:?}", made(&older));
        // the sections before it still read as they did
        assert!(older.views_all().values().all(|v| !v.older_release));
    }

    #[test]
    fn a_renamed_mysql_view_keeps_its_mark() {
        let mut c = Catalog::new();
        c.create_view(view("v", true), false, false).unwrap();
        c.rename_view("v", "w").unwrap();
        let back = Catalog::deserialize(&c.serialize()).unwrap();
        assert_eq!(made(&back), [(String::from("w"), true)]);
    }
}
