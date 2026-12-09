//! 9.2.0 — `to_date` and `to_timestamp` refuse a field as PostgreSQL 18.6 does: a name that is
//! no month or meridiem is 22007 naming the input word and the field as written (SPG answered
//! 42883 `unrecognized month abbrev at position 5`), and a field followed by digits in the
//! template reads exactly its width, so `to_date('20241', 'YYYYMMDD')` is refused where SPG
//! answered 2024-01-01. Expected values are what PostgreSQL 18.6 answered.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

const NO_MATCH: &str =
    "DETAIL:  The given value did not match any of the allowed values for this field.";
const HINT: &str =
    "HINT:  If your source string is not fixed-width, try using the \"FM\" modifier.";

#[test]
fn a_template_field_is_refused_in_postgresql_words() {
    let short = |key: &str, width: u8, remain: u8| {
        format!(
            "ERROR:  22007: source string too short for \"{key}\" formatting field\nDETAIL:  Field requires {width} characters, but only {remain} remain.\n{HINT}"
        )
    };
    let word = |w: &str, key: &str| {
        format!("ERROR:  22007: invalid value \"{w}\" for \"{key}\"\n{NO_MATCH}")
    };
    let cases: Vec<(&str, String)> = vec![
        ("to_date('2024 FOO', 'YYYY MON')", word("FOO", "MON")),
        ("to_date('2024 FOOBAR', 'YYYY MON')", word("FOOBAR", "MON")),
        (
            "to_date('2024 FOO BAR', 'YYYY MONTH')",
            word("FOO", "MONTH"),
        ),
        ("to_date('2024 Xan', 'YYYY Mon')", word("Xan", "Mon")),
        ("to_date('2024 FOO', 'YYYY mon')", word("FOO", "mon")),
        ("to_date('2024 Fé1', 'YYYY MON')", word("Fé1", "MON")),
        ("to_date('2024 ZZ', 'YYYY RM')", word("ZZ", "RM")),
        ("to_date('2024 FOO', 'YYYY AM')", word("FOO", "AM")),
        ("to_date('2024 Janu', 'YYYY Mon')", "2024-01-01".into()),
        ("to_date('2024 XIV', 'YYYY RM')", "2024-11-01".into()),
        ("to_date('20241', 'YYYYMMDD')", short("MM", 2, 1)),
        ("to_date('20240', 'YYYYMMDD')", short("MM", 2, 1)),
        ("to_date('2024 1', 'YYYYMMDD')", short("MM", 2, 1)),
        ("to_date('2024-0', 'YYYY-MMDD')", short("MM", 2, 1)),
        ("to_date('2', 'YYYYMM')", short("YYYY", 4, 1)),
        ("to_date('2024011', 'YYYYMMDDHH24')", short("DD", 2, 1)),
        (
            "to_timestamp('2024010', 'YYYYMMDDHH24')::text",
            short("DD", 2, 1),
        ),
        (
            "to_date('20241a01', 'YYYYMMDD')",
            format!(
                "ERROR:  22007: invalid value \"1a\" for \"MM\"\nDETAIL:  Field requires 2 characters, but only 1 could be parsed.\n{HINT}"
            ),
        ),
        (
            "to_date('2024a101', 'YYYYMMDD')",
            "ERROR:  22007: invalid value \"a1\" for \"MM\"\nDETAIL:  Value must be an integer."
                .into(),
        ),
        // the last field, one before a separator, or one marked FM reads what is there
        ("to_date('2024011', 'YYYYMMDD')", "2024-01-01".into()),
        ("to_date('202401 1', 'YYYYMMDD')", "2024-01-01".into()),
        ("to_date('20241', 'YYYYFMMMDD')", "2024-01-01".into()),
        ("to_date('2024', 'YYYYMMDD')", "2024-01-01".into()),
        ("to_date('24', 'YYYY')", "0024-01-01".into()),
        ("to_date('20240101', 'YYYYMMDD')", "2024-01-01".into()),
    ];
    let mut e = Engine::new();
    let got: Vec<(&str, String)> = cases
        .iter()
        .map(|(q, _)| (*q, run(&mut e, &format!("SELECT {q}"))))
        .collect();
    assert_eq!(got, cases);
}

/// A field read at its width is read as C's `strtol` reads those characters: a sign may lead
/// the digits and counts toward the width (SPG refused `+1` as no integer).
#[test]
fn a_fixed_width_field_takes_a_sign() {
    let integer = |w: &str, key: &str| {
        format!(
            "ERROR:  22007: invalid value \"{w}\" for \"{key}\"\nDETAIL:  Value must be an integer."
        )
    };
    let out_of_range =
        |input: &str| format!("ERROR:  22008: date/time field value out of range: \"{input}\"");
    let cases: Vec<(&str, String)> = vec![
        ("to_date('2024+101', 'YYYYMMDD')", "2024-01-01".into()),
        ("to_date('2024 +101', 'YYYYMMDD')", "2024-01-01".into()),
        ("to_date('202401+1', 'YYYYMMDDHH24')", "2024-01-01".into()),
        ("to_date('+0240101', 'YYYYMMDD')", "0024-01-01".into()),
        (
            "to_timestamp('20240101+910', 'YYYYMMDDHH24MI')::text",
            "2024-01-01 09:10:00+00".into(),
        ),
        ("to_date('2024-101', 'YYYYMMDD')", out_of_range("2024-101")),
        ("to_date('+2024101', 'YYYYMMDD')", out_of_range("+2024101")),
        (
            "to_timestamp('20240101-110', 'YYYYMMDDHH24MI')::text",
            out_of_range("20240101-110"),
        ),
        ("to_date('2024+ 101', 'YYYYMMDD')", integer("+ ", "MM")),
        ("to_date('2024+a01', 'YYYYMMDD')", integer("+a", "MM")),
        ("to_date('2024-a01', 'YYYYMMDD')", integer("-a", "MM")),
        (
            "to_date('20240+11', 'YYYYMMDD')",
            format!(
                "ERROR:  22007: invalid value \"0+\" for \"MM\"\nDETAIL:  Field requires 2 characters, but only 1 could be parsed.\n{HINT}"
            ),
        ),
    ];
    let mut e = Engine::new();
    let got: Vec<(&str, String)> = cases
        .iter()
        .map(|(q, _)| (*q, run(&mut e, &format!("SELECT {q}"))))
        .collect();
    assert_eq!(got, cases);
}
