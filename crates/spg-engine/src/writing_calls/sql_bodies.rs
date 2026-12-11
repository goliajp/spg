//! A LANGUAGE sql function whose body writes, PostgreSQL 18.6 runs as it
//! runs any: each statement in turn, the value the last one answers, its
//! first row (`insert into log values (x) returning x`). It runs here as
//! the PL/pgSQL body it amounts to, which the path for a writing body
//! called from a statement already runs before the statement.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Statement;
use spg_storage::FunctionDef;

/// The variable the last statement's value is read into: its first row,
/// as a SQL function takes it, where a PL/pgSQL write's INTO wants one.
pub(crate) const RESULT: &str = "spg_sql_function_result";

/// `def` as a PL/pgSQL function, when it is a scalar SQL function whose
/// body writes a table or a large object.
pub(crate) fn as_plpgsql(def: &FunctionDef) -> Option<FunctionDef> {
    as_plpgsql_reading(def, crate::fn_body::reading::Path::NONE)
}

/// [`as_plpgsql`], the body's type names read on `path`, so the PL/pgSQL text keeps a shadowed name qualified.
pub(crate) fn as_plpgsql_reading(
    def: &FunctionDef,
    path: crate::fn_body::reading::Path<'_>,
) -> Option<FunctionDef> {
    if !def.language.eq_ignore_ascii_case("sql") {
        return None;
    }
    let returns = def.returns.trim();
    let lower = returns.to_ascii_lowercase();
    if lower.starts_with("setof") || lower.starts_with("table") || lower == "record" {
        return None;
    }
    let types = crate::fn_body::reading::body_types(def, path);
    let stmts = spg_sql::parser::parse_stored_statements_reading(&def.body, &types).ok()?;
    let dml = |s: &Statement| {
        matches!(
            s,
            Statement::Insert(_)
                | Statement::Update(_)
                | Statement::Delete(_)
                | Statement::Merge(_)
        )
    };
    let changes = |b: &str| super::large_objects::names_writing(b) || super::names_set_config(b);
    if !stmts.iter().any(dml) && !changes(&def.body) {
        return None;
    }
    let (last, rest) = stmts.split_last()?;
    let mut lines: Vec<String> = rest.iter().map(|s| alloc::format!("{s};")).collect();
    let void = lower == "void";
    let returning = match last {
        Statement::Insert(i) => i.returning.is_some(),
        Statement::Update(u) => u.returning.is_some(),
        Statement::Delete(d) => d.returning.is_some(),
        Statement::Merge(m) => m.returning.is_some(),
        Statement::Select(_) => true,
        _ => false,
    };
    if void || !returning {
        lines.push(alloc::format!("{last};"));
    } else {
        lines.push(alloc::format!("{last} INTO {RESULT};"));
        lines.push(alloc::format!("RETURN {RESULT};"));
    }
    let declare = if void || !returning {
        String::new()
    } else {
        alloc::format!("DECLARE {RESULT} {returns}; ")
    };
    let mut out = def.clone();
    out.language = String::from("plpgsql");
    out.body = alloc::format!("{declare}BEGIN {} END", lines.join(" "));
    Some(out)
}

/// `def` as a PL/pgSQL function, when it is a set-returning SQL function
/// whose body writes: each statement in turn, the last one's rows its set.
pub(crate) fn as_plpgsql_setof(def: &FunctionDef) -> Option<FunctionDef> {
    as_plpgsql_setof_reading(def, crate::fn_body::reading::Path::NONE)
}

/// [`as_plpgsql_setof`], read as [`as_plpgsql_reading`] reads.
pub(crate) fn as_plpgsql_setof_reading(
    def: &FunctionDef,
    path: crate::fn_body::reading::Path<'_>,
) -> Option<FunctionDef> {
    let lower = def.returns.trim().to_ascii_lowercase();
    if !def.language.eq_ignore_ascii_case("sql")
        || !(lower.starts_with("setof") || lower.starts_with("table"))
    {
        return None;
    }
    let types = crate::fn_body::reading::body_types(def, path);
    let stmts = spg_sql::parser::parse_stored_statements_reading(&def.body, &types).ok()?;
    let dml = |s: &Statement| {
        matches!(
            s,
            Statement::Insert(_)
                | Statement::Update(_)
                | Statement::Delete(_)
                | Statement::Merge(_)
        )
    };
    if !stmts.iter().any(dml) {
        return None;
    }
    let (last, rest) = stmts.split_last()?;
    let mut lines: Vec<String> = rest.iter().map(|s| alloc::format!("{s};")).collect();
    lines.push(alloc::format!("RETURN QUERY {last};"));
    let mut out = def.clone();
    out.language = String::from("plpgsql");
    out.body = alloc::format!("BEGIN {} END", lines.join(" "));
    Some(out)
}
