//! The number pictures `to_char` refuses.

use alloc::string::String;

use super::super::EvalError;

/// v7.38 (read01, T23) — the numeric `EEEE` scientific marker has two PG
/// placement rules, both rejected at parse time (before any output):
///   * combining `EEEE` with a sign/fill/scale/roman flag
///     (`FM`,`S`,`MI`,`PL`,`SG`,`PR`,`RN`,`V`,`B`) → "incompatible with
///     other formats";
///   * any further *format token* after `EEEE` (a digit `9`/`0`, a
///     decimal/group `.`/`,`/`D`/`G`, a currency `L`, a scale `V`, a sign
///     flag, or a second `EEEE`) → "EEEE must be the last pattern used".
/// Plain literals after it — spaces, `$`, or `"…"`-quoted text — are fine.
/// Quoted spans and `\`-escaped characters are literals, so we scan a
/// de-quoted copy of the mask; the incompatible check wins when a flag
/// precedes `EEEE` and a token also follows it (PG's left-to-right pass).
pub(super) fn check_eeee_format(fmt: &str) -> Result<(), EvalError> {
    // Build the significant (non-literal) characters, uppercased, dropping
    // `"…"` quoted spans and `\`-escaped characters the way PG's lexer does.
    let mut sig = String::with_capacity(fmt.len());
    let mut chars = fmt.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '"' => {
                for q in chars.by_ref() {
                    if q == '"' {
                        break;
                    }
                }
            }
            _ => sig.push(c.to_ascii_uppercase()),
        }
    }
    let Some(epos) = sig.find("EEEE") else {
        return Ok(());
    };
    let before = &sig[..epos];
    if ["FM", "MI", "PL", "SG", "PR", "RN"]
        .iter()
        .any(|f| before.contains(f))
        || before.contains(['S', 'V', 'B'])
    {
        return Err(picture_error(
            "42601",
            "\"EEEE\" is incompatible with other formats",
            Some("\"EEEE\" may only be used together with digit and decimal point patterns"),
        ));
    }
    let after = &sig[epos + 4..];
    if after.contains([
        '9', '0', '.', ',', 'D', 'G', 'L', 'V', 'S', 'M', 'I', 'P', 'R', 'N', 'B', 'F', 'H', 'E',
    ]) {
        return Err(picture_error(
            "42601",
            "\"EEEE\" must be the last pattern used",
            None,
        ));
    }
    Ok(())
}

/// A number picture PostgreSQL refuses, under its own SQLSTATE: 42601 for
/// a malformed picture, 22P02 for an ordinal with no digit before it.
pub(super) fn picture_error(
    sqlstate: &'static str,
    message: &str,
    detail: Option<&str>,
) -> EvalError {
    // A logged PL/pgSQL block or stored handler can depend on the original error.
    if crate::replay_mode::older_release() || crate::replay_mode::stored() {
        return EvalError::TypeMismatch {
            detail: detail.map_or_else(
                || String::from(message),
                |d| alloc::format!("{message}: {d}"),
            ),
        };
    }
    EvalError::Raised {
        sqlstate: sqlstate.into(),
        message: detail.map_or_else(
            || String::from(message),
            |d| alloc::format!("{message}\nDETAIL:  {d}."),
        ),
    }
}
