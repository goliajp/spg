//! 9.2.0 — the `FM`, `TM` and `FX` template modifiers, and keywords spelled in the cases
//! PostgreSQL knows, in `to_date`, `to_timestamp` and `to_char`. Expected values are what
//! PostgreSQL 18.6 answered for the same statements.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

const CASES: &[(&str, &str)] = &[
    // a prefix reads no input and modifies the field after it
    ("to_date('2024 BC', 'YYYY FMBC')", "2024-01-01 BC"),
    ("to_date('2024 BC', 'YYYY fmBC')", "2024-01-01 BC"),
    ("to_date('2024 BC', 'YYYY FXBC')", "2024-01-01 BC"),
    ("to_date('2024-3-5', 'YYYY-FMMM-FMDD')", "2024-03-05"),
    ("to_date('2024 060', 'YYYY FMDDD')", "2024-02-29"),
    ("to_date('2024 5', 'YYYY tmDD')", "2024-01-05"),
    ("to_date('2024 5', 'YYYY FXFMDD')", "2024-01-05"),
    // one prefix only: the second `FM` is text, which takes an input character
    ("to_date('2024 5', 'YYYY FMFMDD')", "2024-01-01"),
    // the reading stops where the input does
    ("to_date('2024-03', 'FXYYYY-MM-DD')", "2024-03-01"),
    // an era or a meridiem spelled in mixed case is text
    ("to_date('2024 BC', 'YYYY Bc')", "2024-01-01"),
    ("to_date('2024 x BC', 'YYYY Bc BC')", "2024-01-01 BC"),
    ("to_date('2024 BC', 'YYYY B.c.')", "2024-01-01"),
    ("to_date('2024 b.c.', 'YYYY B.C.')", "2024-01-01 BC"),
    (
        "extract(hour from to_timestamp('2024 PM 3', 'YYYY Pm HH') at time zone 'UTC')",
        "3",
    ),
    (
        "extract(hour from to_timestamp('2024 3 p.m.', 'YYYY HH P.M.') at time zone 'UTC')",
        "15",
    ),
    (
        "to_char(date '2024-03-05', 'FMDD FMMM fmDD fmMM FXDD fxMM')",
        "5 3 5 3 05 03",
    ),
    ("to_char(date '2024-03-05', 'FMFMDD')", "FM05"),
    ("to_char(date '2024-03-05', 'FMxDD')", "x05"),
    ("to_char(date '2024-03-05', 'FX')", ""),
    (
        "to_char(date '2024-03-05', 'FMTMMonth|TMFMMonth|FMFXDD|FXFMDD|TMDD|tmDD|FMTMDD')",
        "T03onth|F03onth|05|5|05|05|TM05",
    ),
    (
        "to_char(date '2024-03-05', 'FMMonth|Month|fmMonth|FMDay|fmday|')",
        "March|March    |March|Tuesday|tuesday|",
    ),
    (
        "to_char(date '2024-03-05', 'Yyyy yYYY yyyy YyYy Mm mM Dd dD Hh24 hh24')",
        "4024 4024 2024 4444 Mm mM 33 33 Hh24 00",
    ),
    ("to_char(date '0044-03-15 BC', 'YYYY Bc')", "0044 Bc"),
    (
        "to_char(date '2024-03-15', 'YYYY bc BC b.c. B.C. ad AD a.d. A.D. Ad aD')",
        "2024 ad AD a.d. A.D. ad AD a.d. A.D. A6 a6",
    ),
];

#[test]
fn template_modifiers_and_keyword_cases_read_as_postgresql_does() {
    let mut e = Engine::new();
    let got: Vec<(&str, String)> = CASES
        .iter()
        .map(|(expr, _)| (*expr, run(&mut e, &format!("SELECT {expr}"))))
        .collect();
    let want: Vec<(&str, String)> = CASES.iter().map(|(x, v)| (*x, v.to_string())).collect();
    assert_eq!(got, want);
}

/// A statement a release before 9.2.0 logged reads `FM` in a jsonpath `.datetime()` template as
/// text, so `YYYY` before it reads every digit and `MM` then meets `M0`.
#[test]
fn an_older_release_log_reads_a_jsonpath_prefix_as_text() {
    let mut e = Engine::new();
    let sql = r#"SELECT jsonb_path_query('"202403FM03"', '$.datetime("YYYYFMMM")')"#;
    e.replay_as_older_release(true);
    let older = spg_engine::replaying_committed(|| run(&mut e, sql));
    e.replay_as_older_release(false);
    assert_eq!(
        older,
        "ERROR:  22007: invalid value \"M0\" for \"MM\"\nDETAIL:  Value must be an integer."
    );
}

/// A template field's refusal is 22007; an integer's input error quoting the same words is
/// still 22P02.
#[test]
fn template_field_refusals_keep_apart_from_input_syntax() {
    let mut e = Engine::new();
    let got: Vec<String> = [
        "SELECT to_date('2024-ab', 'YYYY-MM')",
        "SELECT to_date('20241x', 'YYYYMMDD')",
        "SELECT 'x characters, but only y'::int",
        "SELECT 'invalid value \"a\" DETAIL: Value must be an integer.'::int",
    ]
    .iter()
    .map(|sql| match e.execute(sql) {
        Ok(_) => String::from("ok"),
        Err(err) => spg_engine::sqlstate::error_to_wire(&err).0.to_string(),
    })
    .collect();
    assert_eq!(got, ["22007", "22007", "22P02", "22P02"]);
}

/// Every template field refusal starts `invalid value "`, an era marker or zone abbreviation
/// the field does not know included; an integer's input error quoting a refusal's words is
/// 22P02. The codes are what PostgreSQL 18.6 answered.
#[test]
fn a_refusal_is_told_by_how_it_starts_not_by_its_words() {
    let mut e = Engine::new();
    let got: Vec<(&str, String)> = [
        "SELECT to_date('2024 XX', 'YYYY BC')",
        "SELECT to_timestamp('2024-01-01 XYZ', 'YYYY-MM-DD TZ')",
        "SELECT 'did not match any of the allowed values for this field'::int",
        "SELECT 'invalid value \"a\" for \"MM\"'::int",
    ]
    .iter()
    .map(|sql| match e.execute(sql) {
        Ok(_) => (*sql, String::from("ok")),
        Err(err) => (
            *sql,
            spg_engine::sqlstate::error_to_wire(&err).0.to_string(),
        ),
    })
    .collect();
    let codes: Vec<&str> = got.iter().map(|(_, c)| c.as_str()).collect();
    assert_eq!(codes, ["22007", "22007", "22P02", "22P02"], "{got:?}");
}
