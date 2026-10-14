//! What one run of the document is: the token type PostgreSQL's default
//! parser gives it, with the parts it emits beside a compound.

use alloc::vec::Vec;

use super::{Token, TokenType};

/// Assign a PG token type to one raw run, emitting the sub-parts PG emits alongside a compound. The
/// original text for a run whose lowercased form is `lower`. Equal lengths is the common case
/// (ASCII); when a fold changed the byte length the lowercased form is the honest fallback —
/// `ts_debug`'s `token` column would otherwise slice mid-character.
fn raw_of<'a>(raw: &'a str, lower: &'a impl AsRef<str>) -> &'a str {
    let lower = lower.as_ref();
    if raw.len() == lower.len() { raw } else { lower }
}

/// Same, for the part of a run after an optional `proto://` head.
fn raw_tail<'a>(raw: &'a str, body: &'a str) -> &'a str {
    if raw.len() >= body.len() && raw.is_char_boundary(raw.len() - body.len()) {
        let t = &raw[raw.len() - body.len()..];
        if t.len() == body.len() { t } else { body }
    } else {
        body
    }
}

pub(super) fn classify_into(raw: &str, signed: bool, out: &mut Vec<Token>) {
    // Classification reads the lowercased form; what is PUSHED is the original, so the two never
    // disagree about which token this is while still reporting what was written.
    let lower = raw.to_lowercase();
    let _ = &lower;
    // the token keeps the text the PARSER saw. Lowercasing is the DICTIONARY's job, which is why
    // `ts_debug`'s `token` column shows `The` while its `lexemes` shows `{}`.
    let push = |out: &mut Vec<Token>, t: &str, ty: TokenType| {
        if !t.is_empty() {
            out.push(Token {
                text: alloc::string::String::from(t),
                ty,
            });
        }
    };
    let ascii = lower.is_ascii();
    let has_alpha = lower.chars().any(char::is_alphabetic);
    let has_digit = lower.chars().any(|c| c.is_ascii_digit());

    // A `proto://` head is its own token and maps to nothing; what follows is judged on its own,
    // exactly as the same string without the head would be.
    let mut body = lower.as_str();
    if let Some(pos) = lower.find("://") {
        push(
            out,
            &alloc::format!("{}://", &lower[..pos]),
            TokenType::Protocol,
        );
        body = &lower[pos + 3..];
    }
    // url vs file, and the discriminator is measured rather than guessed. `ts_debug` on PG18:
    // `http://example.com/a/b` gives url + host + url_path, `http://x.y/z` gives a single `file`,
    // and `http://x.co/z` gives url again — so what decides it is whether the part before the first
    // `/` looks like a HOST, and a one-letter last label does not. An earlier version of this
    // function emitted host and path for every URL because the type list says those types exist;
    // that put `x.y` and `/z` into the index where PG has neither.
    if body.contains('/') {
        let (head, path) = match body.find('/') {
            Some(p) => body.split_at(p),
            None => (body, ""),
        };
        let host_like = head.rsplit_once('.').is_some_and(|(pre, tld)| {
            !pre.is_empty() && tld.len() >= 2 && tld.chars().all(char::is_alphabetic)
        });
        if host_like && !head.is_empty() {
            push(out, raw_tail(raw, body), TokenType::Url);
            push(out, &raw_tail(raw, body)[..head.len()], TokenType::Host);
            push(out, &raw_tail(raw, body)[head.len()..], TokenType::UrlPath);
        } else {
            push(out, raw_tail(raw, body), TokenType::File);
        }
        return;
    }
    let lower = alloc::string::String::from(body);
    let lower = lower.as_str();
    // email: one `@`, something either side, a dot on the right
    if let Some(at) = lower.find('@')
        && at > 0
        && lower[at + 1..].contains('.')
        && !lower[at + 1..].contains('@')
    {
        push(out, raw_of(raw, &lower), TokenType::Email);
        return;
    }
    // only parts with a letter join a hyphenated word; what follows them
    // is read on its own (`x-1` is `x` and `-1`, `a-b-1` ends in `1`)
    if lower.contains('-') && !signed {
        let parts: Vec<&str> = lower.split('-').collect();
        let k = parts
            .iter()
            .take_while(|p| p.chars().any(char::is_alphabetic))
            .count();
        if k < parts.len() {
            let r = raw_of(raw, &lower);
            let cut = parts[..k.max(1)].iter().map(|p| p.len()).sum::<usize>() + k.max(1) - 1;
            if cut > 0 {
                classify_into(&r[..cut], false, out);
            }
            // each `-part` after them: a signed number, or a blank and the
            // part (always the latter after a hyphenated word)
            for part in r[cut + 1..].split('-') {
                if k < 2 && part.starts_with(|c: char| c.is_ascii_digit()) {
                    classify_into(&alloc::format!("-{part}"), true, out);
                    continue;
                }
                push(out, "-", TokenType::Blank);
                if !part.is_empty() {
                    classify_into(part, false, out);
                }
            }
            return;
        }
    }
    // hyphenated word: PG emits the compound AND each part
    if lower.contains('-') && has_alpha {
        let compound = if has_digit {
            TokenType::NumHword
        } else if ascii {
            TokenType::AsciiHword
        } else {
            TokenType::Hword
        };
        push(out, raw_of(raw, &lower), compound);
        for (n, (part, raw_part)) in lower
            .split('-')
            .zip(raw_of(raw, &lower).split('-'))
            .enumerate()
        {
            // the hyphen between two parts is a blank token of its own
            if n > 0 {
                push(out, "-", TokenType::Blank);
            }
            if part.is_empty() {
                continue;
            }
            let pty = if part.chars().any(|c| c.is_ascii_digit()) {
                TokenType::HwordNumPart
            } else if part.is_ascii() {
                TokenType::HwordAsciiPart
            } else {
                TokenType::HwordPart
            };
            push(out, raw_part, pty);
        }
        return;
    }
    if lower.contains('.') {
        let dots = lower.matches('.').count();
        let unsigned = if signed {
            lower.trim_start_matches('-')
        } else {
            lower
        };
        let numeric = unsigned.chars().all(|c| c.is_ascii_digit() || c == '.');
        if numeric && dots >= 2 {
            push(out, raw_of(raw, &lower), TokenType::Version);
            return;
        }
        if numeric && dots == 1 {
            push(out, raw_of(raw, &lower), TokenType::Float);
            return;
        }
        // `1.5e10` — scientific notation
        if dots == 1
            && has_digit
            && lower
                .chars()
                .all(|c| c.is_ascii_digit() || c == '.' || c == 'e' || c == '+' || c == '-')
        {
            push(out, raw_of(raw, &lower), TokenType::SFloat);
            return;
        }
        // a host ends in a label of two letters or more; any other
        // dotted name with a letter is a file
        let tld = lower.rsplit('.').next().unwrap_or("");
        let ty = if !has_alpha {
            TokenType::Version
        } else if tld.len() >= 2 && tld.chars().all(char::is_alphabetic) {
            TokenType::Host
        } else {
            TokenType::File
        };
        push(out, raw_of(raw, &lower), ty);
        return;
    }
    if !has_alpha && has_digit {
        push(
            out,
            raw_of(raw, &lower),
            if signed {
                TokenType::Int
            } else {
                TokenType::Uint
            },
        );
        return;
    }
    let ty = if has_digit {
        TokenType::NumWord
    } else if ascii {
        TokenType::AsciiWord
    } else {
        TokenType::Word
    };
    push(out, raw_of(raw, &lower), ty);
}
