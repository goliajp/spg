//! `GRANT … ON ALL {TABLES | SEQUENCES | FUNCTIONS | PROCEDURES | ROUTINES}
//! IN SCHEMA a, b`.

use core::fmt;

/// Which objects of the named schemas an `ALL … IN SCHEMA` grant reaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllInSchemaKind {
    Tables,
    Sequences,
    Functions,
    Procedures,
    Routines,
}

impl AllInSchemaKind {
    #[must_use]
    pub fn from_word(word: &str) -> Option<Self> {
        Some(match word.to_ascii_lowercase().as_str() {
            "tables" => Self::Tables,
            "sequences" => Self::Sequences,
            "functions" => Self::Functions,
            "procedures" => Self::Procedures,
            "routines" => Self::Routines,
            _ => return None,
        })
    }
}

impl fmt::Display for AllInSchemaKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Tables => "TABLES",
            Self::Sequences => "SEQUENCES",
            Self::Functions => "FUNCTIONS",
            Self::Procedures => "PROCEDURES",
            Self::Routines => "ROUTINES",
        })
    }
}
