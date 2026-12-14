//! MySQL's regexp functions ignore case by Unicode case folding, as MySQL
//! 9.7.4 answers: `ǅ` matches `ǆ`, `ς` matches `Σ`, and `ß` matches `SS`
//! in either direction.

use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, exec_ok, query_rows, spawn};

#[test]
fn mysql_regexp_folds_case_beyond_ascii() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "regexp_case_fold");
    for (sql, want) in [
        (
            "SELECT regexp_like('Straße','STRASSE'), regexp_like('STRASSE','straße')",
            &["1", "1"][..],
        ),
        (
            "SELECT regexp_like('ǅ','ǆ'), regexp_like('ǆ','ǅ'), regexp_like('Ǆ','ǅ')",
            &["1", "1", "1"],
        ),
        (
            "SELECT regexp_like('Σ','ς'), regexp_like('ſ','S'), regexp_like('É','é')",
            &["1", "1", "1"],
        ),
        (
            "SELECT regexp_like('ß','^ss$'), regexp_like('ß','^s$'), regexp_like('SS','^[ß]$')",
            &["1", "0", "0"],
        ),
        (
            "SELECT regexp_like('ssss','^ß+$'), regexp_like('ﬃ','ffi'), regexp_like('ı','I')",
            &["1", "1", "0"],
        ),
        (
            "SELECT regexp_instr('xxStraße','strasse'), regexp_substr('aSSb','ß'), regexp_replace('Straße','SS','_')",
            &["3", "SS", "Stra_e"],
        ),
        (
            "SELECT regexp_like('ǅǆ','^(ǆ)\\\\1$'), regexp_like('Straße','STRASSE','c')",
            &["1", "0"],
        ),
        (
            "SELECT 'Straße' REGEXP 'STRASSE', 'ǅ' RLIKE 'ǆ'",
            &["1", "1"],
        ),
        (
            "SELECT regexp_like('K','[a-z]'), regexp_like('ſ','^[a-z]$'), regexp_like('Ω','[ω]'), regexp_like('ΣΑΣ','^[α-ω]+$')",
            &["1", "1", "1", "1"],
        ),
        (
            "SELECT regexp_instr('中文ABC','[一-龥]+'), regexp_like('ABC','[一-龥]')",
            &["1", "0"],
        ),
    ] {
        let want: Vec<Option<String>> = want.iter().map(|v| Some((*v).to_string())).collect();
        assert_eq!(query_rows(&mut s, sql), [want], "{sql}");
    }
}

/// A stored generated column folds case as the query does.
#[test]
fn mysql_regexp_folds_case_in_a_stored_generated_column() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "regexp_case_fold_generated");
    exec_ok(
        &mut s,
        "CREATE TABLE g (id int, s varchar(20), g int AS (s REGEXP 'strasse') STORED)",
    );
    exec_ok(&mut s, "INSERT INTO g (id, s) VALUES (1, 'Straße')");
    let row = |v: &str| {
        vec![vec![
            Some("1".to_string()),
            Some(v.to_string()),
            Some("1".to_string()),
        ]]
    };
    assert_eq!(query_rows(&mut s, "SELECT id, s, g FROM g"), row("Straße"));
    exec_ok(&mut s, "UPDATE g SET s = 'STRASSE' WHERE id = 1");
    assert_eq!(query_rows(&mut s, "SELECT id, s, g FROM g"), row("STRASSE"));
}
