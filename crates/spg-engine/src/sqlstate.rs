//! The SQLSTATE and message of an [`EngineError`], for the wire and PL/pgSQL's `EXCEPTION WHEN`.

extern crate alloc;

use alloc::string::{String, ToString};

use crate::EngineError;

/// The internal class prefixes `Display for EngineError` (and `EvalError`) add, longest first.
fn strip_error_class(msg: &str) -> String {
    const CLASSES: &[&str] = &[
        "eval: type mismatch: ",
        "eval: ",
        "unsupported: ",
        // "parse: lex: …" strips in one pass, so the longest comes first
        "parse: lex: ",
        "lex: ",
        "parse: ",
        "storage: ",
    ];
    for c in CLASSES {
        if let Some(rest) = msg.strip_prefix(c) {
            return rest.to_string();
        }
    }
    msg.to_string()
}

mod assigned;
mod notices;

mod topics;
mod undefined_column;

pub use notices::notice_sqlstate;
use topics::{copy_sqlstate, object_sqlstate, window_sqlstate};

/// A relation key in the message shows as its name was written.
pub fn error_to_wire(e: &EngineError) -> (alloc::borrow::Cow<'static, str>, String) {
    let (code, msg) = classify(e);
    (code, crate::error_fields::shown_keys(msg))
}

fn classify(e: &EngineError) -> (alloc::borrow::Cow<'static, str>, String) {
    // a positioned error is classified by what it wraps
    if let EngineError::At { inner, .. }
    | EngineError::Located { inner, .. }
    | EngineError::OnTable { inner, .. } = e
    {
        return classify(inner);
    }
    if let EngineError::Eval(crate::eval::EvalError::InContext { inner, context }) = e {
        let (code, msg) = classify(&EngineError::Eval((**inner).clone()));
        return (code, alloc::format!("{msg}\nCONTEXT:  {context}"));
    }
    // the inner error decides the code: a DETAIL's words could match another
    if let EngineError::Hinted { hint, inner } = e {
        let (code, msg) = classify(inner);
        return (code, alloc::format!("{msg}\n{hint}"));
    }
    if let EngineError::Raised { sqlstate, message }
    | EngineError::Eval(crate::eval::EvalError::Raised { sqlstate, message }) = e
    {
        return (sqlstate.clone(), message.clone());
    }
    if let EngineError::Eval(crate::eval::EvalError::StackDepthExceeded) = e {
        return (alloc::borrow::Cow::Borrowed("54001"), e.to_string());
    }
    // a wait for the host, which no EXCEPTION clause catches
    if let EngineError::Eval(crate::eval::EvalError::LockWouldBlock) = e {
        return (
            alloc::borrow::Cow::Borrowed(crate::triggers::INTERNAL_WAIT_SQLSTATE),
            e.to_string(),
        );
    }
    if let EngineError::Cancelled = e {
        return (
            alloc::borrow::Cow::Borrowed("57014"),
            "canceling statement due to statement timeout".to_string(),
        );
    }
    // "commands ignored until end of block" is 25P02
    if let EngineError::InFailedTransaction = e {
        return (alloc::borrow::Cow::Borrowed("25P02"), e.to_string());
    }
    // a single-row subquery that returned many rows is 21000
    if let EngineError::CardinalityViolation = e {
        return (alloc::borrow::Cow::Borrowed("21000"), e.to_string());
    }
    // a write-write conflict at a RR/SER commit is 40001, which clients retry
    if let EngineError::SerializationFailure(_) = e {
        return (alloc::borrow::Cow::Borrowed("40001"), e.to_string());
    }
    // a `lock_timeout` wait is 55P03 like NOWAIT; a deadlock is 40P01
    if let EngineError::LockDeadlock = e {
        return (alloc::borrow::Cow::Borrowed("40P01"), e.to_string());
    }
    // NOWAIT on a row or table another holds is 55P03, which clients retry on
    {
        let msg = e.to_string();
        if msg.contains("canceling statement due to lock timeout")
            || msg.contains("could not obtain lock on row in relation")
            || msg.contains("could not obtain lock on relation")
        {
            return (alloc::borrow::Cow::Borrowed("55P03"), msg);
        }
        // COPY's refusals, ahead of Parse→42601, and a vector input's refusals
        if let Some(code) = copy_sqlstate(&msg).or_else(|| crate::eval::vector_text::sqlstate(&msg))
        {
            return (alloc::borrow::Cow::Borrowed(code), msg);
        }
    }
    {
        let msg = e.to_string();
        // PG's 42P10 INVALID_COLUMN_REFERENCE, raised here as `Unsupported`
        if msg.contains("is not in select list")
            || msg.contains("columns available but")
            || msg.contains("must appear in select list")
            || msg.contains("must match initial ORDER BY expressions")
            || msg.contains("must not contain variables")
        {
            return (alloc::borrow::Cow::Borrowed("42P10"), msg);
        }
        if msg.contains("cannot affect row a second time") {
            return (alloc::borrow::Cow::Borrowed("21000"), msg);
        }
        // a qualifier no FROM item answers, or that two do
        if msg.contains("missing FROM-clause entry for table")
            || msg.contains("invalid reference to FROM-clause entry")
        {
            return (
                alloc::borrow::Cow::Borrowed("42P01"),
                strip_error_class(&msg),
            );
        }
        if msg.contains("table reference \"") && msg.contains("\" is ambiguous") {
            return (alloc::borrow::Cow::Borrowed("42P09"), msg);
        }
        // the grouping errors; parser-raised, so ahead of Parse→42601
        if msg.contains("must appear in the GROUP BY clause")
            || msg.contains("from outer query")
            || msg.contains("arguments to GROUPING must be grouping expressions")
            || msg.contains("aggregate functions are not allowed in ") && !msg.contains("recursive")
        {
            return (alloc::borrow::Cow::Borrowed("42803"), msg);
        }
        if msg.contains("interval field value out of range") {
            return (alloc::borrow::Cow::Borrowed("22015"), msg);
        }
        if msg.contains("invalid input syntax for type interval") {
            return (alloc::borrow::Cow::Borrowed("22007"), msg);
        }
        if msg.contains("in a recursive query is not implemented") || assigned::unsupported(&msg) {
            return (alloc::borrow::Cow::Borrowed("0A000"), msg);
        }
        if msg.contains("recursive query's recursive term")
            || msg.contains("recursive reference to query")
            || msg.contains("does not have the form non-recursive-term")
        {
            return (alloc::borrow::Cow::Borrowed("42P19"), msg);
        }
        // a cast target or argument naming no type is 42704 UNDEFINED_OBJECT
        if msg.contains("does not exist") && strip_error_class(&msg).starts_with("type ") {
            return (alloc::borrow::Cow::Borrowed("42704"), msg);
        }
        // setval outside the range is 22003; CREATE SEQUENCE's refusals 22023
        if msg.contains("is out of bounds for sequence") {
            return (alloc::borrow::Cow::Borrowed("22003"), msg);
        }
        if msg.contains("cannot be less than MINVALUE")
            || msg.contains("cannot be greater than MAXVALUE")
            || msg.contains("INCREMENT must not be zero")
            || msg.contains("invalid INTERVAL type modifier")
            || msg.contains(") precision must not be negative")
        {
            return (alloc::borrow::Cow::Borrowed("22023"), msg);
        }
        if msg.contains("ON CONFLICT DO UPDATE requires inference specification")
            || msg.contains("query must have the same number of columns")
        {
            return (alloc::borrow::Cow::Borrowed("42601"), msg);
        }
        // LIMIT / OFFSET errors come from the parser: ahead of Parse→42601
        if msg.contains("LIMIT must not be negative") {
            return (alloc::borrow::Cow::Borrowed("2201W"), msg);
        }
        if msg.contains("OFFSET must not be negative") {
            return (alloc::borrow::Cow::Borrowed("2201X"), msg);
        }
        if msg.contains("invalid input syntax for type bigint") {
            return (alloc::borrow::Cow::Borrowed("22P02"), msg);
        }
        if (msg.contains(" types ") && msg.contains(" cannot be matched"))
            || msg.contains(" could not convert type ")
            || msg.contains("cannot be cast automatically to type ")
            || msg.contains(" must be type bigint, not type ")
        {
            return (alloc::borrow::Cow::Borrowed("42804"), msg);
        }
    }
    // window-clause errors keep their class before the short-circuits below
    if let Some(code) = window_sqlstate(&e.to_string()) {
        return (alloc::borrow::Cow::Borrowed(code), e.to_string());
    }
    // a parse failure is 42601; its position rides the separate `P` field
    if let EngineError::Parse(_) = e {
        let msg = e.to_string();
        // a role name the grammar reserves is refused while parsing
        let code =
            if msg.contains("\" is reserved") || msg.contains("cannot be used as a role name") {
                "42939"
            } else if msg.contains("collation mismatch between explicit collations") {
                "42P21"
            } else if msg.contains("invalid byte sequence for encoding") {
                "22021"
            } else if msg.ends_with("sequence type must be smallint, integer, or bigint")
                || (msg.contains("length for type ") && msg.ends_with(" must be at least 1"))
            {
                "22023"
            } else if msg.contains("\" is declared CONSTANT") {
                "22005"
            } else if msg.contains("invalid input syntax for type integer: ") {
                "22P02"
            } else if msg.contains("since it's declared NOT NULL") {
                "22004"
            } else if msg.contains("cannot have a parameter in function")
                || msg.ends_with("operator expression for DEFAULT")
                || msg.ends_with("must be of type cursor or refcursor")
                || msg.contains("RETURN NEXT in a non-SETOF function")
            {
                "42804"
            } else if msg.ends_with("materialized views cannot be unlogged")
                || msg.ends_with("FETCH statement cannot return multiple rows")
                || msg.ends_with("partitioned tables cannot be unlogged")
            {
                "0A000"
            } else if msg.contains("relation \"") && msg.ends_with("\" does not exist") {
                "42P01"
            } else if (msg.contains("type \"") && msg.ends_with("\" does not exist"))
                || (msg.contains("collation \"")
                    && msg.ends_with("\" for encoding \"UTF8\" does not exist"))
            {
                "42704"
            } else if msg.ends_with(" for hash partition provided more than once") {
                "42710"
            } else if msg.contains("multiple primary keys for table") {
                "42P16"
            } else {
                "42601"
            };
        return (alloc::borrow::Cow::Borrowed(code), msg);
    }
    let msg = e.to_string();
    // constraint violations are class 23; DDL merely naming a kind is not
    let code = if msg.contains("cannot drop the currently open database")
        || msg.contains("current user cannot be dropped")
        || msg.contains("session user cannot be dropped")
        || msg.contains("\" is being accessed by other users")
    {
        "55006" // OBJECT_IN_USE, measured on PG 18.4
    } else if msg.contains("sequence must be in same schema as table it is linked to")
        || msg.contains("ON CONFLICT does not support deferrable")
        || msg.contains("\" is not assigned yet")
    {
        "55000"
    } else if msg.contains("tablespace location must be an absolute path") {
        "42P17"
    } else if msg.contains("current database cannot be renamed") {
        "0A000"
    } else if msg.contains("database \"") && msg.ends_with("\" already exists") {
        "42P04"
    } else if msg.contains("cannot use special role specifier in") {
        "22023"
    } else if msg.contains("database \"") && msg.ends_with("does not exist") {
        "3D000" // INVALID_CATALOG_NAME, not an unknown table's 42P01
    } else if msg.contains("database with OID ") {
        "42704"
    } else if let Some(code) = object_sqlstate(&msg) {
        code
    } else if msg.contains("in a read-only transaction") {
        // a statement or nextval() in a read-only transaction, as PG words both
        "25006"
    } else if msg.contains("must be called before any query")
            // the read-write half of the same rule (25001)
            || msg.contains("must be set before any query")
            // the subtransaction refusals, each in PG's words, all 25001
            || msg.contains("subtransaction")
            || msg.contains("cannot set transaction read-write mode")
            // PreventInTransactionBlock: VACUUM, ALTER SYSTEM, CREATE DATABASE …
            || msg.contains("cannot run inside a transaction block") || msg.contains("cannot be executed from a function")
    {
        "25001"
    // LOCK TABLE and DECLARE CURSOR outside a transaction block
    } else if msg.contains("can only be used in transaction blocks") {
        "25P01"
    // CHAR(n)/VARCHAR(n) overflow
    } else if msg.contains("value too long for type") {
        "22001"
    // a datetime field or a date the calendar cannot hold; malformed text is 22007
    } else if msg.contains("date/time field value out of range")
        || msg.contains("timestamp out of range")
        || msg.contains("interval out of range")
        || msg.contains("date out of range: \"")
        || msg.contains("date out of range for timestamp")
        || msg.contains("date field value out of range: ")
    {
        "22008"
    } else if msg.contains("unsupported Unicode escape sequence") {
        "22P05"
    } else if msg.contains("invalid input syntax for type date")
        || msg.contains("invalid input syntax for type time")
        || msg.contains("invalid input syntax for type interval")
    {
        "22007"
    } else if msg.contains("invalid input syntax for type")
        || msg.contains("invalid input value for enum ")
        || msg.contains("invalid Roman numeral")
        || msg.contains("invalid cidr value")
        || msg.contains("malformed array literal")
        || msg.contains("malformed record literal")
    {
        "22P02"
    // inverse-trig domain violations (asind(2)) are out of range
    } else if msg.contains("input is out of range")
            || msg.contains("integer out of range")
            || msg.contains("int out of range")
            || msg.contains("value overflows numeric format")
            || msg.contains("OID out of range")
            || msg.contains("\" is out of range for type ")
            || msg.contains("is not between 0 and 1")
            || msg.contains("numeric field overflow")
            // MySQL's unsigned range check (MariaDB 1690 / 22003)
            || msg.contains("BIGINT UNSIGNED value is out of range")
            || msg.contains("value out of range: ")
    {
        "22003"
    // MySQL's "omitted column has no default" (1364 / HY000), MySQL-only
    } else if msg.contains("doesn't have a default value") {
        "HY000"
    // v7.39 (read01 int.c) — PG's 22012 DIVISION_BY_ZERO.
    } else if msg.contains("division by zero") {
        "22012"
    // range construction rejections are PG's 22000
    } else if msg.contains("range lower bound must be less than or equal")
        || (msg.contains("expected ") && msg.contains(" dimensions, not "))
        || msg.contains("result of range difference would not be contiguous")
        || msg.contains("result of range union would not be contiguous")
    {
        "22000"
    } else if msg.contains("range literal: ") || msg.contains("is not a valid binary digit") {
        "22P02"
    } else if msg.contains("bit strings of different sizes") || msg.contains("match type bit(") {
        "22026"
    } else if msg.contains("negative substring length not allowed") {
        "22011"
    // v7.39 (read01 varlena.c) — byte/bit index out of range.
    } else if msg.contains("out of valid range, 0..") {
        "22003"
    } else if msg.contains("invalid regular expression") {
        "2201B"
    // v7.39 (read01 regproc.c) — name-resolution errors.
    } else if msg.contains("more than one function named")
        || msg.contains("more than one operator named")
    {
        "42725"
    } else if (msg.contains("type \"") && msg.contains("\" does not exist"))
            || msg.contains("text search configuration \"")
            || msg.contains("text search dictionary \"")
            // a missing index (DROP INDEX, pg_get_indexdef on a bad name)
            || (msg.contains("index \"") && msg.contains("\" does not exist"))
            // so is an operator class CREATE INDEX names and pg_opclass lacks
            || msg.contains("operator class \"")
            // and a GUC name nothing recognises: `SHOW spam_x` is 42704 on PG 18.6
            || msg.contains("unrecognized configuration parameter \"")
            // 8.0.3 — `DROP EXTENSION nosuch`, measured 42704 on 18.6.
            || (strip_error_class(&msg).starts_with("extension \"")
                && msg.ends_with("\" does not exist"))
    {
        "42704"
    // a parameter this session may not change now
    } else if strip_error_class(&msg).starts_with("parameter \"")
        && (msg.contains("\" cannot be changed")
            || msg.ends_with("cannot be set after connection start"))
    {
        "55P02"
    } else if msg.contains("\" specified more than once") {
        "42701"
    } else if (msg.contains("function \"") && msg.contains("\" does not exist"))
            || msg.contains("operator does not exist:")
            || msg.contains("could not identify an ")
            // a named argument no parameter takes: no candidate matches
            || msg.contains("does not support named arguments")
            || msg.contains("has no argument named")
    {
        "42883"
    // a COLLATE on a type that cannot carry one is 42804
    } else if msg.contains("collations are not supported by type") {
        "42804"
    } else if msg.contains("Cannot create a primary key or unique constraint using such an index")
        || (msg.contains("constraint \"") && msg.ends_with("\" is not deferrable"))
    {
        "42809"
    } else if msg.contains("multiple primary keys for table")
            // a pseudo-typed column, a temporary relation in a named schema
            || msg.contains("has pseudo-type")
            || msg.contains("cannot create temporary relation in non-temporary schema")
    {
        "42P16"
    } else if let Some(code) = assigned::sqlstate(&msg) {
        code
    // a duplicate column on ADD COLUMN is 42701, a missing column 42703
    } else if msg.contains("column \"") && msg.contains("already exists") {
        "42701"
    } else if let Some(code) = undefined_column::column_code(&msg) {
        code
    // constraint errors before the table patterns their `for table "t"` would
    // match; a duplicate key names a constraint too, so it is keyed on the table
    } else if ["constraint \"", "trigger \"", "rule \"", "policy \""]
        .iter()
        .any(|w| msg.contains(w))
        && (msg.contains("\" for relation \"") || msg.contains("\" for table \""))
        && msg.contains("already exists")
    {
        "42710"
    } else if msg.contains("constraint \"") && msg.contains("does not exist") {
        "42704"
    } else if msg.contains("type \"") && msg.contains("already exists") {
        "42710"
    // 8.0.3 — `CREATE EXTENSION` of an installed one, 42710 on 18.6.
    } else if strip_error_class(&msg).starts_with("extension \"")
        && msg.ends_with("\" already exists")
    {
        "42710"
    // v7.39 (read01 round 49) — ALTER TYPE ADD VALUE / RENAME VALUE.
    } else if msg.contains("enum label \"") && msg.contains("already exists") {
        "42710"
    // jsonpath strict-mode refusals: 2203A a missing key, 22033 a bad subscript, 22039 a non-array
    } else if msg.contains("JSON object does not contain key")
        || msg.contains("jsonpath member accessor can only be applied")
    {
        "2203A"
    } else if msg.contains("jsonpath array subscript is out of bounds") {
        "22033"
    } else if msg.contains("jsonpath wildcard array accessor can only be applied")
        || msg.contains("jsonpath array accessor can only be applied")
    {
        "22039"
    } else if msg.contains("is not an existing enum label")
            // the jsonb modification family's refusals are 22023 too
            || msg.contains("cannot delete from scalar")
            || msg.contains("cannot delete path in scalar")
            || msg.contains("cannot set path in scalar")
            || msg.contains("cannot delete from object using integer index")
            || msg.contains("pg_lsn out of range")
    {
        "22023"
    // DROP IDENTITY on a plain column; a PL/pgSQL record's missing field
    } else if msg.contains("is not an identity column") || msg.contains("\" has no field \"") {
        "42703"
    // A duplicate relation (table / index / view / sequence) is 42P07.
    } else if msg.contains("relation \"") && msg.contains("already exists") {
        "42P07"
    // a missing table is 42P01, whether DROP TABLE's "table" or every other path's "relation"
    } else if (msg.contains("table \"")
            || msg.contains("relation \"")
            // v7.39 (read01 round 89) — a missing view is PG's 42P01 too.
            || msg.contains("view \"")
            // a missing sequence is 42P01 too (unclassified, it kept a `corrupt …` prefix)
            || msg.contains("sequence \""))
        && msg.contains("does not exist")
    {
        "42P01"
    } else if msg.contains("cannot take logarithm of") {
        "2201E"
    } else if msg.contains("zero raised to a negative power is undefined")
        || msg.contains("a negative number raised to a non-integer power")
        || msg.contains("cannot take square root of a negative number")
    {
        "2201F"
    } else if msg.contains("duplicate JSON object key value") {
        "22030"
    } else if msg.contains("LIKE pattern must not end with escape")
        || msg.contains("invalid escape string")
    {
        "22025"
    } else if msg.contains("null character not permitted")
        || msg.contains("requested character too large for encoding")
        || msg.contains("word is too long (")
        || msg.contains("array bound is out of integer range")
        || msg.contains("array upper bound is too large")
        || msg.contains("number of array dimensions exceeds the maximum")
    {
        "54000"
    } else if msg.contains("upper bound cannot be less than lower bound") {
        "2202E"
    // bad setting values and function options: 22023
    } else if msg.contains("invalid value for parameter")
            || msg.contains("is outside the valid range for parameter")
            || msg.contains("sample size must be between")
            || msg.contains("unrecognized headline parameter")
            || msg.contains("MinWords must be")
            || msg.contains("ShortWord must be")
            || msg.contains("MaxFragments must be")
            || msg.contains("step size cannot equal zero")
            || msg.contains("field position must not be zero")
            || msg.contains("start value cannot be")
            || msg.contains("stop value cannot be")
            || msg.contains("step size cannot be")
            || msg.contains("cannot get array length of")
            || msg.contains("cannot call json_object_keys")
            || msg.contains("cannot call jsonb_object_keys")
            || msg.contains("string is not a valid identifier")
            // v7.39 (read01 round 51) — has_table_privilege's privilege word.
            || msg.contains("unrecognized privilege type")
            // v7.39 (round 253) — an unknown EXTRACT/date_part field name.
            || (msg.contains("unit \"") && msg.contains("\" not recognized for type"))
    {
        "22023"
    // a malformed option list
    } else if msg.contains("invalid parameter list format")
        || msg.contains("of jsonpath input")
        || crate::eval::textsearch::vector_input::refused_text(&msg)
    {
        "42601"
    // 0A000 FEATURE_NOT_SUPPORTED
    } else if msg.contains("searching for elements in multidimensional arrays")
            || msg.contains("encoding conversion from UTF8 to ASCII")
            // v7.39 (read01 pseudotypes.c) — dummy pseudotype input funcs.
            || msg.contains("cannot accept a value of type")
            // a data-modifying CTE without RETURNING, referenced
            || msg.contains("does not have a RETURNING clause")
            // where a data-modifying WITH may not stand: PG's 0A000
            || msg.contains("must be at the top level")
            || msg.contains("must not contain data-modifying statements in WITH")
            || msg.contains("must not use data-modifying statements in WITH")
            || msg.contains("View columns that are not columns of their base relation")
            || msg.contains("could not implement window PARTITION BY")
            || msg.contains("requires CSV mode") // the COPY option refusals
            || msg.contains("must be a single one-byte character")
            || (msg.contains("unit \"") && msg.contains("\" not supported for type"))
            || msg.contains("input of anonymous composite types is not implemented")
            // a numeric NaN or infinity cast to an integer type
            || msg.contains("cannot convert NaN to ")
            || msg.contains("cannot convert infinity to ")
            || (msg.contains(" NaN ") && msg.ends_with(" pg_lsn"))
            || msg.contains("cross-database references are not implemented")
    {
        "0A000"
    } else if msg.contains("duplicate key value violates unique constraint")
            || (msg.contains("violation") && (msg.contains("UNIQUE") || msg.contains("PRIMARY KEY")))
            // v7.39 (read01 round 52) — CREATE UNIQUE INDEX over duplicate rows.
            || msg.contains("could not create unique index")
    {
        "23505"
    } else if msg.contains("violates exclusion constraint") {
        "23P01"
    // a CYCLE-less sequence past its bound
    } else if msg.contains("nextval: reached") {
        "2200H"
    } else if msg.contains("violates RESTRICT setting of foreign key constraint") {
        "23001"
    } else if msg.contains("violates foreign key constraint")
        || msg.contains("FOREIGN KEY violation")
    {
        "23503"
    } else if msg.contains("referencing and referenced columns for foreign key disagree") {
        "42830"
    } else if msg.contains("violates check option") {
        "44000"
    } else if msg.contains("violates check constraint")
            || msg.contains("CHECK constraint violation")
            || msg.contains("violates partition constraint")
            // the ALTER-time wording, over rows a CHECK or bound refuses
            || msg.contains("is violated by some row")
    {
        "23514"
    } else if msg.contains("violates not-null constraint")
            || msg.contains("NOT NULL column")
            // v7.39 (read01 round 49) — SET NOT NULL over existing NULLs.
            || msg.contains("contains null values")
    {
        "23502"
    // file access by OS message: ENOSPC 53100, ENOMEM 53200, EACCES 42501, ENOENT 58P01, or 58030
    } else if msg.contains("durability append failed") || msg.contains("could not write") {
        let lower = msg.to_ascii_lowercase();
        if lower.contains("no space left")
            || lower.contains("quota")
            || lower.contains("storage full")
            || lower.contains("below water-mark")
        {
            "53100"
        } else if lower.contains("out of memory") {
            "53200"
        } else if lower.contains("permission denied") {
            "42501"
        } else if lower.contains("no such file") {
            "58P01"
        } else {
            "58030"
        }
    // the privilege failures, 42501, and the unknown role, 42704
    } else if msg.contains("permission denied for table")
        || msg.contains("permission denied for sequence")
        || msg.contains("permission denied for schema")
        || msg.contains("permission denied for function")
        || msg.contains("permission denied for aggregate")
        || msg.contains("permission denied for view")
        || msg.contains("permission denied for parameter")
        || msg.contains("must be owner of ")
        || msg.contains("permission denied to ")
        || msg.contains("permission denied DETAIL: ")
    {
        "42501"
    } else if msg.contains("role \"") && msg.contains("does not exist") {
        "42704"
    // emptying a referenced table, a DEFAULT naming a column or a subquery, retyping a viewed column
    } else if msg.contains("cannot truncate a table referenced in a foreign key constraint")
        || (msg.contains("cannot use ") && msg.contains(" in DEFAULT expression"))
        || msg.contains("cannot alter type of a column used by a view or rule")
    {
        "0A000"
    } else if msg.contains("cannot be dropped because some objects depend on it")
            // a DROP refused for its dependents is 2BP01, which migration tools branch on
            || msg.contains("because other objects depend on")
            || msg.contains("required by the database system")
    {
        "2BP01"
    // an overloaded name with no signature to tell its functions apart
    } else if msg.contains("is not unique") {
        "42725"
    // …and a call / GRANT / DROP naming a function with no such signature is 42883
    } else if (msg.contains("function") || msg.contains("procedure"))
        && (msg.contains("does not exist") || msg.contains("could not find a "))
    {
        "42883"
    } else if crate::procedure::names_the_wrong_kind(&msg) {
        "42809"
    // a bare name more than one joined relation has: 42702, as on PG18
    } else if (msg.contains("column reference") || msg.contains("ORDER BY \""))
        && msg.contains("is ambiguous")
    {
        "42702"
    } else if msg.contains("does not allow null values") {
        "23502"
    // `argument of WHERE must be type boolean`: 42804, not the blanket 42883 below
    } else if let EngineError::Eval(crate::eval::EvalError::NotBoolean { .. }) = e {
        "42804"
    // a value of the wrong type reaching a call, operator or cast
    } else if matches!(
        e,
        EngineError::Eval(crate::eval::EvalError::TypeMismatch { .. })
    ) {
        if msg.contains("cannot cast jsonb") {
            "22023"
        } else if msg.contains("cannot cast") {
            "42846"
        } else {
            "42883"
        }
    } else {
        "42000"
    };
    // PG sends a bare message: the class prefix ("eval: …") goes, the SQLSTATE read before it
    let msg = strip_error_class(&msg);
    (alloc::borrow::Cow::Borrowed(code), msg)
}

/// A message split as the wire sends it: primary text, DETAIL, HINT (SQLERRM reads the first).
pub fn split_detail_and_hint(msg: &str) -> (&str, Option<&str>, Option<&str>) {
    let (msg, hint) = match msg.split_once("\nHINT:  ") {
        Some((m, h)) => (m, Some(h)),
        None => (msg, None),
    };
    // written either inline or on a line of its own, as psql prints it
    match msg
        .split_once("\nDETAIL:  ")
        .or_else(|| msg.split_once(" DETAIL: "))
    {
        Some((m, d)) => (m, Some(d), hint),
        None => (msg, None, hint),
    }
}

/// PG's 23505 / 23P01 text has no ` on table "t"`; the engine appends it to lift the table field.
pub fn without_table_suffix<'a>(sqlstate: &str, msg: &'a str) -> &'a str {
    match (sqlstate, msg.find(" on table \"")) {
        ("23505" | "23P01", Some(cut)) => &msg[..cut],
        _ => msg,
    }
}
