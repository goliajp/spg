//! Which routines and views this release stored, in the image from
//! FILE_VERSION 155: a body an older image holds was stored by a release
//! before 9.2.0, and resolves the names in it as that release did. From
//! FILE_VERSION 156, how each routine's body was written.

use alloc::vec::Vec;

use spg_sql::ast::BodyForm;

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

    /// `[u32 n]([str signature key][u8 form] × n)`: the routines whose body
    /// form is known, `0` a string body, `1` `RETURN`, `2` `BEGIN ATOMIC`.
    pub(crate) fn write_body_forms(&self, out: &mut Vec<u8>) {
        let known: Vec<(&str, u8)> = (self.functions.iter())
            .filter_map(|(k, f)| Some((k.as_str(), form_code(f.body_form?))))
            .collect();
        write_u32(out, u32::try_from(known.len()).expect("≤ 4G definitions"));
        for (key, code) in known {
            write_str(out, key);
            out.push(code);
        }
    }

    pub(crate) fn read_body_forms(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        for _ in 0..cur.read_u32()? {
            let key = cur.read_str()?;
            let form = match cur.read_u8()? {
                0 => BodyForm::Text,
                1 => BodyForm::Return,
                2 => BodyForm::Atomic,
                other => {
                    return Err(StorageError::Corrupt(alloc::format!(
                        "routine body form {other}"
                    )));
                }
            };
            if let Some(f) = self.functions.make_mut().get_mut(&key) {
                f.body_form = Some(form);
            }
        }
        Ok(())
    }
}

const fn form_code(form: BodyForm) -> u8 {
    match form {
        BodyForm::Text => 0,
        BodyForm::Return => 1,
        BodyForm::Atomic => 2,
    }
}

#[cfg(test)]
mod tests {
    use alloc::string::String;
    use alloc::vec::Vec;

    use spg_sql::ast::BodyForm;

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
            body_form: Some(BodyForm::Return),
        }
    }

    fn view(name: &str, older_release: bool) -> ViewDef {
        ViewDef {
            name: String::from(name),
            columns: Vec::new(),
            body: String::from("SELECT 1 AS a"),
            check_option: 0,
            older_release,
            mysql_made: false,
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

    #[test]
    fn a_body_form_reads_back_and_an_older_image_knows_none() {
        let mut c = Catalog::new();
        let forms = [BodyForm::Text, BodyForm::Return, BodyForm::Atomic];
        for (name, form) in ["f_t", "f_r", "f_a"].into_iter().zip(forms) {
            let def = FunctionDef {
                body_form: Some(form),
                ..routine(name, false)
            };
            c.create_function(def, false).unwrap();
        }
        let forms =
            |c: &Catalog| -> Vec<_> { c.functions().values().map(|f| f.body_form).collect() };
        let back = Catalog::deserialize(&c.serialize()).unwrap();
        assert_eq!(forms(&back), forms(&c));
        assert_eq!(forms(&c).len(), 3);
        let older = Catalog::deserialize(&c.serialize_at(155)).unwrap();
        assert!(
            forms(&older).iter().all(Option::is_none),
            "{:?}",
            forms(&older)
        );
    }

    /// v156 (body forms) sits before v157 (composite field typmods): each
    /// image version carries exactly the sections it names.
    #[test]
    fn images_155_156_157_carry_forms_and_typmods_by_version() {
        let mut c = Catalog::new();
        c.create_function(routine("f_r", false), false).unwrap();
        c.create_composite_type(crate::CompositeDef {
            name: String::from("c"),
            fields: alloc::vec![
                (String::from("t"), crate::DataType::Timestamp),
                (String::from("n"), crate::DataType::Int),
            ],
            field_user_types: alloc::vec![None; 2],
            field_collations: alloc::vec![None; 2],
            field_ndims: alloc::vec![Some(0); 2],
            field_typmods: alloc::vec![2, -1],
        })
        .unwrap();
        let read = |v: Option<u8>| {
            let img = v.map_or_else(|| c.serialize(), |v| c.serialize_at(v));
            let back = Catalog::deserialize(&img).unwrap();
            let forms: Vec<_> = back.functions().values().map(|f| f.body_form).collect();
            let typmods = back
                .composite_types()
                .get("c")
                .unwrap()
                .field_typmods
                .clone();
            (forms, typmods)
        };
        assert_eq!(read(Some(155)), (alloc::vec![None], alloc::vec![-1, -1]));
        assert_eq!(
            read(Some(156)),
            (alloc::vec![Some(BodyForm::Return)], alloc::vec![-1, -1])
        );
        assert_eq!(
            read(Some(157)),
            (alloc::vec![Some(BodyForm::Return)], alloc::vec![2, -1])
        );
        assert_eq!(read(None), read(Some(157)));
    }
}
