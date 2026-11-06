//! A text's lexemes, with the NOTICE PostgreSQL raises for each word too
//! long to index.

use super::EvalContext;

/// [`crate::fts::to_tsvector`], with PostgreSQL's NOTICE for each word too
/// long to index.
pub(in crate::eval) fn indexed(
    config: &crate::fts::TsConfig,
    text: &str,
    ctx: &EvalContext<'_>,
) -> alloc::vec::Vec<spg_storage::TsLexeme> {
    let (lexemes, too_long) = crate::fts::to_tsvector(config, text);
    if let Some(engine) = ctx.engine.filter(|_| too_long > 0) {
        let notice = || {
            let text = "word is too long to be indexed\nDETAIL:  \
                        Words longer than 2047 characters are ignored.";
            (
                crate::NoticeSeverity::Notice,
                alloc::string::String::from(text),
            )
        };
        engine
            .eval_notices
            .lock()
            .extend((0..too_long).map(|_| notice()));
    }
    lexemes
}
