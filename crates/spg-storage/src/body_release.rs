//! Which routines and views this release stored, in the image from
//! FILE_VERSION 155: a body an older image holds was stored by a release
//! before 9.2.0, and resolves the names in it as that release did.

use alloc::vec::Vec;

use crate::codec::{Cursor, write_str, write_u32};
use crate::{Catalog, StorageError};

impl Catalog {
    /// `[u32 n]([str signature key] × n)[u32 m]([str view key] × m)`: the
    /// routines, then the views, not flagged `older_release`.
    pub(crate) fn write_body_releases(&self, out: &mut Vec<u8>) {
        let routines: Vec<&str> = (self.functions.iter())
            .filter(|(_, f)| !f.older_release)
            .map(|(k, _)| k.as_str())
            .collect();
        let views: Vec<&str> = (self.views.iter())
            .filter(|(_, v)| !v.older_release)
            .map(|(k, _)| k.as_str())
            .collect();
        for keys in [routines, views] {
            write_u32(out, u32::try_from(keys.len()).expect("≤ 4G definitions"));
            for key in keys {
                write_str(out, key);
            }
        }
    }

    /// Every routine and view is read back flagged `older_release`; the
    /// ones this section names lose the flag.
    pub(crate) fn read_body_releases(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        for _ in 0..cur.read_u32()? {
            let key = cur.read_str()?;
            if let Some(f) = self.functions.make_mut().get_mut(&key) {
                f.older_release = false;
            }
        }
        for _ in 0..cur.read_u32()? {
            let key = cur.read_str()?;
            if let Some(v) = self.views.make_mut().get_mut(&key) {
                v.older_release = false;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use alloc::string::String;
    use alloc::vec::Vec;

    use crate::{Catalog, FunctionDef, ViewDef};

    fn routine(name: &str, older_release: bool) -> FunctionDef {
        FunctionDef {
            name: String::from(name),
            args_repr: String::from("()"),
            returns: String::from("text"),
            language: String::from("sql"),
            body: String::from("SELECT 'a'"),
            owner: None,
            acl: None,
            volatility: crate::FN_VOLATILE,
            strict: false,
            security_definer: false,
            leakproof: false,
            parallel: crate::FN_PARALLEL_UNSAFE,
            cost: None,
            rows: None,
            arg_defaults: Vec::new(),
            config: Vec::new(),
            older_release,
        }
    }

    fn view(name: &str, older_release: bool) -> ViewDef {
        ViewDef {
            name: String::from(name),
            columns: Vec::new(),
            body: String::from("SELECT 1 AS a"),
            check_option: 0,
            older_release,
        }
    }

    fn flags(c: &Catalog) -> Vec<(String, bool)> {
        let routines = c
            .functions()
            .values()
            .map(|f| (f.name.clone(), f.older_release));
        let views = c
            .views_all()
            .iter()
            .map(|(n, v)| (n.clone(), v.older_release));
        routines.chain(views).collect()
    }

    #[test]
    fn a_body_this_release_stored_reads_back_as_such_and_an_older_image_holds_none() {
        let mut c = Catalog::new();
        c.create_function(routine("f_new", false), false).unwrap();
        c.create_function(routine("f_old", true), false).unwrap();
        c.create_view(view("v_new", false), false, false).unwrap();
        c.create_view(view("v_old", true), false, false).unwrap();
        let back = Catalog::deserialize(&c.serialize()).unwrap();
        assert_eq!(flags(&back), flags(&c));
        let older = Catalog::deserialize(&c.serialize_at(154)).unwrap();
        assert!(
            flags(&older).iter().all(|(_, old)| *old),
            "{:?}",
            flags(&older)
        );
    }
}
