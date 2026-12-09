//! A built-in function a superuser renames, moves or gives away: taken
//! over, under its own OID, as a function of language `internal` whose
//! body names the built-in it runs, and given back once it is the
//! built-in again.

use alloc::string::String;

use spg_storage::{FunctionDef, OidClass};

use crate::{Engine, EngineError};

impl Engine {
    /// The function `ALTER` changes: a user function, else a built-in one,
    /// taken over first; `None` when neither is named.
    pub(crate) fn routine_or_builtin(
        &mut self,
        name: &str,
        args: Option<&[String]>,
    ) -> Result<Option<String>, EngineError> {
        if let Some(key) = self.routine_key(name, args)? {
            return Ok(Some(key));
        }
        let Some((oid, signature)) = crate::system_catalog::builtin_function(name, args)? else {
            return Ok(None);
        };
        let oid = u32::try_from(oid).unwrap_or(0);
        if self
            .active_catalog()
            .builtin_hidden(OidClass::Function, oid)
        {
            return Ok(None);
        }
        let bare = spg_sql::namespace::bare_of(name);
        self.require_owner(None, || alloc::format!("function {bare}"))?;
        let (fname, types) = signature.split_once('(').unwrap_or((bare, ")"));
        let returns = crate::system_catalog::PG_PROC_FUNCS
            .iter()
            .find(|p| u32::try_from(p.0).ok() == Some(oid))
            .and_then(|p| crate::conversions::regtype_oid_to_name(p.4))
            .unwrap_or("text");
        let def = FunctionDef {
            name: String::from(fname),
            args_repr: alloc::format!("({types}"),
            returns: String::from(returns),
            language: String::from("internal"),
            body: String::from(fname),
            owner: None,
            acl: None,
            volatility: spg_storage::FN_IMMUTABLE,
            strict: crate::system_catalog::proc_strict::builtin_is_strict(i64::from(oid)),
            security_definer: false,
            leakproof: false,
            parallel: spg_storage::FN_PARALLEL_SAFE,
            cost: None,
            rows: None,
            arg_defaults: alloc::vec::Vec::new(),
            config: alloc::vec::Vec::new(),
            older_release: false,
            body_form: None,
        };
        let key = spg_storage::function_signature_key(&def.name, &def.args_repr);
        let cat = self.active_catalog_mut();
        cat.hide_builtin(OidClass::Function, oid, Some(&key));
        cat.create_function(def, false)
            .map_err(EngineError::Storage)?;
        Ok(Some(key))
    }

    /// Whether built-in function `oid` was taken over.
    pub(crate) fn builtin_taken(&self, oid: i64) -> bool {
        let oid = u32::try_from(oid).unwrap_or(0);
        self.active_catalog()
            .builtin_hidden(OidClass::Function, oid)
    }

    /// `LANGUAGE internal`: a superuser's, and its body a built-in's name.
    pub(crate) fn check_internal_body(
        &self,
        language: &str,
        body: &str,
    ) -> Result<(), EngineError> {
        if !language.eq_ignore_ascii_case("internal") {
            return Ok(());
        }
        let refused = |code: &'static str, message: String| EngineError::Raised {
            sqlstate: alloc::borrow::Cow::Borrowed(code),
            message,
        };
        if !self.is_superuser() {
            return Err(refused(
                "42501",
                String::from("permission denied for language internal"),
            ));
        }
        if !crate::system_catalog::has_builtin_named(body.trim()) {
            return Err(refused(
                "42883",
                alloc::format!("there is no built-in function named \"{}\"", body.trim()),
            ));
        }
        Ok(())
    }

    /// A taken-over built-in that is again named, placed and owned as it
    /// shipped goes back to being the built-in.
    pub(crate) fn give_back_builtin(&mut self, key: &str) {
        let cat = self.active_catalog();
        let Some(def) = cat.functions().get(key) else {
            return;
        };
        let shipped_owner = def.owner.is_none()
            || def.owner.as_deref()
                == Some(crate::role_directory::RoleDirectory::of(self).owner_name(None));
        let at_home = !spg_sql::namespace::is_qualified(&def.name);
        if def.language != "internal"
            || spg_sql::namespace::bare_of(&def.name) != def.body
            || !at_home
            || !shipped_owner
        {
            return;
        }
        let Some(oid) = cat.oid_of(OidClass::Function, key) else {
            return;
        };
        let cat = self.active_catalog_mut();
        cat.drop_function_by_key(key);
        cat.unhide_builtin(OidClass::Function, oid);
    }
}
