//! The command tag of a DDL statement: `<VERB> <OBJECT>`, the object
//! found past the verb's modifiers (`OR REPLACE`, `TEMP`, `UNIQUE`, …).

/// Objects spelled with more than one word, checked before single words
/// so `CREATE USER MAPPING` is not `CREATE ROLE`.
const PHRASES: &[&str] = &[
    "MATERIALIZED VIEW",
    "TEXT SEARCH CONFIGURATION",
    "TEXT SEARCH DICTIONARY",
    "TEXT SEARCH PARSER",
    "TEXT SEARCH TEMPLATE",
    "ACCESS METHOD",
    "FOREIGN DATA WRAPPER",
    "FOREIGN TABLE",
    "EVENT TRIGGER",
    "USER MAPPING",
    "OPERATOR CLASS",
    "OPERATOR FAMILY",
    "DEFAULT PRIVILEGES",
    "LARGE OBJECT",
];

const WORDS: &[&str] = &[
    "TABLE",
    "INDEX",
    "VIEW",
    "SEQUENCE",
    "SCHEMA",
    "TYPE",
    "EXTENSION",
    "DOMAIN",
    "TRIGGER",
    "FUNCTION",
    "PROCEDURE",
    "ROUTINE",
    "AGGREGATE",
    "DATABASE",
    "PUBLICATION",
    "SUBSCRIPTION",
    "POLICY",
    "ROLE",
    "RULE",
    "CAST",
    "SYSTEM",
    "COLLATION",
    "CONVERSION",
    "STATISTICS",
    "OPERATOR",
    "LANGUAGE",
    "TABLESPACE",
    "SERVER",
    "TRANSFORM",
    "OWNED",
];

/// Words between the verb and the object that are not the object.
const MODIFIERS: &[&str] = &[
    "unique",
    "or",
    "replace",
    "temp",
    "temporary",
    "unlogged",
    "global",
    "local",
    "recursive",
    "concurrently",
    // `CREATE CONSTRAINT TRIGGER` is tagged `CREATE TRIGGER`
    "constraint",
    "trusted",
    "procedural",
];

pub(super) fn ddl_object(sql: &str, verb: &str) -> String {
    let words: Vec<&str> = sql
        .split_ascii_whitespace()
        .skip(1)
        .skip_while(|w| MODIFIERS.iter().any(|m| w.eq_ignore_ascii_case(m)))
        .take(3)
        .collect();
    let starts = |phrase: &str| {
        let parts: Vec<&str> = phrase.split(' ').collect();
        words.len() >= parts.len()
            && parts
                .iter()
                .zip(&words)
                .all(|(p, w)| w.eq_ignore_ascii_case(p))
    };
    if starts("DEFAULT CONVERSION") {
        return format!("{verb} CONVERSION");
    }
    // a language with no HANDLER is made as the extension of that name
    let handler = sql
        .split_ascii_whitespace()
        .any(|w| w.eq_ignore_ascii_case("handler"));
    if verb == "CREATE" && starts("LANGUAGE") && !handler {
        return String::from("CREATE EXTENSION");
    }
    if let Some(p) = PHRASES.iter().find(|p| starts(p)) {
        return format!("{verb} {p}");
    }
    match words.first() {
        Some(w) if w.eq_ignore_ascii_case("user") || w.eq_ignore_ascii_case("group") => {
            format!("{verb} ROLE")
        }
        Some(w) => match WORDS.iter().find(|o| w.eq_ignore_ascii_case(o)) {
            Some(o) => format!("{verb} {o}"),
            None => verb.to_string(),
        },
        None => verb.to_string(),
    }
}

#[cfg(test)]
mod tests {
    /// Tags PostgreSQL 18.6 answered for these statements.
    #[test]
    fn tags_name_the_object() {
        for (sql, verb, tag) in [
            (
                "CREATE RULE r AS ON INSERT TO t DO NOTHING",
                "CREATE",
                "CREATE RULE",
            ),
            (
                "CREATE OR REPLACE RULE r AS ON INSERT TO t DO NOTHING",
                "CREATE",
                "CREATE RULE",
            ),
            ("DROP RULE r ON t", "DROP", "DROP RULE"),
            (
                "CREATE DEFAULT CONVERSION c FOR 'LATIN1' TO 'UTF8' FROM iso8859_1_to_utf8",
                "CREATE",
                "CREATE CONVERSION",
            ),
            (
                "CREATE AGGREGATE ag (int) (SFUNC = int4pl, STYPE = int)",
                "CREATE",
                "CREATE AGGREGATE",
            ),
            (
                "CREATE CAST (text AS int) WITH INOUT",
                "CREATE",
                "CREATE CAST",
            ),
            (
                "CREATE COLLATION c1 (provider = icu, locale = 'und')",
                "CREATE",
                "CREATE COLLATION",
            ),
            (
                "ALTER STATISTICS st RENAME TO st2",
                "ALTER",
                "ALTER STATISTICS",
            ),
            (
                "CREATE TEXT SEARCH CONFIGURATION tsc (COPY = simple)",
                "CREATE",
                "CREATE TEXT SEARCH CONFIGURATION",
            ),
            (
                "DROP TEXT SEARCH DICTIONARY d1",
                "DROP",
                "DROP TEXT SEARCH DICTIONARY",
            ),
            (
                "CREATE OPERATOR === (LEFTARG = int)",
                "CREATE",
                "CREATE OPERATOR",
            ),
            (
                "DROP OPERATOR CLASS oc USING btree",
                "DROP",
                "DROP OPERATOR CLASS",
            ),
            (
                "CREATE ACCESS METHOD am TYPE TABLE HANDLER h",
                "CREATE",
                "CREATE ACCESS METHOD",
            ),
            (
                "CREATE CONVERSION cv FOR 'UTF8' TO 'LATIN1' FROM f",
                "CREATE",
                "CREATE CONVERSION",
            ),
            ("DROP OWNED BY rr", "DROP", "DROP OWNED"),
            ("CREATE USER uu", "CREATE", "CREATE ROLE"),
            (
                "ALTER DEFAULT PRIVILEGES GRANT SELECT ON TABLES TO PUBLIC",
                "ALTER",
                "ALTER DEFAULT PRIVILEGES",
            ),
            ("CREATE UNIQUE INDEX i ON t (a)", "CREATE", "CREATE INDEX"),
            (
                "CREATE OR REPLACE TEMP VIEW v AS SELECT 1",
                "CREATE",
                "CREATE VIEW",
            ),
        ] {
            assert_eq!(super::ddl_object(sql, verb), tag, "{sql}");
        }
    }
}
