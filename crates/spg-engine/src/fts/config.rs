//! Text search configurations and dictionaries: which dictionaries a
//! token of each type is offered to, and what a dictionary makes of it.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use super::{TokenType, is_english_stopword, tokenize_typed};

/// A Snowball stemmer's language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Lang {
    English,
    Spanish,
    French,
    German,
}

impl Lang {
    pub const fn name(self) -> &'static str {
        match self {
            Self::English => "english",
            Self::Spanish => "spanish",
            Self::French => "french",
            Self::German => "german",
        }
    }

    /// By its name, as a dictionary's LANGUAGE or STOPWORDS names it.
    pub fn from_name(name: &str) -> Option<Self> {
        [Self::English, Self::French, Self::German, Self::Spanish]
            .into_iter()
            .find(|l| l.name().eq_ignore_ascii_case(name.trim()))
    }

    fn is_stopword(self, w: &str) -> bool {
        use crate::fts_stop::{DE_STOP, ES_STOP, FR_STOP, is_stop};
        match self {
            Self::English => is_english_stopword(w),
            Self::Spanish => is_stop(ES_STOP, w),
            Self::French => is_stop(FR_STOP, w),
            Self::German => is_stop(DE_STOP, w),
        }
    }

    /// A word over 1000 bytes is no word in any language and is kept whole.
    fn stem(self, w: &str) -> String {
        if w.len() > 1000 {
            return String::from(w);
        }
        match self {
            Self::English => crate::fts_en::stem_en(w),
            Self::Spanish => crate::fts_es::stem_es(w),
            Self::French => crate::fts_fr::stem_fr(w),
            Self::German => crate::fts_de::stem_de(w),
        }
    }
}

/// What a dictionary makes of a word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lexized {
    Lexeme(String),
    /// Recognised, and yields nothing; it still takes a position.
    Stop,
    /// Not recognised: the next dictionary in the chain is asked.
    Unknown,
}

/// A dictionary SPG performs. A built-in one recognises every token it is
/// offered; one `CREATE TEXT SEARCH DICTIONARY` made on the `simple`
/// template with `ACCEPT = false` recognises only its stopwords.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TsDict {
    Simple,
    Stem(Lang),
    /// One made here, by its oid: `stem` for the `snowball` template,
    /// none for `simple`.
    Made {
        oid: u32,
        stem: Option<Lang>,
        stop: Option<Lang>,
        accept: bool,
    },
}

impl TsDict {
    /// PostgreSQL's oid and name for each, in `pg_ts_dict` order.
    pub const ALL: [(i64, Self, &'static str); 5] = [
        (3765, Self::Simple, "simple"),
        (13247, Self::Stem(Lang::English), "english_stem"),
        (13253, Self::Stem(Lang::French), "french_stem"),
        (13255, Self::Stem(Lang::German), "german_stem"),
        (13283, Self::Stem(Lang::Spanish), "spanish_stem"),
    ];

    /// By its name, bare or in `pg_catalog`, as an identifier folds.
    pub fn from_name(name: &str) -> Option<Self> {
        let (schema, bare) = split_name(name)?;
        if schema.as_deref().is_some_and(|s| s != "pg_catalog") {
            return None;
        }
        Self::ALL.iter().find(|d| d.2 == bare).map(|d| d.1)
    }

    pub fn name(self) -> String {
        match self {
            Self::Made { oid, .. } => super::names::dictionary_name(oid).unwrap_or_default(),
            _ => Self::ALL
                .iter()
                .find(|d| d.1 == self)
                .map_or_else(String::new, |d| String::from(d.2)),
        }
    }

    pub fn oid(self) -> i64 {
        match self {
            Self::Made { oid, .. } => i64::from(oid),
            _ => Self::ALL.iter().find(|d| d.1 == self).map_or(0, |d| d.0),
        }
    }

    /// What this dictionary makes of a lowercased word.
    pub fn lexize(self, w: &str) -> Lexized {
        match self {
            Self::Stem(lang) if lang.is_stopword(w) => Lexized::Stop,
            Self::Made {
                stop: Some(lang), ..
            } if lang.is_stopword(w) => Lexized::Stop,
            Self::Made {
                stem: None,
                accept: false,
                ..
            } => Lexized::Unknown,
            _ => Lexized::Lexeme(self.stem(w)),
        }
    }

    /// `w` stemmed, stopword or not.
    pub fn stem(self, w: &str) -> String {
        match self {
            Self::Simple | Self::Made { stem: None, .. } => String::from(w),
            Self::Stem(lang)
            | Self::Made {
                stem: Some(lang), ..
            } => lang.stem(w),
        }
    }
}

/// The mapping of a configuration `CREATE TEXT SEARCH CONFIGURATION`
/// made: each token type's dictionaries, indexed by the type's id.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TsMap {
    chains: Vec<Vec<TsDict>>,
}

impl TsMap {
    pub fn new(entries: impl IntoIterator<Item = (TokenType, Vec<TsDict>)>) -> Self {
        let mut chains = alloc::vec![Vec::new(); TokenType::ALL.len() + 1];
        for (ty, dicts) in entries {
            chains[ty as usize] = dicts;
        }
        Self { chains }
    }

    fn chain(&self, ty: TokenType) -> &[TsDict] {
        self.chains.get(ty as usize).map_or(&[], Vec::as_slice)
    }
}

/// A text search configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TsConfig {
    Simple,
    English,
    Spanish,
    French,
    German,
    /// One `CREATE TEXT SEARCH CONFIGURATION` made.
    Mapped(Arc<TsMap>),
}

impl TsConfig {
    /// PostgreSQL's oid and name for each built-in one SPG performs.
    pub const BUILTIN: [(i64, &'static str, Lang); 4] = [
        (13248, "english", Lang::English),
        (13254, "french", Lang::French),
        (13256, "german", Lang::German),
        (13284, "spanish", Lang::Spanish),
    ];
    pub const SIMPLE_OID: i64 = 3748;

    /// A built-in configuration by its bare name.
    pub fn builtin(bare: &str) -> Option<Self> {
        Some(match bare {
            "simple" => Self::Simple,
            "english" => Self::English,
            "spanish" => Self::Spanish,
            "french" => Self::French,
            "german" => Self::German,
            _ => return None,
        })
    }

    fn lang(&self) -> Option<Lang> {
        match self {
            Self::English => Some(Lang::English),
            Self::Spanish => Some(Lang::Spanish),
            Self::French => Some(Lang::French),
            Self::German => Some(Lang::German),
            Self::Simple | Self::Mapped(_) => None,
        }
    }

    /// The dictionaries a token of type `ty` is offered to, in order.
    pub fn chain(&self, ty: TokenType) -> Vec<TsDict> {
        match self {
            Self::Mapped(map) => map.chain(ty).to_vec(),
            _ => ty.builtin_dictionary(self.lang()).into_iter().collect(),
        }
    }

    /// The dictionary that decides a token of type `ty` first in line, or
    /// `None` when the type is mapped to none and the token yields nothing.
    pub fn dictionary(&self, ty: TokenType) -> Option<TsDict> {
        self.chain(ty).first().copied()
    }

    /// A lowercased word of type `ty` through its chain: the first
    /// dictionary that recognises it decides, and the one asked last is
    /// named; `None` when the type is mapped to no dictionary.
    pub fn lexize_token(&self, ty: TokenType, w: &str) -> Option<(TsDict, Lexized)> {
        let chain = self.chain(ty);
        let mut last = None;
        for dict in chain {
            let r = dict.lexize(w);
            if r != Lexized::Unknown {
                return Some((dict, r));
            }
            last = Some((dict, r));
        }
        last
    }

    /// A lowercased query word through its token type's chain: `None` for a
    /// stopword or a word no dictionary recognises. A word of a type mapped
    /// to nothing is kept.
    pub fn lexize_word(&self, w: &str) -> Option<String> {
        let ty = tokenize_typed(w)
            .first()
            .map_or(TokenType::AsciiWord, |t| t.ty);
        match self.lexize_token(ty, w) {
            Some((_, Lexized::Lexeme(l))) => Some(l),
            Some(_) => None,
            None => Some(String::from(w)),
        }
    }
}

/// `name` as PostgreSQL reads a possibly qualified name: `(schema, bare)`,
/// each unquoted part folded; `None` for more than two parts.
pub(crate) fn split_name(name: &str) -> Option<(Option<String>, String)> {
    let mut parts: Vec<String> = Vec::new();
    let mut cur = String::new();
    let (mut quoted, mut chars) = (false, name.trim().chars().peekable());
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                cur.push('"');
            }
            '"' => quoted = !quoted,
            '.' if !quoted => parts.push(core::mem::take(&mut cur)),
            c if quoted => cur.push(c),
            c => cur.extend(c.to_lowercase()),
        }
    }
    parts.push(cur);
    match <[String; 2]>::try_from(parts) {
        Ok([schema, bare]) => Some((Some(schema), bare)),
        Err(mut parts) if parts.len() == 1 => Some((None, parts.remove(0))),
        Err(_) => None,
    }
}
