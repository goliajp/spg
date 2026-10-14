//! `CREATE`, `ALTER` and `DROP TEXT SEARCH DICTIONARY`. A dictionary is
//! made on the `simple` template (STOPWORDS, ACCEPT) or the `snowball` one
//! (LANGUAGE, STOPWORDS), in the languages SPG has stemmers and stopword
//! lists for, and refused as PostgreSQL 18.6 refuses one otherwise.

use alloc::borrow::Cow;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{AlterObjectKind, Statement};
use spg_sql::namespace::{SEP, bare_of, qualified_key, schema_of, split_key};
use spg_storage::TsDictDef;

use super::conversions::written;
use super::owner_checks::written as shown;
use crate::fts::TsDict;
use crate::{Engine, EngineError, QueryResult};

mod deps;
mod options;
use options::{compile, template};
pub(crate) use options::{init_option, made};

fn raised(sqlstate: &'static str, message: String) -> EngineError {
    EngineError::Raised {
        sqlstate: Cow::Borrowed(sqlstate),
        message,
    }
}

fn missing(name: &str) -> EngineError {
    raised(
        "42704",
        format!("text search dictionary \"{}\" does not exist", shown(name)),
    )
}

impl Engine {
    /// The dictionary `name` names, as a key: in its written schema or the
    /// first on the search path holding one. `Err` names a written schema
    /// that does not exist.
    pub(crate) fn find_ts_dict(&self, name: &str) -> Result<Option<String>, EngineError> {
        let cat = self.active_catalog();
        let (schema, bare) = written(name);
        if let Some(schema) = schema {
            if schema != "pg_catalog" && !cat.schema_exists(schema) {
                return Err(crate::schema_acl::schema_missing(schema));
            }
            let key = self.qualified_creation_key(&qualified_key(schema, bare));
            return Ok(cat.ts_dict(&key).is_some().then_some(key));
        }
        Ok(self
            .search_path()
            .iter()
            .filter(|s| cat.schema_exists(s))
            .map(|s| self.qualified_creation_key(&qualified_key(s, bare)))
            .find(|k| cat.ts_dict(k).is_some()))
    }

    fn ts_dict_named(&self, name: &str) -> Result<String, EngineError> {
        self.find_ts_dict(name)?.ok_or_else(|| missing(name))
    }

    /// A dictionary as messages name it: bare when the search path finds it.
    pub(crate) fn ts_dict_shown(&self, key: &str) -> String {
        let bare = bare_of(key);
        match self.find_ts_dict(bare) {
            Ok(Some(k)) if k == key => String::from(bare),
            _ => format!("{}.{bare}", schema_of(key)),
        }
    }

    fn require_ts_dict_key_owner(&self, key: &str, name: &str) -> Result<(), EngineError> {
        let owner = self
            .active_catalog()
            .ts_dict(key)
            .and_then(|d| d.owner.clone());
        self.require_owner(owner.as_deref(), || {
            format!("text search dictionary {}", shown(name))
        })
    }

    /// `ALTER TEXT SEARCH DICTIONARY … RENAME / OWNER / SET SCHEMA` by its
    /// owner: its schema, or `None` for a missing one, left to the statement.
    pub(crate) fn require_ts_dict_owner(&self, name: &str) -> Result<Option<String>, EngineError> {
        let Ok(Some(key)) = self.find_ts_dict(name) else {
            return Ok(None);
        };
        let owner = self
            .active_catalog()
            .ts_dict(&key)
            .and_then(|d| d.owner.clone());
        self.require_owner(owner.as_deref(), || {
            format!("text search dictionary {}", bare_of(&key))
        })?;
        Ok(Some(String::from(schema_of(&key))))
    }

    /// A dictionary a configuration's mapping names, as the mapping keeps
    /// it: a built-in one's name, else the key of one made here.
    pub(crate) fn ts_config_dictionary(&self, name: &str) -> Result<String, EngineError> {
        if let Some(d) = TsDict::from_name(&shown(name)) {
            return Ok(d.name());
        }
        self.find_ts_dict(name)?.ok_or_else(|| missing(name))
    }

    pub(crate) fn exec_ts_dict_statement(
        &mut self,
        stmt: &Statement,
    ) -> Result<QueryResult, EngineError> {
        match stmt {
            Statement::CreateTsDictionary { name, options } => {
                self.exec_create_ts_dict(name, options)?;
            }
            Statement::AlterTsDictionary { name, options } => {
                self.exec_alter_ts_dict(name, options)?;
            }
            Statement::DropObjects {
                names,
                if_exists,
                cascade,
                ..
            } => self.exec_drop_ts_dicts(names, *if_exists, *cascade)?,
            Statement::AlterObjectSetSchema {
                kind: AlterObjectKind::TsDict,
                name,
                schema,
                ..
            } => self.set_ts_dict_schema(name, schema)?,
            other => return Err(raised("0A000", format!("cannot perform {other}"))),
        }
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: self.catalog_change_is_committed(),
        })
    }

    fn exec_create_ts_dict(
        &mut self,
        name: &str,
        options: &[(String, Option<String>)],
    ) -> Result<(), EngineError> {
        let key = match written(name) {
            (Some(schema), bare) => {
                if !self.active_catalog().schema_exists(schema) {
                    return Err(crate::schema_acl::schema_missing(schema));
                }
                self.qualified_creation_key(&qualified_key(schema, bare))
            }
            (None, bare) => self.creation_key(bare, false)?,
        };
        let mut tmpl = None;
        let mut rest = Vec::new();
        for (k, v) in options {
            let v = v.clone().unwrap_or_default();
            if k == "template" {
                tmpl = Some(v);
            } else {
                rest.push((k.clone(), v));
            }
        }
        let Some(tmpl) = tmpl else {
            return Err(raised(
                "42P17",
                String::from("text search template is required"),
            ));
        };
        let template = template(&tmpl)?;
        compile(template, &rest)?;
        let def = TsDictDef {
            key: key.clone(),
            template: String::from(template),
            options: rest,
            owner: Some(String::from(self.current_role())),
        };
        if !self.active_catalog_mut().create_ts_dict(def) {
            let nsp = crate::system_catalog::namespace_oid_for_relname(self.active_catalog(), &key);
            return Err(raised(
                "23505",
                format!(
                    "duplicate key value violates unique constraint \"pg_ts_dict_dictname_index\"\n\
                     DETAIL:  Key (dictname, dictnamespace)=({}, {nsp}) already exists.",
                    bare_of(&key)
                ),
            ));
        }
        Ok(())
    }

    fn exec_alter_ts_dict(
        &mut self,
        name: &str,
        options: &[(String, Option<String>)],
    ) -> Result<(), EngineError> {
        let key = self.ts_dict_named(name)?;
        self.require_ts_dict_key_owner(&key, name)?;
        let mut def = self.active_catalog().ts_dict(&key).cloned().expect("found");
        for (k, v) in options {
            def.options.retain(|(ok, _)| ok != k);
            if let Some(v) = v {
                def.options.push((k.clone(), v.clone()));
            }
        }
        compile(&def.template, &def.options)?;
        self.active_catalog_mut().set_ts_dict(def);
        Ok(())
    }

    fn exec_drop_ts_dicts(
        &mut self,
        names: &[String],
        if_exists: bool,
        cascade: bool,
    ) -> Result<(), EngineError> {
        let mut keys = Vec::new();
        for name in names {
            if TsDict::from_name(&shown(name)).is_some() {
                return Err(raised(
                    "2BP01",
                    format!(
                        "cannot drop text search dictionary {} because it is required by the \
                         database system",
                        bare_of(name)
                    ),
                ));
            }
            match self.find_ts_dict(name)? {
                Some(key) => {
                    self.require_ts_dict_key_owner(&key, name)?;
                    keys.push(key);
                }
                None if if_exists => self.notice(format!(
                    "text search dictionary \"{}\" does not exist, skipping",
                    shown(name)
                )),
                None => return Err(missing(name)),
            }
        }
        for key in &keys {
            self.drop_ts_dict_dependents(key, cascade)?;
        }
        for key in &keys {
            self.active_catalog_mut().drop_ts_dict(key);
        }
        Ok(())
    }

    pub(crate) fn rename_ts_dict(&mut self, name: &str, new_name: &str) -> Result<(), EngineError> {
        let key = self.ts_dict_named(name)?;
        let schema = split_key(&key).0;
        let new_key = match key.rfind(SEP) {
            Some(i) => format!("{}{new_name}", &key[..=i]),
            None => String::from(new_name),
        };
        self.move_ts_dict(&key, &new_key, new_name, schema)
    }

    fn set_ts_dict_schema(&mut self, name: &str, schema: &str) -> Result<(), EngineError> {
        let key = self.ts_dict_named(name)?;
        self.require_ts_dict_key_owner(&key, name)?;
        if !self.active_catalog().schema_exists(schema) {
            return Err(crate::schema_acl::schema_missing(schema));
        }
        let bare = bare_of(&key);
        let new_key = self.qualified_creation_key(&qualified_key(schema, bare));
        if new_key == key {
            return Ok(());
        }
        self.move_ts_dict(&key, &new_key, bare, schema)
    }

    pub(crate) fn set_ts_dict_owner(&mut self, name: &str, role: &str) -> Result<(), EngineError> {
        let key = self.ts_dict_named(name)?;
        let mut def = self.active_catalog().ts_dict(&key).cloned().expect("found");
        def.owner = Some(String::from(role));
        self.active_catalog_mut().set_ts_dict(def);
        Ok(())
    }
}
