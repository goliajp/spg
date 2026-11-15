//! Keyword spellings and the escape-sequence state shared by quoted
//! strings, quoted variables and unquoted names.

use alloc::string::String;

use super::{JpError, err};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kw {
    Is,
    To,
    Abs,
    Lax,
    Date,
    Flag,
    Last,
    Null,
    Size,
    Time,
    True,
    Type,
    With,
    False,
    Floor,
    Bigint,
    Double,
    Exists,
    Number,
    Starts,
    Strict,
    String,
    Boolean,
    Ceiling,
    Decimal,
    Integer,
    TimeTz,
    Unknown,
    Datetime,
    Keyvalue,
    Timestamp,
    LikeRegex,
    TimestampTz,
}

// (spelling, keyword, must be written in lower case)
pub(super) const KEYWORDS: &[(&str, Kw, bool)] = &[
    ("is", Kw::Is, false),
    ("to", Kw::To, false),
    ("abs", Kw::Abs, false),
    ("lax", Kw::Lax, false),
    ("date", Kw::Date, false),
    ("flag", Kw::Flag, false),
    ("last", Kw::Last, false),
    ("null", Kw::Null, true),
    ("size", Kw::Size, false),
    ("time", Kw::Time, false),
    ("true", Kw::True, true),
    ("type", Kw::Type, false),
    ("with", Kw::With, false),
    ("false", Kw::False, true),
    ("floor", Kw::Floor, false),
    ("bigint", Kw::Bigint, false),
    ("double", Kw::Double, false),
    ("exists", Kw::Exists, false),
    ("number", Kw::Number, false),
    ("starts", Kw::Starts, false),
    ("strict", Kw::Strict, false),
    ("string", Kw::String, false),
    ("boolean", Kw::Boolean, false),
    ("ceiling", Kw::Ceiling, false),
    ("decimal", Kw::Decimal, false),
    ("integer", Kw::Integer, false),
    ("time_tz", Kw::TimeTz, false),
    ("unknown", Kw::Unknown, false),
    ("datetime", Kw::Datetime, false),
    ("keyvalue", Kw::Keyvalue, false),
    ("timestamp", Kw::Timestamp, false),
    ("like_regex", Kw::LikeRegex, false),
    ("timestamp_tz", Kw::TimestampTz, false),
];

/// surrogate-pair bookkeeping across consecutive `\u` escapes
#[derive(Default)]
pub(super) struct Escapes {
    high: Option<u32>,
}

impl Escapes {
    pub(super) fn flush(&mut self) -> Result<(), JpError> {
        if self.high.take().is_some() {
            return Err(surrogate(
                "Unicode low surrogate must follow a high surrogate.",
            ));
        }
        Ok(())
    }

    pub(super) fn code_point(&mut self, code: u32, out: &mut String) -> Result<(), JpError> {
        if (0xD800..=0xDBFF).contains(&code) {
            if self.high.is_some() {
                return Err(surrogate(
                    "Unicode high surrogate must not follow a high surrogate.",
                ));
            }
            self.high = Some(code);
            return Ok(());
        }
        let code = if (0xDC00..=0xDFFF).contains(&code) {
            let Some(high) = self.high.take() else {
                return Err(surrogate(
                    "Unicode low surrogate must follow a high surrogate.",
                ));
            };
            0x10000 + ((high - 0xD800) << 10) + (code - 0xDC00)
        } else {
            self.flush()?;
            code
        };
        if code == 0 {
            return Err(err(
                "22P05",
                "unsupported Unicode escape sequence DETAIL: \\u0000 cannot be converted to text.",
            ));
        }
        let Some(ch) = char::from_u32(code) else {
            return Err(err("42601", "invalid Unicode code point"));
        };
        out.push(ch);
        Ok(())
    }
}

fn surrogate(detail: &str) -> JpError {
    err(
        "22P02",
        alloc::format!("invalid input syntax for type jsonpath DETAIL: {detail}"),
    )
}
