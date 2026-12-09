//! A table's stored expressions (defaults, generated columns, CHECKs,
//! index keys and predicates, policies), trigger and rule conditions, rule
//! commands and domain constraints keep the functions they call and the
//! types they cast to by schema and name. PostgreSQL 18.6 keeps them by
//! OID, so after `ALTER FUNCTION … RENAME TO / SET SCHEMA` or `ALTER
//! TYPE | DOMAIN … RENAME TO / SET SCHEMA` they go on reaching the same
//! object; here each stored text is rewritten to its new name.

use alloc::string::String;

use spg_sql::ast::{CastTarget, Expr};
use spg_sql::namespace::{
    PUBLIC, SEP, bare_of, is_qualified, qualified_key, schema_of, split_key, written_key,
};
use spg_storage::{Catalog, ColumnSchema};

use super::schema_rename_exprs::{Edit, expr_edited, statement_edited};
use crate::Engine;

impl Engine {
    /// `ALTER FUNCTION … RENAME TO`: the signature picks the overload, a
    /// bare name must be unambiguous; the views and stored expressions
    /// calling it follow it.
    pub(super) fn rename_function_to(
        &mut self,
        name: &str,
        args: Option<&[String]>,
        new_name: &str,
    ) -> Result<(), crate::EngineError> {
        let key = self
            .routine_or_builtin(name, args)?
            .ok_or_else(|| crate::drop_routine::function_missing(name, args))?;
        let f = self.active_catalog().functions().get(&key).cloned();
        let views = (f.as_ref()).map(|f| self.views_calling_renamed(&key, f.schema(), new_name));
        let before = self.active_catalog().clone();
        self.active_catalog_mut().rename_function(&key, new_name);
        self.store_view_bodies(views.unwrap_or_default());
        if let Some(f) = f {
            self.follow_function_rename(&before, &key, f.schema(), new_name);
            let renamed = qualified_key(f.schema(), new_name);
            self.give_back_builtin(&spg_storage::function_signature_key(&renamed, &f.args_repr));
        }
        Ok(())
    }

    /// Function `fkey`, as `before` held it, now named `name` in `schema`:
    /// every stored call that reached it names it there.
    pub(super) fn follow_function_rename(
        &mut self,
        before: &Catalog,
        fkey: &str,
        schema: &str,
        name: &str,
    ) {
        let to = written_key(&qualified_key(schema, name));
        let call = |n: &mut Expr, cols: &[ColumnSchema]| match n {
            Expr::FunctionCall { name, args, .. }
                if super::function_deps::call_reaches(before, &as_key(name), args, cols, fkey) =>
            {
                *name = written_like(name, &to);
                true
            }
            _ => false,
        };
        let table = |_: &mut String| false;
        let expr = |text: &str, cols: &[ColumnSchema]| {
            let node = |n: &mut Expr| call(n, cols);
            expr_edited(text, &Edit::new(&node, &table))
        };
        let node = |n: &mut Expr| call(n, &[]);
        let stmt = |text: &str| statement_edited(text, &Edit::new(&node, &table));
        self.edit_stored_texts(&expr, &stmt);
        self.edit_declared_standard_bodies(&Edit::new(&node, &table));
    }

    /// User type `key`, as `before` held it, now keyed `new_key`: every
    /// stored cast to it, or to an array of it, names it by the new key.
    pub(super) fn follow_type_rename(&mut self, before: &Catalog, key: &str, new_key: &str) {
        let to = written_key(new_key);
        let node = |n: &mut Expr| {
            let Expr::Cast {
                target: CastTarget::Named(ty),
                ..
            } = n
            else {
                return false;
            };
            let (base, array) = super::view_routines::element_of(before, ty);
            let written = as_key(base);
            // a type named in this database's text, its key carrying the database
            let names = qualified_key(schema_of(&written), bare_of(&written)) == key
                || before.user_type_key(&written).as_deref() == Some(key);
            if !names {
                return false;
            }
            let array = match array {
                "" => "",
                _ if ty.ends_with("[]") => "[]",
                _ => "_array",
            };
            *ty = alloc::format!("{}{array}", written_like(base, &to));
            true
        };
        let table = |_: &mut String| false;
        let ed = Edit::new(&node, &table);
        let expr = |text: &str, _: &[ColumnSchema]| expr_edited(text, &ed);
        let stmt = |text: &str| statement_edited(text, &ed);
        self.edit_stored_texts(&expr, &stmt);
        self.edit_declared_standard_bodies(&ed);
    }
}

/// A name as stored text holds it, as a key with its schema: bound
/// (`s\0f`) as it is, written as a default or a policy keeps it (`s.f`,
/// or bare for `public`) qualified.
fn as_key(name: &str) -> String {
    if is_qualified(name) {
        return String::from(name);
    }
    let (schema, bare) = name.rsplit_once('.').unwrap_or((PUBLIC, name));
    written_key(&alloc::format!("{schema}{SEP}{bare}"))
}

/// `to`, a bound name, in the form `old` was stored in.
fn written_like(old: &str, to: &str) -> String {
    if is_qualified(old) {
        return String::from(to);
    }
    let (schema, bare) = split_key(to);
    if schema == PUBLIC {
        String::from(bare)
    } else {
        alloc::format!("{schema}.{bare}")
    }
}
