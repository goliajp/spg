//! `CREATE AGGREGATE`, `DROP AGGREGATE` and the `ALTER AGGREGATE` forms.
//!
//! An aggregate made here folds its input through user functions: the
//! state transition function (`SFUNC`) and, when there is one, the final
//! function. Both are found once, by signature, and kept by key; see
//! `aggregate::user` for how a call runs them.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::namespace::{bare_of, display_key, qualified_key, schema_of};
use spg_storage::signature::identity_types;
use spg_storage::{AggregateDef, FunctionDef, function_signature_key};

use crate::drop_routine::shown_type;
use crate::{Engine, EngineError, QueryResult};

fn refused(msg: String) -> EngineError {
    EngineError::Unsupported(msg)
}

/// The attributes `CREATE AGGREGATE` knows; any other is warned about and
/// ignored, as PostgreSQL does.
const KNOWN: [&str; 23] = [
    "sfunc",
    "sfunc1",
    "stype",
    "stype1",
    "initcond",
    "initcond1",
    "finalfunc",
    "finalfunc_extra",
    "finalfunc_modify",
    "combinefunc",
    "serialfunc",
    "deserialfunc",
    "msfunc",
    "minvfunc",
    "mstype",
    "msspace",
    "mfinalfunc",
    "mfinalfunc_extra",
    "mfinalfunc_modify",
    "minitcond",
    "sortop",
    "parallel",
    "sspace",
];

/// Argument types as a signature shows them: `integer, text`, or `*`.
pub(crate) fn shown_args(types: &[String]) -> String {
    if types.is_empty() {
        return String::from("*");
    }
    types
        .iter()
        .map(|t| shown_type(t))
        .collect::<Vec<_>>()
        .join(", ")
}

/// `(int, text)` for the stored argument list.
fn args_repr(types: &[String]) -> String {
    format!("({})", types.join(", "))
}

fn same_type(a: &str, b: &str) -> bool {
    identity_types(&args_repr(&[String::from(a)])) == identity_types(&args_repr(&[String::from(b)]))
}

impl Engine {
    pub(crate) fn exec_create_aggregate(
        &mut self,
        name: &str,
        or_replace: bool,
        args: Option<&[String]>,
        order_by: Option<&[String]>,
        options: &[(String, Option<String>)],
    ) -> Result<QueryResult, EngineError> {
        if order_by.is_some() {
            return Err(refused(String::from(
                "ordered-set aggregates made by CREATE AGGREGATE are not supported",
            )));
        }
        let key_name = self.object_create_key(name)?;
        let types = self.signature_types(args.unwrap_or_default())?;
        let repr = args_repr(&types);
        let key = function_signature_key(&key_name, &repr);
        let cat = self.active_catalog();
        if cat.functions().contains_key(&key) {
            return Err(refused(if or_replace {
                format!(
                    "cannot change routine kind\nDETAIL:  \"{}\" is a function.",
                    bare_of(&key_name)
                )
            } else {
                self.exists_message(&key_name)
            }));
        }
        if cat.aggregate(&key).is_some() && !or_replace {
            return Err(refused(self.exists_message(&key_name)));
        }
        let get = |k: &str| {
            options
                .iter()
                .find(|(o, _)| o == k || *o == format!("{k}1"))
                .and_then(|(_, v)| v.clone())
        };
        let flag = |k: &str| options.iter().any(|(o, _)| o == k);
        for (o, _) in options {
            if !KNOWN.contains(&o.as_str()) {
                self.warning(format!("aggregate attribute \"{o}\" not recognized"));
            }
        }
        let Some(stype) = get("stype") else {
            return Err(refused(String::from("aggregate stype must be specified")));
        };
        let stype = self.signature_type(&stype)?;
        let Some(sfunc_name) = get("sfunc") else {
            return Err(refused(String::from("aggregate sfunc must be specified")));
        };
        let mut sfunc_args = alloc::vec![stype.clone()];
        sfunc_args.extend(types.iter().cloned());
        let sfunc = self.aggregate_support(&sfunc_name, &sfunc_args)?;
        if !same_type(&sfunc.returns, &stype) {
            return Err(refused(format!(
                "return type of transition function {} is not {}",
                bare_of(&sfunc.name),
                shown_type(&stype)
            )));
        }
        let initcond = get("initcond");
        if sfunc.strict
            && initcond.is_none()
            && !types.first().is_some_and(|t| same_type(t, &stype))
        {
            return Err(refused(String::from(
                "must not omit initial value when transition function is strict and \
                 transition type is not compatible with input type",
            )));
        }
        if let Some(text) = &initcond {
            crate::eval::cast::cast_value(
                spg_storage::Value::text(text.clone()),
                spg_sql::ast::CastTarget::Named(stype.clone()),
            )
            .map_err(EngineError::Eval)?;
        }
        let finalfunc_extra = flag("finalfunc_extra");
        let finalfunc = match get("finalfunc") {
            Some(f) => {
                let mut fargs = alloc::vec![stype.clone()];
                if finalfunc_extra {
                    fargs.extend(types.iter().cloned());
                }
                let def = self.aggregate_support(&f, &fargs)?;
                Some(function_signature_key(&def.name, &def.args_repr))
            }
            None => None,
        };
        let rest = [
            "sfunc",
            "sfunc1",
            "stype",
            "stype1",
            "initcond",
            "initcond1",
        ];
        let def = AggregateDef {
            name: key_name,
            args_repr: repr,
            sfunc: function_signature_key(&sfunc.name, &sfunc.args_repr),
            stype,
            initcond,
            finalfunc,
            finalfunc_extra,
            options: options
                .iter()
                .filter(|(o, _)| KNOWN.contains(&o.as_str()) && !rest.contains(&o.as_str()))
                .filter(|(o, _)| o != "finalfunc" && o != "finalfunc_extra")
                .map(|(o, v)| (o.clone(), v.clone().unwrap_or_default()))
                .collect(),
            owner: Some(String::from(self.current_role())),
        };
        let cat = self.active_catalog_mut();
        if cat.aggregate(&key).is_some() {
            cat.replace_aggregate(def);
        } else {
            cat.create_aggregate(def);
        }
        Ok(self.aggregate_done())
    }

    fn exists_message(&self, key_name: &str) -> String {
        format!(
            "function \"{}\" already exists with same argument types",
            bare_of(key_name)
        )
    }

    /// The user function `name(types)` a support attribute names.
    fn aggregate_support(&self, name: &str, types: &[String]) -> Result<FunctionDef, EngineError> {
        let want = identity_types(&args_repr(types));
        self.active_catalog()
            .functions_on_path(name)
            .into_iter()
            .find(|f| identity_types(&f.args_repr) == want)
            .cloned()
            .ok_or_else(|| {
                let sig: Vec<String> = types.iter().map(|t| shown_type(t)).collect();
                refused(format!(
                    "function {}({}) does not exist",
                    display_key(name),
                    sig.join(", ")
                ))
            })
    }

    /// The key of the aggregate `name(types)` names, if there is one.
    pub(crate) fn aggregate_key(
        &self,
        name: &str,
        types: &[String],
    ) -> Result<Option<String>, EngineError> {
        let want = identity_types(&args_repr(&self.signature_types(types)?));
        Ok(self
            .active_catalog()
            .aggregates_on_path(name)
            .into_iter()
            .find(|a| identity_types(&a.args_repr) == want)
            .map(AggregateDef::key))
    }

    /// The aggregate `name(types)` names, or PostgreSQL's error for it. A
    /// built-in one is refused rather than changed in name only.
    fn aggregate_named(&self, name: &str, types: &[String]) -> Result<String, EngineError> {
        self.aggregate_key(name, types)?.ok_or_else(|| {
            if crate::aggregate::is_builtin_aggregate_name(bare_of(name)) {
                return refused(format!(
                    "built-in aggregate {}({}) cannot be altered",
                    bare_of(name),
                    shown_args(types)
                ));
            }
            refused(format!(
                "aggregate {}({}) does not exist",
                display_key(name),
                shown_args(types)
            ))
        })
    }

    pub(crate) fn exec_drop_aggregates(
        &mut self,
        items: &[(String, Vec<String>)],
        if_exists: bool,
        cascade: bool,
    ) -> Result<QueryResult, EngineError> {
        // every name is looked up before a built-in one is refused, as on PG
        let mut keys: Vec<String> = Vec::new();
        let mut builtin = None;
        for (name, types) in items {
            if let Some(key) = self.aggregate_key(name, types)? {
                keys.push(key);
                continue;
            }
            if crate::aggregate::is_builtin_aggregate_name(bare_of(name)) {
                builtin.get_or_insert((name, types));
                continue;
            }
            if !if_exists {
                return Err(refused(format!(
                    "aggregate {}({}) does not exist",
                    display_key(name),
                    shown_args(types)
                )));
            }
            let sig: Vec<String> = types
                .iter()
                .map(|t| crate::ddl::pg_signature_type_name(t))
                .collect();
            self.notice(format!(
                "aggregate {}({}) does not exist, skipping",
                display_key(name),
                if sig.is_empty() {
                    String::from("*")
                } else {
                    sig.join(",")
                }
            ));
        }
        if let Some((name, types)) = builtin {
            return Err(refused(format!(
                "cannot drop function {}({}) because it is required by the database system",
                bare_of(name),
                shown_args(types)
            )));
        }
        for key in &keys {
            self.drop_aggregate_readers(key, cascade)?;
            self.active_catalog_mut().drop_aggregate(key);
        }
        Ok(self.aggregate_done())
    }

    pub(crate) fn rename_aggregate(
        &mut self,
        name: &str,
        types: &[String],
        new_name: &str,
    ) -> Result<(), EngineError> {
        let key = self.aggregate_named(name, types)?;
        let def = self.active_catalog().aggregate(&key).expect("found");
        let schema = String::from(schema_of(&def.name));
        let renamed = qualified_key(&schema, new_name);
        self.move_aggregate(&key, &renamed, &schema)
    }

    pub(crate) fn set_aggregate_schema(
        &mut self,
        name: &str,
        types: &[String],
        schema: &str,
    ) -> Result<(), EngineError> {
        let key = self.aggregate_named(name, types)?;
        if !self.active_catalog().schema_exists(schema) {
            return Err(crate::schema_acl::schema_missing(schema));
        }
        let def = self.active_catalog().aggregate(&key).expect("found");
        let moved = qualified_key(schema, bare_of(&def.name));
        if moved == def.name {
            return Ok(());
        }
        self.move_aggregate(&key, &moved, schema)
    }

    fn move_aggregate(&mut self, key: &str, name: &str, schema: &str) -> Result<(), EngineError> {
        let def = self.active_catalog().aggregate(key).expect("found").clone();
        let taken = function_signature_key(name, &def.args_repr);
        let cat = self.active_catalog_mut();
        if cat.functions().contains_key(&taken) || !cat.rename_aggregate(key, name) {
            return Err(refused(format!(
                "function {}({}) already exists in schema \"{schema}\"",
                bare_of(name),
                crate::system_catalog::canonical_arg_types(&def.args_repr)
            )));
        }
        Ok(())
    }

    pub(crate) fn set_aggregate_owner(
        &mut self,
        name: &str,
        types: &[String],
        role: &str,
    ) -> Result<(), EngineError> {
        let key = self.aggregate_named(name, types)?;
        self.active_catalog_mut().set_aggregate_owner(&key, role);
        Ok(())
    }

    fn aggregate_done(&self) -> QueryResult {
        QueryResult::CommandOk {
            affected: 0,
            modified_catalog: self.catalog_change_is_committed(),
        }
    }
}
