//! PostgreSQL's character encodings by number, and the names it accepts
//! for them: any case, with anything but letters and digits ignored, and
//! a few aliases (`unicode`, `iso88591`, `win`, …).

use alloc::string::String;

/// `(number, name)`, as PostgreSQL 18.6 numbers them.
pub(crate) const ENCODINGS: &[(i32, &str)] = &[
    (0, "SQL_ASCII"),
    (1, "EUC_JP"),
    (2, "EUC_CN"),
    (3, "EUC_KR"),
    (4, "EUC_TW"),
    (5, "EUC_JIS_2004"),
    (6, "UTF8"),
    (7, "MULE_INTERNAL"),
    (8, "LATIN1"),
    (9, "LATIN2"),
    (10, "LATIN3"),
    (11, "LATIN4"),
    (12, "LATIN5"),
    (13, "LATIN6"),
    (14, "LATIN7"),
    (15, "LATIN8"),
    (16, "LATIN9"),
    (17, "LATIN10"),
    (18, "WIN1256"),
    (19, "WIN1258"),
    (20, "WIN866"),
    (21, "WIN874"),
    (22, "KOI8R"),
    (23, "WIN1251"),
    (24, "WIN1252"),
    (25, "ISO_8859_5"),
    (26, "ISO_8859_6"),
    (27, "ISO_8859_7"),
    (28, "ISO_8859_8"),
    (29, "WIN1250"),
    (30, "WIN1253"),
    (31, "WIN1254"),
    (32, "WIN1255"),
    (33, "WIN1257"),
    (34, "KOI8U"),
    (35, "SJIS"),
    (36, "BIG5"),
    (37, "GBK"),
    (38, "UHC"),
    (39, "GB18030"),
    (40, "JOHAB"),
    (41, "SHIFT_JIS_2004"),
];

/// Other names for an encoding, already folded.
const ALIASES: &[(&str, i32)] = &[
    ("unicode", 6),
    ("iso88591", 8),
    ("iso88592", 9),
    ("iso88593", 10),
    ("iso88594", 11),
    ("iso88599", 12),
    ("iso885910", 13),
    ("iso885913", 14),
    ("iso885914", 15),
    ("iso885915", 16),
    ("iso885916", 17),
    ("abc", 19),
    ("tcvn", 19),
    ("tcvn5712", 19),
    ("vscii", 19),
    ("alt", 20),
    ("koi8", 22),
    ("win", 23),
    ("mskanji", 35),
    ("shiftjis", 35),
    ("win932", 35),
    ("windows932", 35),
    ("win950", 36),
    ("windows950", 36),
    ("win936", 37),
    ("windows936", 37),
    ("win949", 38),
    ("windows949", 38),
];

fn fold(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// The encoding `name` spells, as PostgreSQL reads an encoding name.
pub(crate) fn encoding_id(name: &str) -> Option<i32> {
    let folded = fold(name);
    ENCODINGS
        .iter()
        .find(|(_, n)| fold(n) == folded)
        .map(|(id, _)| *id)
        .or_else(|| {
            ALIASES
                .iter()
                .find(|(a, _)| *a == folded)
                .map(|(_, id)| *id)
        })
}

pub(crate) fn encoding_name(id: i64) -> Option<&'static str> {
    ENCODINGS
        .iter()
        .find(|(n, _)| i64::from(*n) == id)
        .map(|(_, name)| *name)
}
