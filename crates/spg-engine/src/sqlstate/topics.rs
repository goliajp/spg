//! The SQLSTATEs of a few families of errors, as PostgreSQL 18.6 gives them.

/// The window-clause errors: 42P20, but 42704 for a missing window name.
pub(super) fn window_sqlstate(msg: &str) -> Option<&'static str> {
    if msg.contains("window functions are not allowed in ")
        || msg.contains("frame start cannot be ")
        || msg.contains("frame end cannot be ")
        || msg.contains("frame starting from ")
        || msg.contains("cannot override PARTITION BY clause of window ")
        || msg.contains("cannot override ORDER BY clause of window ")
        || msg.contains("because it has a frame clause")
        || msg.contains("RANGE with offset PRECEDING/FOLLOWING ")
        || (msg.contains("window \"") && msg.contains("\" is already defined"))
    {
        return Some("42P20");
    }
    if msg.contains("window \"") && msg.contains("\" does not exist") {
        return Some("42704");
    }
    // a windowed call's modifiers, and OVER on an ordered-set aggregate: 0A000
    if msg.contains("is not implemented for window functions")
        || msg.contains("set-returning functions are not allowed in ")
        || msg.contains("OVER is not supported for ordered-set aggregate")
        || msg.contains("cannot move an owned sequence into another schema")
    {
        return Some("0A000");
    }
    None
}

/// The SQLSTATE PostgreSQL 18.6 gives each COPY refusal, as measured: the
/// codes follow no one rule (FORCE_QUOTE on COPY FROM 0A000, FORCE_NULL on
/// COPY TO 22023).
pub(super) fn copy_sqlstate(msg: &str) -> Option<&'static str> {
    if msg.contains("missing data for column")
        || msg.contains("extra data after last expected column")
        || msg.contains("in header line")
    {
        return Some("22P04");
    }
    if msg.contains("rows due to data type incompatibility") {
        return Some("22P02");
    }
    if msg.contains("not referenced by COPY") {
        return Some("42P10");
    }
    if msg.contains("cannot be used with COPY TO")
        || msg.contains("requires ON_ERROR to be set to IGNORE")
        || (msg.contains("REJECT_LIMIT (") && msg.contains("must be greater than zero"))
        || (msg.contains("COPY ON_ERROR \"") && msg.contains("not recognized"))
        || (msg.contains("COPY LOG_VERBOSITY \"") && msg.contains("not recognized"))
        || (msg.contains("COPY format \"") && msg.contains("not recognized"))
    {
        return Some("22023");
    }
    if msg.contains("cannot be used with COPY FROM")
        || msg.contains("with HEADER in COPY TO")
        || msg.contains("COPY format \"binary\" is not supported")
    {
        return Some("0A000");
    }
    None
}

/// 9.2.0 — schemas and who may give or change one; locking clauses.
pub(super) fn object_sqlstate(msg: &str) -> Option<&'static str> {
    // ALTER ROLE … RENAME TO, and the bootstrap superuser losing SUPERUSER
    if msg.contains("user cannot be renamed") || msg.contains("bootstrap superuser must have") {
        return Some("0A000");
    }
    if msg.contains("\" appears twice in ") && msg.ends_with(" constraint") {
        return Some("42701");
    }
    if msg.contains("role name \"") && msg.contains("\" is reserved") {
        return Some("42939");
    }
    if msg.contains("prepared statement \"") && msg.ends_with("\" already exists") {
        return Some("42P05");
    }
    if msg.contains("prepared statement \"") && msg.ends_with("\" does not exist") {
        return Some("26000");
    }
    // CREATE ROLE, and a rename onto a role that is there
    if msg.contains("role \"") && msg.contains("\" already exists") {
        return Some("42710");
    }
    if msg.contains("cannot be applied to the nullable side of an outer join")
        || (msg.contains("FOR ") && msg.contains(" is not allowed with "))
    {
        return Some("0A000");
    }
    if msg.contains(" is not a sequence")
        || msg.ends_with(" is not a domain")
        || msg.ends_with(" is not composite")
    {
        return Some("42809");
    }
    // a table's structure refuses the drop: invalid table definition
    if msg.contains("because it is part of the partition key of relation")
        || msg.contains("cannot drop inherited column")
        || msg.contains("cannot drop column from only the partitioned table")
    {
        return Some("42P16");
    }
    // a child changing alone what it has from a parent, or ONLY where its children must too
    const HIERARCHY: [&str; 6] = [
        "must be added to child tables too",
        "must be renamed in child tables too",
        "must be changed in child tables too",
        "cannot rename inherited column",
        "cannot alter inherited column",
        "cannot drop inherited constraint",
    ];
    // reg* input: a malformed signature, and a collation that is not there
    if msg.ends_with("expected a left parenthesis") || msg.ends_with("expected a right parenthesis")
    {
        return Some("22P02");
    }
    if msg.contains("\" for encoding \"UTF8\" does not exist") {
        return Some("42704");
    }
    if HIERARCHY.iter().any(|m| msg.contains(m)) {
        return Some("42P16");
    }
    // a table that cannot take a parent, a column a value, a void RETURN
    const ADOPTION: [&str; 7] = [
        "RETURN cannot have a parameter in function ",
        " expression is of type ",
        "child table is missing column",
        "child table is missing constraint",
        "\" has different type for column \"",
        "\" has different definition for check constraint",
        "must be marked NOT NULL",
    ];
    if msg.contains("\" has a type conflict") || ADOPTION.iter().any(|m| msg.contains(m)) {
        return Some("42804");
    }
    // `trigger "tr" for table "t" does not exist`: the object, not its table
    let bare = super::strip_error_class(msg);
    let on_table = ["trigger \"", "rule \"", "policy \""]
        .iter()
        .any(|k| bare.starts_with(k));
    if on_table && msg.contains("\" for ") && msg.ends_with("\" does not exist") {
        return Some("42704");
    }
    const COLLATION_42P17: [&str; 4] = [
        "parameter \"lc_collate\" must be specified",
        "parameter \"lc_ctype\" must be specified",
        "parameter \"locale\" must be specified",
        "unrecognized collation provider: ",
    ];
    if COLLATION_42P17.iter().any(|m| bare.starts_with(m))
        || bare == "collation \"default\" cannot be copied"
        || bare.contains("WHEN condition cannot reference")
    {
        return Some("42P17");
    }
    if bare.starts_with("collation \"") && msg.contains(" already exists") {
        return Some("42710");
    }
    if bare.starts_with("collation attribute \"")
        || bare.starts_with("conflicting or redundant options")
    {
        return Some("42601");
    }
    if bare.starts_with("could not create locale \"") || bare.starts_with("invalid locale name ") {
        return Some("22023");
    }
    if bare.starts_with("nondeterministic collations not supported") {
        return Some("0A000");
    }
    if bare.starts_with("collation \"") && msg.contains("has no actual version") {
        return Some("XX000");
    }
    // encoding conversions, access methods, statistics objects and their encodings
    if bare.starts_with("conversion \"")
        || bare.starts_with("default conversion for ")
        || bare.starts_with("access method \"")
        || bare.starts_with("statistics object \"")
    {
        if msg.contains(" already exists") {
            return Some("42710");
        }
        if msg.ends_with("\" does not exist") {
            return Some("42704");
        }
    }
    if (bare.starts_with("source encoding \"") || bare.starts_with("destination encoding \""))
        && msg.ends_with("\" does not exist")
    {
        return Some("42704");
    }
    if bare.starts_with("cast from type ") {
        return Some(if msg.ends_with(" already exists") {
            "42710"
        } else {
            "42704"
        });
    }
    if bare.starts_with("encoding conversion to or from ")
        || bare.starts_with("infinite recursion detected in rules")
        || bare.starts_with("source and target data types are not physically")
    {
        return Some("42P17");
    }
    if bare.starts_with("expected source encoding ")
        || bare.starts_with("expected destination encoding ")
        || bare.starts_with("unexpected encoding ID ")
    {
        return Some("XX000");
    }
    // aggregates and the functions they are made of
    if bare.starts_with("aggregate stype must be specified")
        || bare.starts_with("aggregate sfunc must be specified")
        || bare.starts_with("must not omit initial value when transition function is strict")
        || bare.starts_with("input parameters after one with a default value")
    {
        return Some("42P13");
    }
    if bare.starts_with("return type of transition function ") {
        return Some("42804");
    }
    if bare.starts_with("cannot change routine kind") || msg.contains("\" is an aggregate function")
    {
        return Some("42809");
    }
    if bare.starts_with("function ")
        && (msg.contains(" already exists with same argument types")
            || msg.contains(") already exists in schema \""))
    {
        return Some("42723");
    }
    if bare.starts_with("aggregate ") && msg.contains(" does not exist") {
        return Some("42883");
    }
    // text search configurations
    if bare.starts_with("text search configuration \"") && msg.contains(" already exists") {
        return Some("42710");
    }
    if bare.starts_with("text search configuration parameter \"")
        || bare == "cannot specify both PARSER and COPY options"
    {
        return Some("42601");
    }
    if bare == "text search parser is required" {
        return Some("42P17");
    }
    if bare.starts_with("token type \"") && msg.ends_with("\" does not exist") {
        return Some("22023");
    }
    if bare.starts_with("WITH CHECK OPTION is supported only on automatically updatable") {
        return Some("0A000");
    }
    if bare.starts_with("unrecognized parameter \"")
        || bare.starts_with("invalid value for boolean option \"")
        || bare.starts_with("invalid value for enum option \"")
    {
        return Some("22023");
    }
    if (bare.starts_with("mapping for token type \"") || bare.starts_with("text search parser \""))
        && msg.contains("\" does not exist")
    {
        return Some("42704");
    }
    // extended statistics objects
    match bare.as_str() {
        "duplicate column name in statistics definition" => return Some("42701"),
        "extended statistics require at least 2 columns" => return Some("42P17"),
        "cannot have more than 8 columns in statistics" => return Some("54011"),
        _ => {}
    }
    if bare.starts_with("unrecognized statistics kind \"") {
        return Some("42601");
    }
    if bare.starts_with("cannot define statistics for relation \"") {
        return Some("42809");
    }
    if bare.starts_with("statistics target ") && msg.ends_with(" is too low") {
        return Some("22023");
    }
    if msg.contains("clause not found in FROM clause") {
        return Some("42P01");
    }
    if (msg.contains("schema \"") && msg.ends_with("does not exist"))
        || msg.contains("no schema has been selected to create in")
    {
        return Some("3F000");
    }
    if msg.contains("schema \"") && msg.ends_with("already exists") {
        return Some("42P06");
    }
    if msg.contains("unacceptable schema name") {
        return Some("42939");
    }
    if msg.contains("invalid privilege type ")
        || msg.contains("cannot use IN SCHEMA clause")
        || msg.contains("cannot set privileges of array types")
    {
        return Some("0LP01");
    }
    if msg.contains("must be owner of schema")
        || msg.contains("must be able to SET ROLE")
        || msg.contains("permission denied for database")
        || msg.contains("permission denied for type ")
    {
        return Some("42501");
    }
    None
}
