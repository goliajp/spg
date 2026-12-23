//! The statements that give an object of an older release its text again,
//! run on that release: each leaves the object as it was in the rest.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec::Vec;

use spg_sql::ast::Statement;
use spg_sql::keywords::{quote, quote_key};
use spg_sql::namespace::{PUBLIC, split_key};

use crate::signature::{argument, input_args, split_args};
use crate::{
    AclItem, CheckConstraint, FunctionDef, PartitionBound, PartitionKind, PartitionRole, RuleDef,
    Table, TableSchema, TriggerDef, function_arg_types_written, priv_bits,
};

/// `statement` for the table `key`, whose bare name it is given: that
/// release finds a constraint without a name of its own, in a schema other
/// than `public`, only when the table is written without the schema.
fn in_schema(key: &str, statement: impl Fn(&str) -> String) -> String {
    let (schema, name) = split_key(key);
    let statement = statement(&quote(name));
    if schema == PUBLIC {
        return statement;
    }
    format!(
        "SET search_path = {}; {statement}; RESET search_path",
        quote(schema)
    )
}

/// The names that release gives the CHECKs of `schema`: one without a name
/// of its own is called after the one column its text names, if there is
/// one, and numbered from the second on.
fn check_names(schema: &TableSchema) -> Vec<String> {
    let table = split_key(&schema.name).1;
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    (schema.checks.iter())
        .map(|c| {
            if let Some(name) = &c.name {
                return name.clone();
            }
            let base = match columns_named(schema, &c.expr).as_slice() {
                [one] => format!("{table}_{one}_check"),
                _ => format!("{table}_check"),
            };
            let n = seen.entry(base.clone()).or_default();
            *n += 1;
            match *n {
                1 => base,
                n => format!("{base}{}", n - 1),
            }
        })
        .collect()
}

/// The columns whose names stand as words in `text`, outside its literals.
fn columns_named<'a>(schema: &'a TableSchema, text: &str) -> Vec<&'a str> {
    let mut found: Vec<&str> = Vec::new();
    for outside in text.split('\'').step_by(2) {
        for word in outside.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
            let word = word.trim_start_matches(|c: char| c.is_ascii_digit());
            let column = (schema.columns.iter())
                .find(|c| c.name.eq_ignore_ascii_case(word))
                .map(|c| c.name.as_str());
            if let Some(name) = column.filter(|name| !found.contains(name)) {
                found.push(name);
            }
        }
    }
    found
}

fn check_clause(expr: &str, validated: bool) -> String {
    let not_valid = if validated { "" } else { " NOT VALID" };
    format!("CHECK ({expr}){not_valid}")
}

pub(super) fn named_check(table: &str, name: &str, validated: bool, expr: &str) -> String {
    let check = check_clause(expr, validated);
    format!("ALTER TABLE {table} DROP CONSTRAINT {name}, ADD CONSTRAINT {name} {check}")
}

/// Every CHECK without a name of its own from the `from`th on, `checks`
/// their texts: a name is counted off, so one that went alone would leave
/// its name to the next. They go from the last to the first, whose names
/// stay what they are, and come back in order.
pub(super) fn unnamed_checks(
    schema: &TableSchema,
    checks: &[CheckConstraint],
    from: usize,
) -> String {
    let names = check_names(schema);
    let ours = || (from..checks.len()).filter(|i| checks[*i].name.is_none());
    let drops = ours().rev();
    let drops = drops.map(|i| format!("DROP CONSTRAINT {}", quote(&names[i])));
    let adds = ours().map(|i| {
        let c = &checks[i];
        format!("ADD {}", check_clause(&c.expr, c.validated))
    });
    let changes: Vec<String> = drops.chain(adds).collect();
    in_schema(&schema.name, |table| {
        format!("ALTER TABLE {table} {}", changes.join(", "))
    })
}

/// A partition: its name and where its rows are.
pub(super) type Partition = (String, String);

/// The partitions of each partitioned table, by the table's name.
pub(super) fn partitions(tables: &[Arc<Table>]) -> BTreeMap<String, Vec<Partition>> {
    let mut found: BTreeMap<String, Vec<Partition>> = BTreeMap::new();
    for t in tables {
        let list = |bounds: &[PartitionBound]| {
            let bounds: Vec<String> = bounds.iter().map(bound).collect();
            bounds.join(", ")
        };
        let (parent, bounds) = match &t.schema.partition_role {
            Some(PartitionRole::Range {
                parent_name,
                lower,
                upper,
            }) => (
                parent_name,
                format!("FOR VALUES FROM ({}) TO ({})", list(lower), list(upper)),
            ),
            Some(PartitionRole::List {
                parent_name,
                values,
            }) => (parent_name, format!("FOR VALUES IN ({})", list(values))),
            Some(PartitionRole::Hash {
                parent_name,
                modulus,
                remainder,
                ..
            }) => (
                parent_name,
                format!("FOR VALUES WITH (MODULUS {modulus}, REMAINDER {remainder})"),
            ),
            Some(PartitionRole::Default { parent_name }) => (parent_name, String::from("DEFAULT")),
            Some(PartitionRole::Parent { .. } | PartitionRole::Inherits { .. }) | None => continue,
        };
        let partition = (quote_key(&t.schema.name), bounds);
        found.entry(parent.clone()).or_default().push(partition);
    }
    found
}

fn bound(b: &PartitionBound) -> String {
    match b {
        PartitionBound::MinValue => String::from("MINVALUE"),
        PartitionBound::MaxValue => String::from("MAXVALUE"),
        PartitionBound::Null => String::from("NULL"),
        PartitionBound::SmallInt(n) => n.to_string(),
        PartitionBound::Int(n) => n.to_string(),
        PartitionBound::BigInt(n) => n.to_string(),
        PartitionBound::Text(s) => format!("'{}'", s.replace('\'', "''")),
        PartitionBound::Date(days) => format!("'{}'", date(i64::from(*days))),
        PartitionBound::TimestampTz(us) => {
            let (s, us) = (us.div_euclid(1_000_000), us.rem_euclid(1_000_000));
            let (day, s) = (date(s.div_euclid(86_400)), s.rem_euclid(86_400));
            let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
            format!("'{day} {h:02}:{m:02}:{s:02}.{us:06}+00'")
        }
        // no release that wrote the text kept such a bound
        PartitionBound::Value(v) => format!("{v:?}"),
    }
}

/// The day `days` after 1970-01-01.
fn date(days: i64) -> String {
    // counted from 0000-03-01, so that a leap day ends its year
    let days = days + 719_468;
    let (era, day) = (days.div_euclid(146_097), days.rem_euclid(146_097));
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let (month, next) = if month < 10 {
        (month + 3, 0)
    } else {
        (month - 9, 1)
    };
    format!("{:04}-{month:02}-{day:02}", era * 400 + year + next)
}

/// A partitioned table without its indexes that hold a call, which that
/// release can neither drop nor replace: the partitions, which refer to it
/// by name, are taken off it and put on a new one. `kept` are the other
/// indexes, which the partitions have already.
pub(super) fn partitioned(
    schema: &TableSchema,
    (kind, key): (PartitionKind, &[usize]),
    partitions: &[Partition],
    kept: &[String],
) -> String {
    let table = quote_key(&schema.name);
    let (in_schema, bare) = split_key(&schema.name);
    let older = quote(&format!("{bare}_older"));
    let older_key = match in_schema {
        PUBLIC => older.clone(),
        schema => format!("{}.{older}", quote(schema)),
    };
    let kind = match kind {
        PartitionKind::Range => "RANGE",
        PartitionKind::List => "LIST",
        PartitionKind::Hash => "HASH",
    };
    let key: Vec<String> = (key.iter())
        .map(|i| quote(&schema.columns[*i].name))
        .collect();
    let mut all: Vec<String> = Vec::new();
    for (name, _) in partitions {
        all.push(format!("ALTER TABLE {table} DETACH PARTITION {name}"));
    }
    all.push(format!("ALTER TABLE {table} RENAME TO {older}"));
    all.push(format!(
        "CREATE TABLE {table} (LIKE {older_key} INCLUDING ALL) PARTITION BY {kind} ({})",
        key.join(", ")
    ));
    for (name, bounds) in partitions {
        all.push(format!(
            "ALTER TABLE {table} ATTACH PARTITION {name} {bounds}"
        ));
    }
    all.extend(kept.iter().map(|index| on_only(index)));
    all.push(format!("DROP TABLE {older_key}"));
    all.join("; ")
}

/// A `CREATE INDEX` that leaves the partitions as they are.
fn on_only(index: &str) -> String {
    match spg_sql::parser::parse_stored_statement(index) {
        Ok(Statement::CreateIndex(mut i)) => {
            i.only = true;
            Statement::CreateIndex(i).to_string()
        }
        _ => String::from(index),
    }
}

/// What gives `object` (`FUNCTION f`, `m`) its grants again.
fn grants(object: &str, owner: &str, acl: &[AclItem]) -> String {
    const WORDS: [(u16, &str); 9] = [
        (priv_bits::INSERT, "INSERT"),
        (priv_bits::SELECT, "SELECT"),
        (priv_bits::UPDATE, "UPDATE"),
        (priv_bits::DELETE, "DELETE"),
        (priv_bits::TRUNCATE, "TRUNCATE"),
        (priv_bits::REFERENCES, "REFERENCES"),
        (priv_bits::TRIGGER, "TRIGGER"),
        (priv_bits::MAINTAIN, "MAINTAIN"),
        (priv_bits::EXECUTE, "EXECUTE"),
    ];
    let words = |privs: u16| {
        let held = WORDS.iter().filter(|(bit, _)| privs & bit != 0);
        let held: Vec<&str> = held.map(|(_, word)| *word).collect();
        held.join(", ")
    };
    let mut out = String::new();
    for a in acl.iter().filter(|a| a.grantee != owner) {
        let to = match a.grantee.as_str() {
            "" => String::from("PUBLIC"),
            role => quote(role),
        };
        for (privs, option) in [
            (a.privs & !a.grantable, ""),
            (a.privs & a.grantable, " WITH GRANT OPTION"),
        ] {
            if privs != 0 {
                let words = words(privs);
                out.push_str(&format!("; GRANT {words} ON {object} TO {to}{option}"));
            }
        }
    }
    out
}

/// The table of the name holds the columns, the owner and the grants.
pub(super) fn materialized_view(tables: &[Arc<Table>], key: &str, body: &str) -> String {
    let name = quote_key(key);
    let table = tables.iter().find(|t| t.schema.name == key);
    let columns: Vec<String> = (table.iter())
        .flat_map(|t| &t.schema.columns)
        .map(|c| quote(&c.name))
        .collect();
    let columns = match columns.as_slice() {
        [] => String::new(),
        some => format!(" ({})", some.join(", ")),
    };
    let mut out = format!(
        "DROP MATERIALIZED VIEW {name}; CREATE MATERIALIZED VIEW {name}{columns} AS {body}"
    );
    if let Some(t) = table {
        let owner = t.schema.owner.as_deref().unwrap_or(BOOTSTRAP);
        if owner != BOOTSTRAP {
            let owner = quote(owner);
            out.push_str(&format!(
                "; ALTER MATERIALIZED VIEW {name} OWNER TO {owner}"
            ));
        }
        let acl = t.schema.acl.as_deref().unwrap_or_default();
        out.push_str(&grants(&name, owner, acl));
    }
    out
}

/// The role the statements are run as.
const BOOTSTRAP: &str = "postgres";

/// `overloaded`: another routine has the name, so a grant tells them apart
/// by the arguments, which that release does not read for an array.
pub(super) fn routine(f: &FunctionDef, body: &str, overloaded: bool) -> String {
    let procedure = f.returns.eq_ignore_ascii_case("procedure");
    let kind = if procedure { "PROCEDURE" } else { "FUNCTION" };
    let name = quote_key(&f.name);
    let mut out = format!(
        "CREATE OR REPLACE {kind} {name}{}",
        with_quoted_names(&f.args_repr)
    );
    if !procedure {
        let returns = match f.returns.split_at_checked("table".len()) {
            Some((table, columns)) if table.eq_ignore_ascii_case("table") => {
                format!("{table}{}", with_quoted_names(columns))
            }
            _ => f.returns.clone(),
        };
        out.push_str(&format!(" RETURNS {returns}"));
    }
    out.push_str(&format!(" LANGUAGE {}", f.language));
    match f.volatility {
        crate::FN_VOLATILE => {}
        crate::FN_STABLE => out.push_str(" STABLE"),
        _ => out.push_str(" IMMUTABLE"),
    }
    for (on, word) in [
        (f.strict, " STRICT"),
        (f.security_definer, " SECURITY DEFINER"),
        (f.leakproof, " LEAKPROOF"),
        (f.parallel == crate::FN_PARALLEL_SAFE, " PARALLEL SAFE"),
        (
            f.parallel == crate::FN_PARALLEL_RESTRICTED,
            " PARALLEL RESTRICTED",
        ),
    ] {
        if on {
            out.push_str(word);
        }
    }
    for (value, word) in [(f.cost, "COST"), (f.rows, "ROWS")] {
        if let Some(n) = value {
            out.push_str(&format!(" {word} {n}"));
        }
    }
    out.push_str(&format!(" AS {}", in_dollars(body)));
    let owner = f.owner.as_deref().unwrap_or(BOOTSTRAP);
    if owner != BOOTSTRAP {
        // the owner of a routine is who replaced it last, and ALTER
        // FUNCTION there gives every overload to one
        out = format!("SET ROLE {}; {out}; RESET ROLE", quote(owner));
    }
    if let Some(acl) = &f.acl {
        let types = if overloaded {
            let types = function_arg_types_written(&input_args(&f.args_repr));
            format!("({})", types.join(", "))
        } else {
            String::new()
        };
        let object = format!("{kind} {name}{types}");
        out.push_str(&format!("; REVOKE ALL ON {object} FROM PUBLIC"));
        out.push_str(&grants(&object, owner, acl));
    }
    out
}

/// `args_repr`, or the columns of a TABLE, whose names stand as they are
/// kept, in the quotes they need.
fn with_quoted_names(args_repr: &str) -> String {
    let args: Vec<String> = (split_args(args_repr).into_iter())
        .map(|arg| {
            let (mode, name, ty) = argument(arg);
            let words = [mode.map(String::from), name.map(quote), Some(ty)];
            let words: Vec<String> = words.into_iter().flatten().collect();
            words.join(" ")
        })
        .collect();
    format!("({})", args.join(", "))
}

fn in_dollars(text: &str) -> String {
    let mut tag = String::from("$$");
    while text.contains(&tag) {
        tag.insert(1, 'b');
    }
    format!("{tag}{text}{tag}")
}

pub(super) fn trigger(t: &TriggerDef, when: &str) -> String {
    let (name, table) = (quote(&t.name), quote_key(&t.table));
    let columns: Vec<String> = t.update_columns.iter().map(|c| quote(c)).collect();
    let events: Vec<String> = (t.events.iter())
        .map(|e| match columns.as_slice() {
            [_, ..] if e.eq_ignore_ascii_case("update") => {
                format!("{e} OF {}", columns.join(", "))
            }
            _ => e.clone(),
        })
        .collect();
    let disable = if t.enabled == b'D' {
        format!("; ALTER TABLE {table} DISABLE TRIGGER {name}")
    } else {
        String::new()
    };
    format!(
        "DROP TRIGGER {name} ON {table}; CREATE TRIGGER {name} {} {} ON {table} FOR EACH {} \
         WHEN ({when}) EXECUTE FUNCTION {}(){disable}",
        t.timing,
        events.join(" OR "),
        t.for_each,
        quote_key(&t.function)
    )
}

pub(super) fn rule(r: &RuleDef, when: &str, commands: &[String]) -> String {
    let when = if when.is_empty() {
        String::new()
    } else {
        format!(" WHERE {when}")
    };
    let listed = match commands {
        [] => String::from("NOTHING"),
        [one] => one.clone(),
        some => format!("({})", some.join("; ")),
    };
    let rule = format!(
        "CREATE OR REPLACE RULE {} AS ON {} TO {}{when} DO {} {listed}",
        quote(&r.name),
        r.event,
        quote_key(&r.table),
        if r.instead { "INSTEAD" } else { "ALSO" }
    );
    if commands.len() < 2 {
        return rule;
    }
    // that release ends a client's statement at the first `;`
    let execute = format!("BEGIN EXECUTE '{}'; END", rule.replace('\'', "''"));
    format!("DO {}", in_dollars(&execute))
}
