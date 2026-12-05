use alloc::vec::Vec;

use spg_storage::{TsLexeme, TsQueryAst};

use crate::eval::math::{f64_exp, f64_ln};

/// PostgreSQL's `ts_rank` without normalization.
#[must_use]
pub fn ts_rank(weights: &RankWeights, vec: &[TsLexeme], query: &TsQueryAst) -> f32 {
    // v7.38 (read01, T12.1) — PG's calc_rank: an AND/PHRASE-rooted query uses
    // the cover (distance-weighted) branch, everything else the OR branch.
    // Normalization flag defaults to 0 (no length/uniqueness division).
    let mut terms: Vec<&str> = Vec::new();
    collect_query_terms(query, &mut terms);
    if terms.is_empty() {
        return 0.0;
    }
    terms.sort_unstable();
    let and_rooted = matches!(query, TsQueryAst::And(..) | TsQueryAst::Phrase { .. });
    // calc_rank_and delegates to calc_rank_or for a single distinct term.
    if and_rooted && terms.len() >= 2 {
        calc_rank_and(vec, &terms, weights)
    } else {
        calc_rank_or(vec, &terms, weights)
    }
}

/// `ts_rank_cd(vec, q)` cover-density variant. Higher score when matched lexemes cluster closer
/// together; defaults to a per-lexeme contribution divided by the average gap between matched
/// positions. Returns 0 when no terms match.
#[must_use]
pub fn ts_rank_cd(weights: &RankWeights, vec: &[TsLexeme], query: &TsQueryAst) -> f32 {
    ts_rank_cd_normalized(weights, vec, query, 0)
}

pub(crate) fn ts_rank_cd_normalized(
    weights: &RankWeights,
    vec: &[TsLexeme],
    query: &TsQueryAst,
    norm: i64,
) -> f32 {
    // PG's calc_rank_cd cover density. Sum, over each minimal cover (window containing every
    // distinct query term), a per-cover weight `Cpos = (#entries / Σ 1/weight) / (noise + 1)`,
    // where noise is the extra positional span beyond the matched entries. Default normalization
    // flag 0 (no division).
    let mut terms: Vec<&str> = Vec::new();
    collect_query_terms(query, &mut terms);
    if terms.is_empty() {
        return 0.0;
    }
    // doc = (position, term-index, weight), sorted by position.
    let mut doc: Vec<(u16, usize, u8)> = Vec::new();
    for (t, word) in terms.iter().enumerate() {
        if let Ok(idx) = vec.binary_search_by(|l| l.word.as_str().cmp(word)) {
            for p in &vec[idx].positions {
                doc.push((p.pos, t, p.weight));
            }
        }
    }
    doc.sort_unstable();
    let nterms = terms.len();
    let mut wdoc = 0.0f64;
    let mut start = 0usize;
    while start < doc.len() {
        // Grow a window from `start` until every distinct term is present.
        let mut seen = alloc::vec![false; nterms];
        let mut cnt = 0usize;
        let mut end = start;
        while end < doc.len() {
            if !seen[doc[end].1] {
                seen[doc[end].1] = true;
                cnt += 1;
            }
            if cnt == nterms {
                break;
            }
            end += 1;
        }
        if cnt < nterms {
            break; // no further cover
        }
        // Shrink from the left to the minimal cover.
        let mut begin = start;
        while begin < end {
            let bt = doc[begin].1;
            if doc[begin + 1..=end].iter().any(|d| d.1 == bt) {
                begin += 1;
            } else {
                break;
            }
        }
        let p = doc[begin].0;
        let q = doc[end].0;
        let inv_sum: f64 = doc[begin..=end]
            .iter()
            .map(|d| 1.0 / f64::from(weight_factor(d.2, weights)))
            .sum();
        let mut cpos = ((end - begin + 1) as f64) / inv_sum;
        let nnoise = (i32::from(q) - i32::from(p)) - (end as i32 - begin as i32);
        if nnoise > 0 {
            cpos /= (nnoise + 1) as f64;
        }
        wdoc += cpos;
        start = begin + 1;
    }
    let len = document_length(vec);
    if norm & 1 != 0 && len > 0 {
        wdoc /= f64_ln((len + 1) as f64);
    }
    if norm & 2 != 0 && len > 0 {
        wdoc /= len as f64;
    }
    if norm & 8 != 0 && !vec.is_empty() {
        wdoc /= vec.len() as f64;
    }
    if norm & 16 != 0 && !vec.is_empty() {
        wdoc /= log2((vec.len() + 1) as f64);
    }
    if norm & 32 != 0 {
        wdoc /= wdoc + 1.0;
    }
    wdoc as f32
}

/// PG's ranking normalization over the total position count `len` and the
/// lexeme count `uniq`: 1 → /log2(len+1), 2 → /len, 8 → /uniq,
/// 16 → /log2(uniq+1), 32 → r/(r+1); flag 4 is cover density's, the caller's.
#[must_use]
pub fn apply_rank_norm(mut rank: f32, norm: i64, vec: &[TsLexeme]) -> f32 {
    let len = document_length(vec);
    let uniq = vec.len();
    if norm & 1 != 0 && len > 0 {
        rank = (f64::from(rank) / log2((len + 1) as f64)) as f32;
    }
    if norm & 2 != 0 && len > 0 {
        rank /= len as f32;
    }
    if norm & 8 != 0 && uniq > 0 {
        rank /= uniq as f32;
    }
    if norm & 16 != 0 {
        rank = (f64::from(rank) / log2((uniq + 1) as f64)) as f32;
    }
    if norm & 32 != 0 {
        rank /= rank + 1.0;
    }
    rank
}

fn document_length(vec: &[TsLexeme]) -> usize {
    vec.iter().map(|lexeme| lexeme.positions.len().max(1)).sum()
}

fn log2(x: f64) -> f64 {
    f64_ln(x) / core::f64::consts::LN_2
}

/// v7.38 (read01, T12.1) — a ts_rank weight array in PG order `[D, C, B, A]`.
pub type RankWeights = [f32; 4];
/// PG default weights: D=0.1, C=0.2, B=0.4, A=1.0.
pub const DEFAULT_RANK_WEIGHTS: RankWeights = [0.1, 0.2, 0.4, 1.0];

fn weight_factor(w: u8, weights: &RankWeights) -> f32 {
    // Weight byte: D=0, C=1, B=2, A=3 — a direct index into the PG-order array.
    weights[(w as usize).min(3)]
}

fn word_distance(distance: u16) -> f32 {
    if distance > 100 {
        return 1e-30;
    }
    (1.0 / (1.005 + 0.05 * f64_exp(f64::from(distance) / 1.5 - 2.0))) as f32
}

/// Collect the distinct query-term words (in first-seen order).
fn collect_query_terms<'a>(query: &'a TsQueryAst, out: &mut Vec<&'a str>) {
    match query {
        TsQueryAst::Term { word, .. } => {
            if !out.iter().any(|t| *t == word.as_str()) {
                out.push(word.as_str());
            }
        }
        TsQueryAst::And(a, b) | TsQueryAst::Or(a, b) => {
            collect_query_terms(a, out);
            collect_query_terms(b, out);
        }
        TsQueryAst::Phrase { left, right, .. } => {
            collect_query_terms(left, out);
            collect_query_terms(right, out);
        }
        TsQueryAst::Not(_) => {}
    }
}

/// PG `calc_rank_or`: sum a per-term contribution over the term's positions,
/// then divide by the number of distinct query terms.
fn calc_rank_or(vec: &[TsLexeme], terms: &[&str], weights: &RankWeights) -> f32 {
    let mut res = 0.0f32;
    for word in terms {
        if let Ok(idx) = vec.binary_search_by(|l| l.word.as_str().cmp(word)) {
            let (mut resj, mut wjm, mut jm) = (0.0f32, 0.0f32, 0usize);
            for (j, p) in vec[idx].positions.iter().enumerate() {
                let wpos = weight_factor(p.weight, weights);
                let denom = ((j + 1) * (j + 1)) as f32;
                resj += wpos / denom;
                if wpos > wjm {
                    wjm = wpos;
                    jm = j;
                }
            }
            let jm_denom = ((jm + 1) * (jm + 1)) as f32;
            let contribution = f64::from(wjm + resj - wjm / jm_denom) / 1.644_934_066_85;
            res = (f64::from(res) + contribution) as f32;
        }
    }
    res / (terms.len().max(1) as f32)
}

/// PG `calc_rank_and`: probabilistic-OR combine of every position pair from
/// DISTINCT query terms, each weighted by the inter-position `word_distance`.
fn calc_rank_and(vec: &[TsLexeme], terms: &[&str], weights: &RankWeights) -> f32 {
    let matches: Vec<_> = terms
        .iter()
        .filter_map(|word| {
            let index = vec
                .binary_search_by(|lexeme| lexeme.word.as_str().cmp(word))
                .ok()?;
            Some(vec[index].positions.as_slice())
        })
        .collect();
    let mut res = -1.0f32;
    for (index, positions) in matches.iter().enumerate() {
        for previous in &matches[..index] {
            for left in *positions {
                for right in *previous {
                    let distance = left.pos.abs_diff(right.pos);
                    if distance == 0 {
                        continue;
                    }
                    let weight = weight_factor(left.weight, weights)
                        * weight_factor(right.weight, weights)
                        * word_distance(distance);
                    let score = libm::sqrtf(weight);
                    res = if res < 0.0 {
                        score
                    } else {
                        // Keep the complement product in double precision before rounding.
                        (1.0 - (1.0 - f64::from(res)) * (1.0 - f64::from(score))) as f32
                    };
                }
            }
        }
    }
    if res < 0.0 { 1e-20 } else { res }
}
