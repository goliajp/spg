//! An image a release before 9.2.0 wrote holds SQL text in which
//! `position(a, b)` means `POSITION(a IN b)`. Each text is respelled as the
//! image is read, before any reader sees it, so that every reader finds one
//! reading. The image itself is not touched.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};

use spg_sql::keywords::{quote, quote_key};
use spg_sql::older_text::{self, Respelled};

use crate::{Catalog, FunctionDef, Index, PartitionRole, StorageError, TableSchema, TriggerDef};

mod remake;

/// The last image version a release before 9.2.0 wrote.
pub(crate) const LAST_OLDER_VERSION: u8 = 105;

/// Whether a call written with a comma was respelled since the database was
/// opened, one value for every copy of its catalog. The texts alone do not
/// tell: a client may have written `POSITION(a IN b)` itself.
#[derive(Debug, Clone, Default)]
pub(crate) struct Seen(Arc<AtomicBool>);

/// A stored text: the object it belongs to, and the statement that gives
/// the object another text on the release that stored it.
struct Kept<'a> {
    object: String,
    remake: &'a dyn Fn(&str) -> String,
}

/// The texts that called the built-in with a comma, each as its object and
/// the statement that stores it respelled.
#[derive(Default)]
struct Called {
    found: Vec<(String, String)>,
    /// The texts are respelled already: note the ones that hold the call.
    respelled: bool,
}

/// `text` as both readings agree on it, `None` where it stays as it is.
fn keep(
    kept: &Kept<'_>,
    text: &str,
    read: Respelled,
) -> Result<Option<(String, usize)>, StorageError> {
    match read {
        Respelled::Unparsed | Respelled::Unchanged => Ok(None),
        Respelled::Text {
            text, expr_calls, ..
        } => Ok(Some((text, expr_calls))),
        Respelled::Unverified { .. } => Err(StorageError::Unsupported(format!(
            "{} calls position with a comma in a way this release cannot rewrite, so the \
             database is not opened; nothing was changed. Open it with the release that wrote \
             it and run this statement with each position(x, y) in it written as \
             position(x IN y), then CHECKPOINT and upgrade: {}",
            kept.object,
            (kept.remake)(text)
        ))),
    }
}

impl Called {
    fn text(
        &mut self,
        text: &mut String,
        read: fn(&str) -> Respelled,
        object: impl Fn() -> String,
        remake: &dyn Fn(&str) -> String,
    ) -> Result<(), StorageError> {
        if self.respell(text, read, &object, remake)? {
            self.note((object(), remake(text)));
        }
        Ok(())
    }

    /// Respell `text`, and tell whether it calls the built-in so.
    fn respell(
        &mut self,
        text: &mut String,
        read: fn(&str) -> Respelled,
        object: &dyn Fn() -> String,
        remake: &dyn Fn(&str) -> String,
    ) -> Result<bool, StorageError> {
        if self.respelled {
            return Ok(older_text::holds_respelled_call(text));
        }
        // no spelling of the name that reads as it lacks one of these
        let lower = text.to_ascii_lowercase();
        if !(lower.contains("position") || lower.contains('\\') || lower.contains("uescape")) {
            return Ok(false);
        }
        let kept = Kept {
            object: object(),
            remake,
        };
        let Some((new, calls)) = keep(&kept, text, read(text))? else {
            return Ok(false);
        };
        *text = new;
        Ok(calls > 0)
    }

    /// A column keeps its default twice, and is named once.
    fn note(&mut self, entry: (String, String)) {
        if self.found.last() != Some(&entry) {
            self.found.push(entry);
        }
    }
}

/// Whether a function `name` that returns `returns` is a set-returning one
/// named `position`.
#[must_use]
pub fn is_set_returning_position(name: &str, returns: &str) -> bool {
    let returns = returns.trim_start().to_ascii_lowercase();
    spg_sql::namespace::bare_of(name).eq_ignore_ascii_case("position")
        && (returns.starts_with("setof") || returns.starts_with("table"))
}

impl Catalog {
    /// Respell every text this image holds. That release ran a user's
    /// set-returning `position` for some of these calls and the built-in
    /// for others, so with one the image is refused rather than read as
    /// either.
    pub(crate) fn respell_older_position(&mut self) -> Result<(), StorageError> {
        let mut called = Called::default();
        self.respell_texts(&mut called)?;
        if called.found.is_empty() {
            return Ok(());
        }
        self.note_older_position_call();
        let Some(f) = self.set_returning_position() else {
            return Ok(());
        };
        let mut message = format!(
            "the database has a set-returning function {}{}, and these objects call position \
             with a comma, which the release that wrote them ran as that function in some \
             places and as the built-in in others; the database is not opened, and nothing was \
             changed. Open it with that release and run the statements below as postgres, which call the \
             built-in (write {}(x, y) in place of POSITION((x) IN (y)) where the function is \
             meant), then CHECKPOINT and upgrade:",
            quote_key(&f.name),
            f.args_repr,
            schema_qualified(&f.name),
        );
        for (object, statement) in &called.found {
            message.push_str(&format!("\n{object}: {statement};"));
        }
        Err(StorageError::Unsupported(message))
    }

    fn set_returning_position(&self) -> Option<&FunctionDef> {
        (self.functions.values()).find(|f| is_set_returning_position(&f.name, &f.returns))
    }

    /// Whether a user has a set-returning function named `position`.
    #[must_use]
    pub fn has_set_returning_position(&self) -> bool {
        self.set_returning_position().is_some()
    }

    /// A statement of an older release's log held a call of `position`
    /// written with a comma, which was respelled.
    pub fn note_older_position_call(&self) {
        self.older_position_called.0.store(true, Ordering::Relaxed);
    }

    /// Each object whose text holds a respelled call of `position`, with the
    /// statement that stores that text on the release it came from.
    #[must_use]
    pub fn older_position_calls(&self) -> Vec<(String, String)> {
        if !self.older_position_called.0.load(Ordering::Relaxed) {
            return Vec::new();
        }
        let mut called = Called {
            respelled: true,
            ..Called::default()
        };
        (self.clone().respell_texts(&mut called)).expect("nothing is respelled");
        called.found
    }

    fn respell_texts(&mut self, called: &mut Called) -> Result<(), StorageError> {
        self.respell_tables(called)?;
        self.respell_triggers_and_rules(called)?;
        self.respell_views_and_domains(called)?;
        let names: Vec<String> = (self.functions.values())
            .map(|f| f.name.to_ascii_lowercase())
            .collect();
        for f in self.functions.make_mut().values_mut() {
            let same = names.iter().filter(|n| n.eq_ignore_ascii_case(&f.name));
            let overloaded = same.count() > 1;
            respell_routine(f, overloaded, called)?;
        }
        Ok(())
    }

    fn respell_tables(&mut self, called: &mut Called) -> Result<(), StorageError> {
        let partitions = remake::partitions(&self.tables);
        for t in self.tables.iter_mut().map(Arc::make_mut) {
            let table = quote_key(&t.schema.name);
            let alter = |what: String| format!("ALTER TABLE {table} {what}");
            let schema = Arc::make_mut(&mut t.schema);
            for c in &mut schema.columns {
                let name = quote(&c.name);
                let of = |what: &str| format!("the {what} of column {name} of table {table}");
                let default = |x: &str| alter(format!("ALTER COLUMN {name} SET DEFAULT {x}"));
                for text in [&mut c.default_text, &mut c.runtime_default]
                    .into_iter()
                    .flatten()
                {
                    called.text(text, older_text::expression, || of("default"), &default)?;
                }
                let generated =
                    |x: &str| alter(format!("ALTER COLUMN {name} SET EXPRESSION AS ({x})"));
                if let Some(text) = &mut c.generated_stored_expr {
                    let object = || of("generation expression");
                    called.text(text, older_text::expression, object, &generated)?;
                }
            }
            respell_checks(schema, called)?;
            for p in &mut schema.policies {
                let name = quote(&p.name);
                let object = || format!("policy {name} of table {table}");
                for (text, clause) in [
                    (&mut p.using_expr, "USING"),
                    (&mut p.with_check_expr, "WITH CHECK"),
                ] {
                    let remake = |x: &str| format!("ALTER POLICY {name} ON {table} {clause} ({x})");
                    if let Some(text) = text {
                        called.text(text, older_text::expression, object, &remake)?;
                    }
                }
            }
            respell_partition_indexes(schema, &partitions, called)?;
            for index in &mut t.indices {
                respell_index(index, called)?;
            }
        }
        Ok(())
    }

    fn respell_triggers_and_rules(&mut self, called: &mut Called) -> Result<(), StorageError> {
        for t in self.triggers.make_mut() {
            let remade = TriggerDef {
                when_condition: String::new(),
                ..t.clone()
            };
            let object = || format!("trigger {} on {}", quote(&t.name), quote_key(&t.table));
            let remake = |x: &str| remake::trigger(&remade, x);
            called.text(
                &mut t.when_condition,
                older_text::expression,
                object,
                &remake,
            )?;
        }
        for r in self.rules.make_mut() {
            let mut was = r.clone();
            let object = || format!("rule {} on {}", quote(&r.name), quote_key(&r.table));
            let remake = |x: &str| remake::rule(&was, x, &was.commands);
            let read = older_text::expression;
            let mut calls = called.respell(&mut r.when_condition, read, &object, &remake)?;
            was.when_condition.clone_from(&r.when_condition);
            for i in 0..r.commands.len() {
                let remake = |x: &str| {
                    let mut commands = was.commands.clone();
                    commands[i] = String::from(x);
                    remake::rule(&was, &was.when_condition, &commands)
                };
                let read = older_text::statement;
                calls |= called.respell(&mut r.commands[i], read, &object, &remake)?;
                was.commands[i].clone_from(&r.commands[i]);
            }
            if calls {
                called.note((
                    object(),
                    remake::rule(&was, &was.when_condition, &was.commands),
                ));
            }
        }
        Ok(())
    }

    fn respell_views_and_domains(&mut self, called: &mut Called) -> Result<(), StorageError> {
        for (key, v) in self.views.make_mut() {
            let name = quote_key(key);
            let columns: Vec<String> = v.columns.iter().map(|c| quote(c)).collect();
            let columns = match columns.as_slice() {
                [] => String::new(),
                some => format!(" ({})", some.join(", ")),
            };
            let check = match v.check_option {
                0 => "",
                1 => " WITH LOCAL CHECK OPTION",
                _ => " WITH CASCADED CHECK OPTION",
            };
            let remake = |x: &str| format!("CREATE OR REPLACE VIEW {name}{columns} AS {x}{check}");
            let object = || format!("view {name}");
            called.text(&mut v.body, older_text::statement, object, &remake)?;
        }
        for (key, body) in self.materialized_views.make_mut() {
            let name = quote_key(key);
            let remake = |x: &str| remake::materialized_view(&self.tables, key, x);
            let indexes: Vec<String> = (self.tables.iter())
                .filter(|t| t.schema.name == *key)
                .flat_map(|t| t.indices.iter().map(|i| quote_key(&i.name)))
                .collect();
            let object = || match indexes.as_slice() {
                [] => format!("materialized view {name}"),
                some => format!(
                    "materialized view {name}, whose indexes are to be made again after it ({})",
                    some.join(", ")
                ),
            };
            called.text(body, older_text::statement, object, &remake)?;
        }
        for (key, d) in self.domain_types.make_mut() {
            let name = quote_key(key);
            if let Some(text) = &mut d.default {
                let remake = |x: &str| format!("ALTER DOMAIN {name} SET DEFAULT {x}");
                let object = || format!("the default of domain {name}");
                called.text(text, older_text::expression, object, &remake)?;
            }
            for c in &mut d.checks {
                let check = quote(&c.name);
                let remake = |x: &str| {
                    format!(
                        "ALTER DOMAIN {name} DROP CONSTRAINT {check}; \
                         ALTER DOMAIN {name} ADD CONSTRAINT {check} CHECK ({x})"
                    )
                };
                let object = || format!("constraint {check} of domain {name}");
                called.text(&mut c.expr, older_text::expression, object, &remake)?;
            }
        }
        Ok(())
    }
}

/// `key` with its schema written, `public` where it has none.
fn schema_qualified(key: &str) -> String {
    let (schema, name) = spg_sql::namespace::split_key(key);
    let schema = if schema.is_empty() { "public" } else { schema };
    format!("{}.{}", quote(schema), quote(name))
}

/// An index is remade by what made it, which its texts do not tell in
/// full, so the statement drops it: it is made again after the upgrade.
fn respell_index(index: &mut Index, called: &mut Called) -> Result<(), StorageError> {
    let name = quote_key(&index.name);
    let texts = [&mut index.expression, &mut index.partial_predicate]
        .into_iter()
        .chain(&mut index.extra_expressions)
        .flatten();
    for text in texts {
        let remake = |_: &str| format!("DROP INDEX {name}");
        let object = || format!("index {name}, to be made again after the upgrade");
        called.text(text, older_text::expression, object, &remake)?;
    }
    Ok(())
}

fn respell_checks(schema: &mut TableSchema, called: &mut Called) -> Result<(), StorageError> {
    let table = quote_key(&schema.name);
    let was = schema.clone();
    let unnamed = || format!("the CHECKs without a name of table {table}");
    let mut first = None;
    for (i, c) in schema.checks.iter_mut().enumerate() {
        let Some(name) = c.name.as_deref().map(quote) else {
            let remake = |_: &str| remake::unnamed_checks(&was, &was.checks, i);
            if called.respell(&mut c.expr, older_text::expression, &unnamed, &remake)? {
                first.get_or_insert(i);
            }
            continue;
        };
        let object = || format!("constraint {name} of table {table}");
        let remake = |x: &str| remake::named_check(&table, &name, c.validated, x);
        called.text(&mut c.expr, older_text::expression, object, &remake)?;
    }
    if let Some(first) = first {
        let remade = remake::unnamed_checks(&was, &schema.checks, first);
        called.note((unnamed(), remade));
    }
    Ok(())
}

fn respell_partition_indexes(
    schema: &mut TableSchema,
    partitions: &BTreeMap<String, Vec<remake::Partition>>,
    called: &mut Called,
) -> Result<(), StorageError> {
    let was = schema.clone();
    let table = quote_key(&was.name);
    let partitions = partitions.get(&was.name).map_or(&[][..], Vec::as_slice);
    for role in [&mut schema.partition_role, &mut schema.sub_partition] {
        let Some(PartitionRole::Parent {
            kind,
            key_column_positions,
            index_template_sources,
        }) = role
        else {
            continue;
        };
        let object = || {
            format!(
                "an index of partitioned table {table}, which that release cannot drop; the \
                 table is made again without it, and it is to be made again after the upgrade, \
                 as are the owner, grants, policies, triggers, rules and foreign keys of the \
                 table; a view that reads the table is dropped first"
            )
        };
        let key = (*kind, key_column_positions.as_slice());
        let remake = |kept: &[String]| remake::partitioned(&was, key, partitions, kept);
        let mut kept = Vec::new();
        for text in index_template_sources.iter_mut() {
            let alone = |_: &str| remake(&[]);
            if !called.respell(text, older_text::statement, &object, &alone)? {
                kept.push(text.clone());
            }
        }
        if kept.len() < index_template_sources.len() {
            called.note((object(), remake(&kept)));
        }
    }
    Ok(())
}

fn respell_routine(
    f: &mut FunctionDef,
    overloaded: bool,
    called: &mut Called,
) -> Result<(), StorageError> {
    let read = match f.language.to_ascii_lowercase().as_str() {
        "sql" => older_text::sql_body,
        "plpgsql" => older_text::plpgsql_body,
        _ => return Ok(()),
    };
    let was = f.clone();
    let object = || format!("routine {}{}", quote_key(&was.name), was.args_repr);
    let remake = |x: &str| remake::routine(&was, x, overloaded);
    called.text(&mut f.body, read, object, &remake)
}

#[cfg(test)]
mod tests;
