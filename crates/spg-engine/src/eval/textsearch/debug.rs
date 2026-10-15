//! `ts_debug(config, text)`: what the parser saw, what each token was
//! called, which dictionary took it and what came out. A projection of the
//! tokenizer and the map the indexer uses, so it cannot describe a pipeline
//! other than the one that runs.

use alloc::vec::Vec;

use spg_storage::Value;

/// Its columns, in order.
pub(crate) const COLUMNS: [&str; 6] = [
    "alias",
    "description",
    "token",
    "dictionaries",
    "dictionary",
    "lexemes",
];

/// One row per token of `text` under `config`.
pub(crate) fn rows(config: &crate::fts::TsConfig, text: &str) -> Vec<Vec<Value<'static>>> {
    crate::fts::tokenize_typed(text)
        .into_iter()
        .map(|tok| {
            let names: Vec<_> = config
                .chain(tok.ty)
                .iter()
                .map(|d| Some(d.name()))
                .collect();
            let decided = config.lexize_token(tok.ty, &tok.text.to_lowercase());
            let dict = decided.as_ref().map(|(d, _)| *d);
            let lexemes = decided.and_then(|(_, r)| match r {
                crate::fts::Lexized::Lexeme(l) => Some(alloc::vec![Some(l)]),
                crate::fts::Lexized::Stop => Some(Vec::new()),
                crate::fts::Lexized::Unknown => None,
            });
            alloc::vec![
                Value::text(tok.ty.alias()),
                Value::text(tok.ty.description()),
                Value::text(tok.text),
                Value::TextArray(names),
                dict.map_or(Value::Null, |d| Value::text(d.name())),
                lexemes.map_or(Value::Null, Value::TextArray),
            ]
        })
        .collect()
}
