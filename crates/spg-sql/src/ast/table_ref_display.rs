//! A FROM item printed back as SQL that reads to the same item, which is
//! what a view's stored text is made of.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use super::table_ref::write_values;
use super::{Expr, TableRef, fmt_json_table_columns, quote_ident};

impl fmt::Display for TableRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // the dynamic table-ref shapes (LATERAL, table functions,
        // JSON_TABLE) render whole, so a view body or WAL replay re-parses
        if let Some(inner) = self.lateral_subquery.as_ref().and_then(|q| q.from.as_ref())
            && self.nested_join
        {
            return write!(f, "({inner})");
        }
        // a relation with a column list, as it was written
        if let Some(inner) = self.lateral_subquery.as_ref().and_then(|q| q.from.as_ref())
            && self.renamed_relation
        {
            write!(f, "{} AS {}", inner.primary, quote_ident(&self.name))?;
            return write_column_aliases(f, &self.unnest_column_aliases);
        }
        if let Some(jt) = &self.json_table {
            write!(f, "JSON_TABLE({}, '{}'", jt.doc, jt.row_path)?;
            if !jt.passing.is_empty() {
                f.write_str(" PASSING ")?;
                for (i, (n, e)) in jt.passing.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{e} AS {}", quote_ident(n))?;
                }
            }
            f.write_str(" COLUMNS (")?;
            fmt_json_table_columns(f, &jt.columns)?;
            f.write_str(")")?;
            super::json_table::fmt_behavior(f, &jt.on_error, "ERROR")?;
            f.write_str(")")?;
            if let Some(a) = &self.alias {
                write!(f, " AS {}", quote_ident(a))?;
            }
            return Ok(());
        }
        if let Some(xt) = &self.xml_table {
            f.write_str(if self.lateral { "LATERAL " } else { "" })?;
            write!(f, "{xt}")?;
            if let Some(a) = &self.alias {
                write!(f, " AS {}", quote_ident(a))?;
                write_column_aliases(f, &self.unnest_column_aliases)?;
            }
            return Ok(());
        }
        if let Some(xt) = self.wrapped_xml_table() {
            return write!(f, "{xt}");
        }
        // the parser's wrapper reads back as the function it wraps
        if self.srf_wrapper
            && let Some(wrapped) = self.lateral_subquery.as_ref().and_then(|q| q.from.as_ref())
        {
            // bare: in a join the parser wraps it again, where LATERAL would take
            // the json_each family down another path
            write!(f, "{}", wrapped.primary)?;
            return write_column_aliases(f, &self.unnest_column_aliases);
        }
        if let Some(inner) = &self.lateral_subquery {
            // LATERAL only where it was written: a stored view body keeps the distinction
            f.write_str(if self.lateral { "LATERAL (" } else { "(" })?;
            if let Some(rows) = self.values_rows() {
                write_values(f, rows)?;
            } else {
                write!(f, "{inner}")?;
            }
            f.write_str(")")?;
            if let Some(a) = &self.alias {
                write!(f, " AS {}", quote_ident(a))?;
                write_column_aliases(f, &self.unnest_column_aliases)?;
            }
            return Ok(());
        }
        if let Some(expr) = &self.unnest_expr {
            // a several-array UNNEST lowers onto one zipped argument
            match expr.as_ref() {
                Expr::FunctionCall { name, args, .. } if name == "__unnest_zip" => {
                    let args: Vec<String> = args.iter().map(|a| format!("{a}")).collect();
                    write!(f, "UNNEST({})", args.join(", "))?;
                }
                Expr::FunctionCall { name, args, .. } if name == "__regexp_split_to_table" => {
                    let args: Vec<String> = args.iter().map(|a| format!("{a}")).collect();
                    write!(f, "regexp_split_to_table({})", args.join(", "))?;
                }
                expr => write!(f, "UNNEST({expr})")?,
            }
            write_ordinality(f, self.with_ordinality)?;
            if let Some(a) = &self.alias {
                write!(f, " AS {}", quote_ident(a))?;
                write_column_aliases(f, &self.unnest_column_aliases)?;
            }
            return write_column_defs(f, self.alias.as_deref(), &self.column_defs);
        }
        // `jsonb_each(…)` alone in FROM, held apart from the other calls
        if let Some((fn_name, arg)) = &self.jsonb_each_text_arg {
            write!(f, "{fn_name}({arg})")?;
            if let Some(a) = &self.alias {
                write!(f, " AS {}", quote_ident(a))?;
                write_column_aliases(f, &self.unnest_column_aliases)?;
            }
            return Ok(());
        }
        // 7.38.1 S5.1 — a FROM-position table function must re-render
        // as the CALL, not its bare name: ARRAY(subquery) desugars by
        // re-parsing the subquery's canonical text, and a dropped
        // argument list turned `pg_options_to_table(x)` into a
        // relation lookup that does not exist.
        if let Some(call) = &self.table_fn_call {
            let (fn_name, args) = call.as_ref();
            write!(f, "{}(", super::routine::shown_call_name(fn_name))?;
            for (i, a) in args.iter().enumerate() {
                if i > 0 {
                    f.write_str(", ")?;
                }
                write!(f, "{a}")?;
            }
            f.write_str(")")?;
            write_ordinality(f, self.with_ordinality)?;
            if let Some(a) = &self.alias {
                write!(f, " AS {}", quote_ident(a))?;
                if !self.unnest_column_aliases.is_empty() {
                    f.write_str("(")?;
                    for (i, c) in self.unnest_column_aliases.iter().enumerate() {
                        if i > 0 {
                            f.write_str(", ")?;
                        }
                        write!(f, "{}", quote_ident(c))?;
                    }
                    f.write_str(")")?;
                }
            }
            return write_column_defs(f, self.alias.as_deref(), &self.column_defs);
        }
        // ROWS FROM, each item as written: the parser keeps a set-returning
        // call as an array item, which reads back the same
        if let Some(items) = &self.rows_from {
            let items: Vec<String> = items.iter().map(|(n, a)| rows_from_item(n, a)).collect();
            write!(f, "ROWS FROM ({})", items.join(", "))?;
            write_ordinality(f, self.with_ordinality)?;
            if let Some(a) = &self.alias {
                write!(f, " AS {}", quote_ident(a))?;
                let cols: Vec<String> = self
                    .unnest_column_aliases
                    .iter()
                    .map(|c| quote_ident(c))
                    .collect();
                if !cols.is_empty() {
                    write!(f, " ({})", cols.join(", "))?;
                }
            }
            return Ok(());
        }
        if let Some(args) = &self.generate_series_args {
            let args: Vec<String> = args.iter().map(|a| format!("{a}")).collect();
            write!(f, "generate_series({})", args.join(", "))?;
            write_ordinality(f, self.with_ordinality)?;
            if let Some(a) = &self.alias {
                write!(f, " AS {}", quote_ident(a))?;
                let cols: Vec<String> = self
                    .unnest_column_aliases
                    .iter()
                    .map(|c| quote_ident(c))
                    .collect();
                if !cols.is_empty() {
                    write!(f, " ({})", cols.join(", "))?;
                }
            }
            return Ok(());
        }
        if self.only {
            f.write_str("ONLY ")?;
        }
        write_relation(f, &self.name, self.qualified)?;
        if let Some(seg) = self.as_of_segment {
            write!(f, " AS OF SEGMENT {seg}")?;
        }
        if let Some(a) = &self.alias {
            write!(f, " AS {}", quote_ident(a))?;
        }
        Ok(())
    }
}

/// ` WITH ORDINALITY` after a table function that carries it.
fn write_ordinality(f: &mut fmt::Formatter<'_>, on: bool) -> fmt::Result {
    f.write_str(if on { " WITH ORDINALITY" } else { "" })
}

impl TableRef {
    /// The written call behind one entry of the ROWS FROM execution list.
    #[must_use]
    pub fn rows_from_call<'a>(name: &'a str, args: &'a [Expr]) -> (&'a str, &'a [Expr]) {
        match (name, args) {
            (
                "__array",
                [
                    Expr::FunctionCall {
                        name, args: inner, ..
                    },
                ],
            ) => match name.as_str() {
                "string_to_array" => ("string_to_table", inner),
                "__regexp_split_to_table" => ("regexp_split_to_table", inner),
                "jsonb_array_elements"
                | "json_array_elements"
                | "jsonb_array_elements_text"
                | "json_array_elements_text"
                | "jsonb_object_keys"
                | "json_object_keys"
                | "skeys"
                | "svals"
                | "generate_subscripts" => (name, inner),
                _ => ("unnest", args),
            },
            ("__array" | "__rows_from_unnest", _) => ("unnest", args),
            (name, args) => (name, args),
        }
    }
}

fn rows_from_item(name: &str, args: &[Expr]) -> String {
    let (name, args) = TableRef::rows_from_call(name, args);
    let args: Vec<String> = args.iter().map(|a| format!("{a}")).collect();
    format!("{name}({})", args.join(", "))
}

/// A relation's name as the text must spell it to name the same relation:
/// a schema the deparse put in front written out, and `public.` written
/// back for a reference the client qualified, which the search path would
/// otherwise reinterpret; an internal relation has no schema to write.
pub(super) fn write_relation(
    f: &mut fmt::Formatter<'_>,
    name: &str,
    qualified: bool,
) -> fmt::Result {
    match name.split_once('.') {
        Some((schema @ ("public" | "pg_catalog" | "information_schema"), rest)) => {
            write!(f, "{schema}.{}", quote_ident(rest))
        }
        _ if qualified && !crate::namespace::is_qualified(name) && !name.starts_with("__spg_") => {
            write!(f, "public.{}", quote_ident(name))
        }
        _ => write!(f, "{}", quote_ident(name)),
    }
}

/// A DML statement's target: `[ONLY ]name[ AS alias]`.
pub(super) fn write_target(
    f: &mut fmt::Formatter<'_>,
    name: &str,
    qualified: bool,
    only: bool,
    alias: Option<&str>,
) -> fmt::Result {
    f.write_str(if only { "ONLY " } else { "" })?;
    write_relation(f, name, qualified)?;
    match alias {
        Some(a) => write!(f, " AS {}", quote_ident(a)),
        None => Ok(()),
    }
}

/// ` (a, b)`, or nothing for no column aliases.
fn write_column_aliases(f: &mut fmt::Formatter<'_>, cols: &[String]) -> fmt::Result {
    if cols.is_empty() {
        return Ok(());
    }
    let cols: Vec<String> = cols.iter().map(|c| quote_ident(c)).collect();
    write!(f, " ({})", cols.join(", "))
}

/// The column definition list a call returning `record` takes, after its
/// alias: `AS [alias](name type, …)`.
fn write_column_defs(
    f: &mut fmt::Formatter<'_>,
    alias: Option<&str>,
    defs: &[(String, super::CastTarget)],
) -> fmt::Result {
    if defs.is_empty() {
        return Ok(());
    }
    let defs: Vec<String> = defs
        .iter()
        .map(|(n, t)| format!("{} {t}", quote_ident(n)))
        .collect();
    if alias.is_none() {
        f.write_str(" AS")?;
    }
    write!(f, " ({})", defs.join(", "))
}
