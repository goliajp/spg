//! A function a statement calls whose body moves a sequence. Its draws are
//! taken from the statement's copy as soon as the body runs; held before
//! the statement starts, a counter column of the same INSERT that numbers
//! from that sequence draws from the same copy too, so a value is handed
//! out once and the two take turns row by row, as on PostgreSQL 18.6.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_sql::ast::{CteBody, InsertStatement, Statement};
use spg_sql::lexer::Token;
use spg_storage::Catalog;

use super::defaults::insert_default_texts;
use super::names_sequences;

/// How many calls deep a body calling another is followed.
const DEPTH: u8 = 4;

/// The bodies of the functions an INSERT of `stmt` calls in the defaults
/// it evaluates or in its source, a few calls deep, that name a sequence
/// they move or read. A data-modifying WITH query's INSERT counts too.
pub(super) fn drawing_bodies(cat: &Catalog, stmt: &Statement) -> Vec<String> {
    let mut texts = Vec::new();
    match stmt {
        Statement::Insert(ins) => insert_texts(ins, cat, &mut texts),
        Statement::Select(s) => {
            for cte in &s.ctes {
                if let CteBody::Insert(ins) = &cte.body {
                    insert_texts(ins, cat, &mut texts);
                }
            }
        }
        _ => {}
    }
    let mut seen = Vec::new();
    let mut out = Vec::new();
    for text in &texts {
        visit(cat, text, DEPTH, &mut seen, &mut out);
    }
    out
}

fn insert_texts(ins: &InsertStatement, cat: &Catalog, texts: &mut Vec<String>) {
    texts.extend(insert_default_texts(ins, cat).into_iter().map(String::from));
    if let Some(src) = &ins.select_source {
        texts.push(src.to_string());
    }
}

fn visit(cat: &Catalog, text: &str, depth: u8, seen: &mut Vec<String>, out: &mut Vec<String>) {
    if !text.contains('(') {
        return;
    }
    let Ok(tokens) = spg_sql::lexer::tokenize_stored(text) else {
        return;
    };
    for w in tokens.windows(2) {
        let [Token::Ident(name), Token::LParen] = w else {
            continue;
        };
        if seen.contains(name) {
            continue;
        }
        seen.push(name.clone());
        for def in cat.functions_on_path(name) {
            if names_sequences(&def.body) {
                out.push(def.body.clone());
            }
            if depth > 0 {
                visit(cat, &def.body, depth - 1, seen, out);
            }
        }
    }
}
