//! A routine's attributes and the parameters it runs with: what `CREATE
//! FUNCTION` and `ALTER FUNCTION` declare, kept as `pg_proc` holds them.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{FunctionParallel, FunctionVolatility, RoutineAction};
use spg_storage::{FunctionDef, Value};

use crate::eval::{EvalContext, EvalError};
use crate::{Engine, EngineError, QueryResult};

pub(crate) fn volatility_code(v: FunctionVolatility) -> u8 {
    match v {
        FunctionVolatility::Immutable => spg_storage::FN_IMMUTABLE,
        FunctionVolatility::Stable => spg_storage::FN_STABLE,
        FunctionVolatility::Volatile => spg_storage::FN_VOLATILE,
    }
}

pub(crate) fn parallel_code(p: FunctionParallel) -> u8 {
    match p {
        FunctionParallel::Safe => spg_storage::FN_PARALLEL_SAFE,
        FunctionParallel::Restricted => spg_storage::FN_PARALLEL_RESTRICTED,
        FunctionParallel::Unsafe => spg_storage::FN_PARALLEL_UNSAFE,
    }
}

/// `pg_proc.proconfig`: NULL for a routine with no settings.
pub(crate) fn proconfig(def: &FunctionDef) -> Value<'static> {
    if def.config.is_empty() {
        return Value::Null;
    }
    Value::TextArray(def.config.iter().cloned().map(Some).collect())
}

/// `pg_get_functiondef`'s `SET` lines, one per setting: a list parameter's
/// elements each quoted as a literal, any other value whole.
pub(crate) fn set_lines(def: &FunctionDef) -> String {
    let literal = |v: &str| alloc::format!("'{}'", v.replace('\'', "''"));
    let mut out = String::new();
    for entry in &def.config {
        let (name, value) = entry.split_once('=').unwrap_or((entry, ""));
        let list = spg_sql::parser::LIST_PARAMETERS
            .iter()
            .any(|l| l.eq_ignore_ascii_case(name));
        let value = if list {
            let items: Vec<String> = list_items(value).iter().map(|i| literal(i)).collect();
            items.join(", ")
        } else {
            literal(value)
        };
        let name = spg_sql::keywords::quote(name);
        out.push_str(&alloc::format!(" SET {name} TO {value}\n"));
    }
    out
}

/// The elements of a list parameter's value, an identifier's quotes taken off.
fn list_items(value: &str) -> Vec<String> {
    let (mut items, mut cur, mut quoted) = (Vec::new(), String::new(), false);
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                cur.push('"');
            }
            '"' => quoted = !quoted,
            ',' if !quoted => items.push(core::mem::take(&mut cur).trim().into()),
            c => cur.push(c),
        }
    }
    items.push(String::from(cur.trim()));
    items
}

/// The name an entry of `config` sets, as the entry spells it.
pub(crate) fn entry_name(entry: &str) -> &str {
    entry.split_once('=').map_or(entry, |(n, _)| n)
}

impl Engine {
    /// `config` with the parameter actions in `actions` applied: each value
    /// checked as SET would check it, under the parameter's own spelling.
    pub(crate) fn routine_config(
        &self,
        mut config: Vec<String>,
        actions: &[RoutineAction],
    ) -> Result<Vec<String>, EngineError> {
        for a in actions {
            let (name, value) = match a {
                RoutineAction::ResetAll => {
                    config.clear();
                    continue;
                }
                RoutineAction::Set(name, value) => (name, value.clone()),
                RoutineAction::SetFromCurrent(name) => (name, Some(self.current_value(name)?)),
                _ => continue,
            };
            let canon = crate::system_catalog::canonical_guc_name(name);
            config.retain(|e| !entry_name(e).eq_ignore_ascii_case(&canon));
            let Some(value) = value else {
                continue;
            };
            self.check_parameter_change(name, crate::parameter_acls::Via::Set)?;
            crate::guc_values::validate(name, &value)?;
            config.push(alloc::format!("{canon}={value}"));
        }
        Ok(config)
    }

    /// The session's value of `name`, as `current_setting` reads it.
    fn current_value(&self, name: &str) -> Result<String, EngineError> {
        let call = alloc::format!("current_setting('{}')", name.replace('\'', "''"));
        let expr = spg_sql::parser::parse_expression(&call)
            .map_err(|e| EngineError::Unsupported(alloc::format!("{e}")))?;
        let ctx = self.ev_ctx(&[], None);
        let row = spg_storage::Row::new(Vec::new());
        match crate::eval::eval_expr(&expr, &row, &ctx).map_err(EngineError::Eval)? {
            Value::Text(t) => Ok(t.into_owned()),
            _ => Ok(String::new()),
        }
    }

    /// `ALTER FUNCTION` with attribute or parameter changes: applied to the
    /// routine `key` names, whose owner the caller has checked. A form that
    /// changes neither is taken without doing anything.
    pub(crate) fn alter_routine(
        &mut self,
        key: &str,
        actions: &[RoutineAction],
    ) -> Result<QueryResult, EngineError> {
        if actions.is_empty() {
            return Ok(QueryResult::CommandOk {
                affected: 0,
                modified_catalog: false,
            });
        }
        let Some(old) = self.active_catalog().functions().get(key).cloned() else {
            return Err(EngineError::Unsupported(alloc::format!(
                "function {key} does not exist"
            )));
        };
        let mut def: FunctionDef = old;
        def.config = self.routine_config(core::mem::take(&mut def.config), actions)?;
        for a in actions {
            match a {
                RoutineAction::Volatility(v) => def.volatility = volatility_code(*v),
                RoutineAction::Strict(b) => def.strict = *b,
                RoutineAction::SecurityDefiner(b) => def.security_definer = *b,
                RoutineAction::Leakproof(b) => def.leakproof = *b,
                RoutineAction::Parallel(p) => def.parallel = parallel_code(*p),
                RoutineAction::Cost(n) => def.cost = Some(*n),
                RoutineAction::Rows(n) => def.rows = Some(*n),
                _ => {}
            }
        }
        self.active_catalog_mut()
            .create_function(def, true)
            .map_err(EngineError::Storage)?;
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: true,
        })
    }
}

/// The settings of `def` as session entries: lower-case name, value.
fn entries(def: &FunctionDef) -> Vec<(String, String)> {
    config_entries(&def.config)
}

fn config_entries(config: &[String]) -> Vec<(String, String)> {
    (config.iter())
        .map(|e| e.split_once('=').unwrap_or((e, "")))
        .map(|(n, v)| (n.to_ascii_lowercase(), String::from(v)))
        .collect()
}

/// Run `f` with `def`'s `search_path`, if it sets one, as the path names
/// are looked up on, in place of the session's and a maintenance
/// operation's.
pub(crate) fn on_path<R>(config: &[String], role: &str, f: impl FnOnce() -> R) -> R {
    let path = config_entries(config)
        .into_iter()
        .find(|(n, _)| n == "search_path");
    #[cfg(feature = "std")]
    if let Some((_, raw)) = path {
        let path = crate::acl::schema_gate::path_of(&raw, role);
        return crate::maintenance_path::lifted(|| {
            spg_storage::name_context::with_search_path(path, f)
        });
    }
    #[cfg(not(feature = "std"))]
    let _ = (path, role);
    f()
}

/// A call of `def`, which sets parameters: the body runs with them set,
/// the caller's settings untouched. An engine that runs the body's queries
/// is a copy of the caller's, holding them in its session.
pub(crate) fn call_with_settings(
    def: &FunctionDef,
    args: &[Value<'_>],
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    let set = entries(def);
    if let Some(engine) = ctx.engine {
        for (name, _) in &set {
            engine
                .check_parameter_change(name, crate::parameter_acls::Via::Set)
                .map_err(crate::plpgsql::errors::engine_to_eval)?;
        }
    }
    let mut gucs = ctx.session_gucs.cloned().unwrap_or_default();
    gucs.extend(set.iter().cloned());
    let mut copy = match (ctx.engine, ctx.catalog) {
        (Some(e), _) => Some(e.trigger_reader()),
        (None, Some(cat)) => Some(Engine::over(cat)),
        (None, None) => None,
    };
    if let Some(e) = copy.as_mut() {
        e.sess_settings_mut()
            .session_params
            .extend(set.iter().cloned());
        e.refresh_render_style();
    }
    let mut inner = ctx.clone();
    inner.session_gucs = Some(&gucs);
    if let Some(e) = &copy {
        inner.render_style = e.sess().render_style;
    }
    inner.engine = copy.as_ref().or(ctx.engine);
    let mut bare = def.clone();
    let settings = core::mem::take(&mut bare.config);
    let role = ctx.engine.map_or("", Engine::current_role);
    // a call that writes comes back to run writable, settings and all
    on_path(&def.config, role, || {
        crate::eval::functions::call_user_function(&bare, args, &inner)
    })
    .map_err(|e| match e {
        EvalError::WritingCall { mut def, args } if def.config.is_empty() => {
            def.config.clone_from(&settings);
            EvalError::WritingCall { def, args }
        }
        e => e,
    })
}

impl Engine {
    /// Run `f` with `def`'s settings in this session, then put back what
    /// was there: a call that writes runs on the session itself.
    pub(crate) fn with_routine_settings<R>(
        &mut self,
        def: &FunctionDef,
        f: impl FnOnce(&mut Self) -> Result<R, EngineError>,
    ) -> Result<R, EngineError> {
        let set = entries(def);
        for (name, _) in &set {
            self.check_parameter_change(name, crate::parameter_acls::Via::Set)?;
        }
        let params = &mut self.sess_settings_mut().session_params;
        let before: Vec<(String, Option<String>)> = (set.iter())
            .map(|(n, v)| (n.clone(), params.insert(n.clone(), v.clone())))
            .collect();
        self.refresh_render_style();
        let role = String::from(self.current_role());
        let out = on_path(&def.config, &role, || f(self));
        let params = &mut self.sess_settings_mut().session_params;
        for (name, old) in before.into_iter().rev() {
            match old {
                Some(v) => params.insert(name, v),
                None => params.remove(&name),
            };
        }
        self.refresh_render_style();
        out
    }
}
