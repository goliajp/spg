//! Full-text search: the default parser's tokens, the dictionaries, and
//! the `to_tsvector` / `*to_tsquery` builders over a configuration.
//!
//! The english dictionary is Snowball's English (Porter2) stemmer, in
//! `fts_en`.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_storage::{TsLexeme, TsPos, TsQueryAst};

use lexemes::matching_lexemes;
pub(crate) use lexemes::{
    tidy_positions, tsvector_cmp, tsvector_order_key, unnest_columns, unnest_record,
    unnest_record_fields, weighs,
};

use crate::eval::EvalError;

mod classify;
mod config;
mod lexemes;
pub(crate) mod names;
mod parse;
mod phrase;
mod rank;
pub use rank::{DEFAULT_RANK_WEIGHTS, RankWeights, apply_rank_norm, ts_rank, ts_rank_cd};
pub(crate) use rank::ts_rank_cd_normalized;
pub(crate) mod tsquery_order;

pub(crate) use config::split_name;
pub use config::{Lang, Lexized, TsConfig, TsDict, TsMap};
pub use names::resolve;
pub use parse::tokenize_typed;

/// PG indexes no word this many bytes long or longer, and keeps this many positions of a lexeme.
const MAX_WORD_BYTES: usize = 2047;
const MAX_POSITIONS: usize = 255;

/// `text` as a sorted lexeme set with merged positions, 1-based and clamped
/// at 16383 as PostgreSQL clamps them, and how many words were too long to
/// index (each one a NOTICE there).
pub fn to_tsvector(config: &TsConfig, text: &str) -> (Vec<TsLexeme>, usize) {
    let mut out: Vec<TsLexeme> = Vec::new();
    let (lexemes, too_long) = collect_lexemes_positioned(config, text);
    for (lex, position) in lexemes {
        match out.binary_search_by(|l| l.word.as_str().cmp(lex.as_str())) {
            Ok(idx) => {
                let held = &out[idx].positions;
                if held.len() < MAX_POSITIONS && !held.iter().any(|p| p.pos == position) {
                    out[idx].positions.push(TsPos {
                        pos: position,
                        weight: 0,
                    });
                }
            }
            Err(idx) => {
                out.insert(
                    idx,
                    TsLexeme {
                        word: lex,
                        positions: alloc::vec![TsPos {
                            pos: position,
                            weight: 0,
                        }],
                    },
                );
            }
        }
    }
    (out, too_long)
}

/// `plainto_tsquery(config, text)`: the lexemes ANDed together; an
/// all-stopwords input becomes an empty `Term("")`.
pub fn plainto_tsquery(config: &TsConfig, text: &str) -> TsQueryAst {
    let lexs = collect_lexemes(config, text);
    fold_and(&lexs)
}

/// `phraseto_tsquery(config, text)`: same tokenise + stem, but preserve order — fold into nested
/// phrase nodes whose `<N>` distance is the position gap between surviving lexemes. Dropped
/// stopwords still advance the position counter (as in `to_tsvector`), so `'cats and dogs'` yields
/// `'cat' <2> 'dog'`, matching PG.
pub fn phraseto_tsquery(config: &TsConfig, text: &str) -> TsQueryAst {
    let (lexs, _) = collect_lexemes_positioned(config, text);
    fold_phrase_positioned(&lexs)
}

/// `websearch_to_tsquery(config, text)`: a quoted phrase, `OR` in any case,
/// a leading `-` for NOT, AND otherwise. Malformed input degrades instead of
/// erroring: an unclosed quote still forms a phrase, and bare operator words
/// are terms (`or or and -` is `'or' | 'and'`).
pub fn websearch_to_tsquery(config: &TsConfig, text: &str) -> TsQueryAst {
    let mut tokens = web_tokens(text);
    // Apply config to each plain term + each phrase part.
    for t in &mut tokens {
        match t {
            WebToken::Term(s) => {
                let lexs = collect_lexemes(config, s);
                *s = lexs.join(" ");
            }
            WebToken::Phrase(words) => {
                let mut combined = String::new();
                for w in words.iter() {
                    if !combined.is_empty() {
                        combined.push(' ');
                    }
                    combined.push_str(w);
                }
                let lexs = collect_lexemes(config, &combined);
                *words = lexs;
            }
            WebToken::Or | WebToken::Neg => {}
        }
    }
    // Group by OR boundaries; within each group AND together.
    let mut or_groups: Vec<Vec<TsQueryAst>> = alloc::vec![Vec::new()];
    // v7.39 (round 756, F31-B7) — dashes seen since the last operand;
    // each wraps one `Not` level (PG stacks: `--apple` → !!'apple').
    let mut pending_negs = 0usize;
    let mut push_node = |groups: &mut Vec<Vec<TsQueryAst>>, negs: usize, node: TsQueryAst| {
        let mut node = node;
        for _ in 0..negs {
            node = TsQueryAst::Not(alloc::boxed::Box::new(node));
        }
        groups.last_mut().unwrap().push(node);
    };
    let mut i = 0;
    while i < tokens.len() {
        match &tokens[i] {
            WebToken::Or => {
                or_groups.push(Vec::new());
                pending_negs = 0;
            }
            WebToken::Neg => {
                pending_negs += 1;
            }
            WebToken::Term(s) => {
                if !s.is_empty() {
                    push_node(&mut or_groups, pending_negs, fold_and(&split_words(s)));
                }
                pending_negs = 0;
            }
            WebToken::Phrase(words) => {
                if !words.is_empty() {
                    push_node(&mut or_groups, pending_negs, fold_phrase(words));
                }
                pending_negs = 0;
            }
        }
        i += 1;
    }
    let group_nodes: Vec<TsQueryAst> = or_groups
        .into_iter()
        .filter_map(|g| {
            if g.is_empty() {
                None
            } else {
                let mut it = g.into_iter();
                let first = it.next().unwrap();
                Some(it.fold(first, |acc, n| {
                    TsQueryAst::And(alloc::boxed::Box::new(acc), alloc::boxed::Box::new(n))
                }))
            }
        })
        .collect();
    if group_nodes.is_empty() {
        return TsQueryAst::Term {
            word: String::new(),
            weight_mask: 0,
        };
    }
    let mut it = group_nodes.into_iter();
    let first = it.next().unwrap();
    it.fold(first, |acc, n| {
        TsQueryAst::Or(alloc::boxed::Box::new(acc), alloc::boxed::Box::new(n))
    })
}

/// `to_tsquery(config, text)`: explicit operator syntax over already-stemmed terms. Reuses the
/// v7.12.0 external-form parser, then walks each leaf through `stem_en` (when the config is
/// `english`). Returns `TypeMismatch` on malformed input.
pub fn to_tsquery(config: &TsConfig, text: &str) -> Result<TsQueryAst, EvalError> {
    let ast = crate::eval::decode_tsquery_external(text)?;
    // A stopword leaves the query and the tree closes around it: PG's `to_tsquery('english','!(a &
    // b)')` is `!'b'`. A tree that is ALL stopwords is the empty query.
    let lexize = |w: &str| config.lexize_word(&w.to_lowercase());
    Ok(map_terms(&ast, &lexize).unwrap_or(TsQueryAst::Term {
        word: String::new(),
        weight_mask: 0,
    }))
}

/// `ast` with each term's word replaced by `f`'s, and the terms `f` drops
/// taken out; `None` when none is left.
fn map_terms(ast: &TsQueryAst, f: &impl Fn(&str) -> Option<String>) -> Option<TsQueryAst> {
    use alloc::boxed::Box;
    let pair = |a: &TsQueryAst,
                b: &TsQueryAst,
                join: &dyn Fn(Box<TsQueryAst>, Box<TsQueryAst>) -> TsQueryAst| {
        match (map_terms(a, f), map_terms(b, f)) {
            (Some(x), Some(y)) => Some(join(Box::new(x), Box::new(y))),
            (Some(x), None) | (None, Some(x)) => Some(x),
            (None, None) => None,
        }
    };
    match ast {
        TsQueryAst::Term { word, weight_mask } => f(word).map(|word| TsQueryAst::Term {
            word,
            weight_mask: *weight_mask,
        }),
        TsQueryAst::And(a, b) => pair(a, b, &TsQueryAst::And),
        TsQueryAst::Or(a, b) => pair(a, b, &TsQueryAst::Or),
        TsQueryAst::Not(x) => map_terms(x, f).map(|p| TsQueryAst::Not(Box::new(p))),
        TsQueryAst::Phrase {
            left,
            right,
            distance,
        } => pair(left, right, &|left, right| TsQueryAst::Phrase {
            left,
            right,
            distance: *distance,
        }),
    }
}

fn collect_lexemes(config: &TsConfig, text: &str) -> Vec<String> {
    (collect_lexemes_positioned(config, text).0)
        .into_iter()
        .map(|(lex, _)| lex)
        .collect()
}

fn split_words(s: &str) -> Vec<String> {
    s.split_whitespace().map(|w| w.to_string()).collect()
}

fn fold_and(lexs: &[String]) -> TsQueryAst {
    if lexs.is_empty() {
        return TsQueryAst::Term {
            word: String::new(),
            weight_mask: 0,
        };
    }
    let mut it = lexs.iter();
    let first = TsQueryAst::Term {
        word: it.next().unwrap().clone(),
        weight_mask: 0,
    };
    it.fold(first, |acc, w| {
        TsQueryAst::And(
            alloc::boxed::Box::new(acc),
            alloc::boxed::Box::new(TsQueryAst::Term {
                word: w.clone(),
                weight_mask: 0,
            }),
        )
    })
}

fn fold_phrase(lexs: &[String]) -> TsQueryAst {
    if lexs.is_empty() {
        return TsQueryAst::Term {
            word: String::new(),
            weight_mask: 0,
        };
    }
    let mut it = lexs.iter();
    let first = TsQueryAst::Term {
        word: it.next().unwrap().clone(),
        weight_mask: 0,
    };
    it.fold(first, |acc, w| TsQueryAst::Phrase {
        left: alloc::boxed::Box::new(acc),
        right: alloc::boxed::Box::new(TsQueryAst::Term {
            word: w.clone(),
            weight_mask: 0,
        }),
        distance: 1,
    })
}

/// Each lexeme `text` yields, with its tsvector position; the gap between
/// two is PG's phrase distance.
fn collect_lexemes_positioned(config: &TsConfig, text: &str) -> (Vec<(String, u16)>, usize) {
    let mut out: Vec<(String, u16)> = Vec::new();
    let mut position: u16 = 0;
    let mut too_long = 0;
    // The TOKEN's type picks the dictionary, as `pg_ts_config_map` records:
    // a tag maps to nothing and never reaches the index, and a number
    // under `english` goes to `simple` rather than through the stemmer.
    for token in tokenize_typed(text) {
        // a word too long to index takes no position, nor does one no
        // dictionary recognises; a stopword takes one
        if token.text.len() >= MAX_WORD_BYTES {
            too_long += 1;
            continue;
        }
        let lex = match config.lexize_token(token.ty, &token.text.to_lowercase()) {
            None | Some((_, Lexized::Unknown)) => continue,
            Some((_, Lexized::Stop)) => None,
            Some((_, Lexized::Lexeme(l))) if l.is_empty() => continue,
            Some((_, Lexized::Lexeme(l))) => Some(l),
        };
        position = position.saturating_add(1).min(16383);
        if let Some(lex) = lex {
            out.push((lex, position));
        }
    }
    (out, too_long)
}

/// v7.39 (read01 round 43) — fold positioned lexemes into a phrase
/// chain whose `<N>` distance is the position delta between neighbours.
fn fold_phrase_positioned(lexs: &[(String, u16)]) -> TsQueryAst {
    if lexs.is_empty() {
        return TsQueryAst::Term {
            word: String::new(),
            weight_mask: 0,
        };
    }
    let mut it = lexs.iter();
    let (first_word, first_pos) = it.next().unwrap();
    let mut acc = TsQueryAst::Term {
        word: first_word.clone(),
        weight_mask: 0,
    };
    let mut prev_pos = *first_pos;
    for (word, pos) in it {
        let distance = pos.saturating_sub(prev_pos);
        acc = TsQueryAst::Phrase {
            left: alloc::boxed::Box::new(acc),
            right: alloc::boxed::Box::new(TsQueryAst::Term {
                word: word.clone(),
                weight_mask: 0,
            }),
            distance,
        };
        prev_pos = *pos;
    }
    acc
}

/// Evaluate `tsvector @@ tsquery`: each leaf is whether the vector holds a
/// lexeme it matches, and a phrase is matched by positions.
#[must_use]
pub fn ts_query_matches(vec: &[TsLexeme], query: &TsQueryAst) -> bool {
    match query {
        TsQueryAst::Term { word, weight_mask } => {
            matching_lexemes(vec, word, *weight_mask).next().is_some()
        }
        TsQueryAst::And(a, b) => ts_query_matches(vec, a) && ts_query_matches(vec, b),
        TsQueryAst::Or(a, b) => ts_query_matches(vec, a) || ts_query_matches(vec, b),
        TsQueryAst::Not(x) => !ts_query_matches(vec, x),
        TsQueryAst::Phrase { .. } => phrase::matches(vec, query),
    }
}

fn contains_lexeme(vec: &[TsLexeme], word: &str) -> bool {
    vec.binary_search_by(|l| l.word.as_str().cmp(word)).is_ok()
}

/// Tokenise on Unicode word boundaries — anything that is not an
/// alphanumeric scalar value (or `_`) splits the token. Lowercases
/// each emitted token.
/// The token types SPG's parser produces, numbered as PG's
/// `ts_token_type('default')` numbers them. The four no dictionary maps
/// (blank, tag, protocol, entity) are recognised to be dropped: `<b>x</b>`
/// is indexed as `x`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TokenType {
    AsciiWord = 1,
    Word = 2,
    NumWord = 3,
    Email = 4,
    Url = 5,
    Host = 6,
    SFloat = 7,
    Version = 8,
    HwordNumPart = 9,
    HwordPart = 10,
    HwordAsciiPart = 11,
    Blank = 12,
    Tag = 13,
    Protocol = 14,
    NumHword = 15,
    AsciiHword = 16,
    Hword = 17,
    UrlPath = 18,
    File = 19,
    Float = 20,
    Int = 21,
    Uint = 22,
    Entity = 23,
}

impl TokenType {
    /// PG's `alias` column.
    pub const fn alias(self) -> &'static str {
        match self {
            Self::AsciiWord => "asciiword",
            Self::Word => "word",
            Self::NumWord => "numword",
            Self::Email => "email",
            Self::Url => "url",
            Self::Host => "host",
            Self::SFloat => "sfloat",
            Self::Version => "version",
            Self::HwordNumPart => "hword_numpart",
            Self::HwordPart => "hword_part",
            Self::HwordAsciiPart => "hword_asciipart",
            Self::Blank => "blank",
            Self::Tag => "tag",
            Self::Protocol => "protocol",
            Self::NumHword => "numhword",
            Self::AsciiHword => "asciihword",
            Self::Hword => "hword",
            Self::UrlPath => "url_path",
            Self::File => "file",
            Self::Float => "float",
            Self::Int => "int",
            Self::Uint => "uint",
            Self::Entity => "entity",
        }
    }

    /// PG's `description` column, verbatim.
    pub const fn description(self) -> &'static str {
        match self {
            Self::AsciiWord => "Word, all ASCII",
            Self::Word => "Word, all letters",
            Self::NumWord => "Word, letters and digits",
            Self::Email => "Email address",
            Self::Url => "URL",
            Self::Host => "Host",
            Self::SFloat => "Scientific notation",
            Self::Version => "Version number",
            Self::HwordNumPart => "Hyphenated word part, letters and digits",
            Self::HwordPart => "Hyphenated word part, all letters",
            Self::HwordAsciiPart => "Hyphenated word part, all ASCII",
            Self::Blank => "Space symbols",
            Self::Tag => "XML tag",
            Self::Protocol => "Protocol head",
            Self::NumHword => "Hyphenated word, letters and digits",
            Self::AsciiHword => "Hyphenated word, all ASCII",
            Self::Hword => "Hyphenated word, all letters",
            Self::UrlPath => "URL path",
            Self::File => "File or path name",
            Self::Float => "Decimal notation",
            Self::Int => "Signed integer",
            Self::Uint => "Unsigned integer",
            Self::Entity => "XML entity",
        }
    }

    /// The dictionary a built-in configuration sends this token to — its language's stemmer when
    /// `stem`, else `simple` — or `None` when it maps the type to nothing. Read off PG18's
    /// `pg_ts_config_map`: every built-in configuration maps the same nineteen types, and the
    /// stemmer only ever sees words; everything with digits, punctuation or structure goes to
    /// `simple` (`to_tsvector('english', '42')` is `42`).
    pub const fn builtin_dictionary(self, stem: Option<Lang>) -> Option<TsDict> {
        match (self, stem) {
            (Self::Blank | Self::Tag | Self::Protocol | Self::Entity, _) => None,
            (
                Self::AsciiWord
                | Self::Word
                | Self::HwordPart
                | Self::HwordAsciiPart
                | Self::AsciiHword
                | Self::Hword,
                Some(lang),
            ) => Some(TsDict::Stem(lang)),
            _ => Some(TsDict::Simple),
        }
    }

    /// Every type, in id order.
    pub const ALL: [Self; 23] = [
        Self::AsciiWord,
        Self::Word,
        Self::NumWord,
        Self::Email,
        Self::Url,
        Self::Host,
        Self::SFloat,
        Self::Version,
        Self::HwordNumPart,
        Self::HwordPart,
        Self::HwordAsciiPart,
        Self::Blank,
        Self::Tag,
        Self::Protocol,
        Self::NumHword,
        Self::AsciiHword,
        Self::Hword,
        Self::UrlPath,
        Self::File,
        Self::Float,
        Self::Int,
        Self::Uint,
        Self::Entity,
    ];

    pub fn from_id(id: i32) -> Option<Self> {
        Self::ALL.into_iter().find(|t| *t as i32 == id)
    }

    pub fn from_alias(alias: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.alias() == alias)
    }
}

/// v7.39 (round 651) — a typed token, PG-shaped.
#[derive(Debug, Clone)]
pub struct Token {
    pub text: String,
    pub ty: TokenType,
}

/// The old tokenizer, kept for callers that want bare words.
pub fn tokenize(text: &str) -> Vec<String> {
    tokenize_typed(text)
        .into_iter()
        .filter(|t| t.ty.builtin_dictionary(None).is_some())
        .map(|t| t.text)
        .collect()
}

enum WebToken {
    Term(String),
    Phrase(Vec<String>),
    Or,
    /// One `-` prefix. PG18-measured: a dash attaches ACROSS whitespace to the next word or phrase
    /// and STACKS (`- apple` → `!'apple'`, `-"a b"` → `!('a' <-> 'b')`, `--apple` / `- - apple` →
    /// `!!'apple'`); the old tokenizer only negated a directly-attached word and dropped the rest.
    Neg,
}

/// websearch tokenizer — splits on whitespace, recognises quoted
/// phrases, leading `-` for NOT, and bare `OR` (case-insensitive).
fn web_tokens(text: &str) -> Vec<WebToken> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'"' {
            i += 1;
            let start = i;
            while i < bytes.len() && bytes[i] != b'"' {
                i += 1;
            }
            let phrase_text = &text[start..i];
            let words: Vec<String> = phrase_text
                .split_whitespace()
                .map(|w| w.to_string())
                .collect();
            out.push(WebToken::Phrase(words));
            if i < bytes.len() {
                i += 1; // close quote
            }
            continue;
        }
        if b == b'-' {
            out.push(WebToken::Neg);
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'"' {
            i += 1;
        }
        let word = &text[start..i];
        if word.eq_ignore_ascii_case("or") {
            out.push(WebToken::Or);
        } else {
            out.push(WebToken::Term(word.to_string()));
        }
    }
    // PG18-measured: the word "or" is an OR operator only when it has a left operand and is not the
    // last token. At operand position (start, or right after another OR) and at end of input it is
    // a plain term: 'or apple' → 'or' & 'apple', 'apple or' → 'apple' & 'or', 'or or and -' → 'or'
    // | 'and'. (An operator whose right side comes up empty still vanishes with it — 'apple or -' →
    // 'apple' — which the grouping below already does by dropping empty OR groups.)
    let n = out.len();
    let mut at_operand_pos = true;
    for idx in 0..n {
        if matches!(out[idx], WebToken::Or) && (at_operand_pos || idx + 1 == n) {
            out[idx] = WebToken::Term(String::from("or"));
        }
        // A `-` prefix leaves us still waiting for the operand.
        at_operand_pos = match out[idx] {
            WebToken::Or => true,
            WebToken::Neg => at_operand_pos,
            _ => false,
        };
    }
    out
}

/// PG's standard english stopword list (`tsearch_data/english.stop`).
/// Subset of the 127 words in PG 17's distribution — verbatim.
pub fn is_english_stopword(word: &str) -> bool {
    matches!(
        word,
        "i" | "me"
            | "my"
            | "myself"
            | "we"
            | "our"
            | "ours"
            | "ourselves"
            | "you"
            | "your"
            | "yours"
            | "yourself"
            | "yourselves"
            | "he"
            | "him"
            | "his"
            | "himself"
            | "she"
            | "her"
            | "hers"
            | "herself"
            | "it"
            | "its"
            | "itself"
            | "they"
            | "them"
            | "their"
            | "theirs"
            | "themselves"
            | "what"
            | "which"
            | "who"
            | "whom"
            | "this"
            | "that"
            | "these"
            | "those"
            | "am"
            | "is"
            | "are"
            | "was"
            | "were"
            | "be"
            | "been"
            | "being"
            | "have"
            | "has"
            | "had"
            | "having"
            | "do"
            | "does"
            | "did"
            | "doing"
            | "a"
            | "an"
            | "the"
            | "and"
            | "but"
            | "if"
            | "or"
            | "because"
            | "as"
            | "until"
            | "while"
            | "of"
            | "at"
            | "by"
            | "for"
            | "with"
            | "about"
            | "against"
            | "between"
            | "into"
            | "through"
            | "during"
            | "before"
            | "after"
            | "above"
            | "below"
            | "to"
            | "from"
            | "up"
            | "down"
            | "in"
            | "out"
            | "on"
            | "off"
            | "over"
            | "under"
            | "again"
            | "further"
            | "then"
            | "once"
            | "here"
            | "there"
            | "when"
            | "where"
            | "why"
            | "how"
            | "all"
            | "any"
            | "both"
            | "each"
            | "few"
            | "more"
            | "most"
            | "other"
            | "some"
            | "such"
            | "no"
            | "nor"
            | "not"
            | "only"
            | "own"
            | "same"
            | "so"
            | "than"
            | "too"
            | "very"
            | "s"
            | "t"
            | "can"
            | "will"
            | "just"
            | "don"
            | "should"
            | "now"
    )
}

#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn english_drops_stopwords_and_stems() {
        let (v, _) = to_tsvector(
            &TsConfig::English,
            "The quick brown foxes are jumping over the lazy dogs",
        );
        let words: Vec<&str> = v.iter().map(|l| l.word.as_str()).collect();
        // Stopwords removed: the, are, over Stems: quick → quick, brown → brown, foxes → fox,
        // jumping → jump, lazy → lazi, dogs → dog.
        assert!(words.contains(&"fox"), "expected `fox`, got {words:?}");
        assert!(words.contains(&"jump"), "expected `jump`, got {words:?}");
        assert!(words.contains(&"dog"), "expected `dog`, got {words:?}");
        assert!(!words.contains(&"the"), "stopword `the` leaked: {words:?}");
        assert!(!words.contains(&"are"), "stopword `are` leaked: {words:?}");
    }

    #[test]
    fn simple_preserves_words() {
        let (v, _) = to_tsvector(&TsConfig::Simple, "The Quick brown Foxes");
        let words: Vec<&str> = v.iter().map(|l| l.word.as_str()).collect();
        // Sorted ascending.
        assert_eq!(words, alloc::vec!["brown", "foxes", "quick", "the"]);
    }

    #[test]
    fn plainto_tsquery_drops_stopwords() {
        let q = plainto_tsquery(&TsConfig::English, "the quick brown fox");
        // Expect (quick & brown) & fox after stopword drop.
        let s = crate::eval::format_tsquery(&q);
        assert_eq!(s, "'quick' & 'brown' & 'fox'");
    }

    #[test]
    fn to_tsquery_stems_terms() {
        let q = to_tsquery(&TsConfig::English, "running & jumps").unwrap();
        let s = crate::eval::format_tsquery(&q);
        assert_eq!(s, "'run' & 'jump'");
    }
}
