//! Which RANGE partitions a WHERE leaves possible. The partitions' bounds,
//! sorted, cut the key space into regions, each a partition's or a gap;
//! a gap's rows can only be in the DEFAULT partition.
//!
//! The WHERE is read as PostgreSQL reads it: under an AND, the comparisons
//! of key columns with constants give steps, each a comparison of the
//! first few key columns taken together. A step can use a column only when
//! every earlier one has a comparison; a strict `<` or `>` on a column
//! ends the columns that can follow it. A step on the first columns
//! alone, or with `=` on fewer columns than the key has, keeps the
//! DEFAULT partition. Steps and AND'ed ORs intersect; an OR's arms unite.

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use core::cmp::Ordering;

use spg_sql::ast::{BinOp, Expr};
use spg_storage::PartitionBound;

use crate::partition::range_bounds::cmp_bounds;

/// A RANGE parent's partitions laid out on its key.
pub(crate) struct Layout {
    /// the distinct bounds, sorted
    bounds: Vec<Vec<PartitionBound>>,
    /// region `i`, below `bounds[i]` and from `bounds[i - 1]`: its partition, or a gap
    owner: Vec<Option<usize>>,
    keys: Vec<String>,
    textual: Vec<bool>,
}

/// The regions a WHERE leaves, and whether rows outside every bound may match.
#[derive(Clone)]
struct Kept {
    regions: BTreeSet<usize>,
    default: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Op {
    Lt,
    Le,
    Eq,
    Ge,
    Gt,
}

impl Layout {
    /// `parts` are the partitions' bounds, in any order.
    pub(crate) fn new(
        parts: &[(Vec<PartitionBound>, Vec<PartitionBound>)],
        keys: Vec<String>,
        textual: Vec<bool>,
    ) -> Self {
        let mut bounds: Vec<Vec<PartitionBound>> = Vec::new();
        for (lo, hi) in parts {
            for b in [lo, hi] {
                if !bounds.iter().any(|x| cmp_bounds(x, b).0 == Ordering::Equal) {
                    bounds.push(b.clone());
                }
            }
        }
        bounds.sort_by(|a, b| cmp_bounds(a, b).0);
        let owner = (0..=bounds.len())
            .map(|r| {
                let start = r.checked_sub(1).map(|i| &bounds[i])?;
                parts
                    .iter()
                    .position(|(lo, _)| cmp_bounds(lo, start).0 == Ordering::Equal)
            })
            .collect();
        Self {
            bounds,
            owner,
            keys,
            textual,
        }
    }

    /// The partitions (as indexes into `parts`) `where_` leaves, in the
    /// order of their bounds, and whether the DEFAULT partition stays.
    pub(crate) fn kept(&self, where_: Option<&Expr>) -> (Vec<usize>, bool) {
        let kept = match where_.and_then(|e| self.prune(e)) {
            Some(k) => k,
            None => Kept {
                regions: (0..self.owner.len()).collect(),
                default: true,
            },
        };
        let mut parts = Vec::new();
        let mut gap = false;
        for r in &kept.regions {
            match self.owner[*r] {
                Some(p) => parts.push(p),
                None => gap = true,
            }
        }
        (parts, kept.default || gap)
    }

    /// `None` when nothing in `e` narrows the key.
    fn prune(&self, e: &Expr) -> Option<Kept> {
        let mut conjuncts = Vec::new();
        flatten_and(e, &mut conjuncts);
        let mut clauses: Vec<Vec<(Op, PartitionBound)>> = alloc::vec![Vec::new(); self.keys.len()];
        let mut result: Option<Kept> = None;
        for c in conjuncts {
            if self.compares_with_null(c) {
                meet(
                    Kept {
                        regions: BTreeSet::new(),
                        default: false,
                    },
                    &mut result,
                );
            } else if let Some(k) = self.key_is_null(c) {
                meet(k, &mut result);
            } else if let Some(k) = self.disjunction(c) {
                meet(k, &mut result);
            } else if let Some((i, op, b)) = self.comparison(c) {
                clauses[i].push((op, b));
            }
        }
        for step in steps(&clauses) {
            meet(self.step(&step), &mut result);
        }
        result
    }

    /// `key <op> NULL`, which no row satisfies.
    fn compares_with_null(&self, e: &Expr) -> bool {
        let Expr::Binary { lhs, op, rhs } = e else {
            return false;
        };
        let null = |x: &Expr| matches!(x, Expr::Literal(spg_sql::ast::Literal::Null));
        matches!(
            op,
            BinOp::Lt | BinOp::LtEq | BinOp::Eq | BinOp::GtEq | BinOp::Gt
        ) && ((self.key_index(lhs).is_some() && null(rhs))
            || (self.key_index(rhs).is_some() && null(lhs)))
    }

    /// `key IS NULL`: only the DEFAULT partition holds a NULL key.
    fn key_is_null(&self, e: &Expr) -> Option<Kept> {
        let Expr::IsNull {
            expr,
            negated: false,
        } = e
        else {
            return None;
        };
        self.key_index(expr).map(|_| Kept {
            regions: BTreeSet::new(),
            default: true,
        })
    }

    /// An OR, or an IN list on a key column: the union of its arms; `None`
    /// when an arm cannot be pruned.
    fn disjunction(&self, e: &Expr) -> Option<Kept> {
        let arms: Vec<Expr> = match e {
            Expr::Binary {
                lhs,
                op: BinOp::Or,
                rhs,
            } => alloc::vec![(**lhs).clone(), (**rhs).clone()],
            Expr::InList {
                expr,
                list,
                negated: false,
            } => (list.iter())
                .map(|v| Expr::Binary {
                    lhs: expr.clone(),
                    op: BinOp::Eq,
                    rhs: alloc::boxed::Box::new(v.clone()),
                })
                .collect(),
            _ => return None,
        };
        let mut out = Kept {
            regions: BTreeSet::new(),
            default: false,
        };
        for arm in &arms {
            let k = self.prune(arm)?;
            out.regions.extend(k.regions);
            out.default |= k.default;
        }
        Some(out)
    }

    fn key_index(&self, e: &Expr) -> Option<usize> {
        let Expr::Column(c) = e else {
            return None;
        };
        self.keys
            .iter()
            .position(|k| k.eq_ignore_ascii_case(&c.name))
    }

    /// `key <op> constant`, either way round.
    fn comparison(&self, e: &Expr) -> Option<(usize, Op, PartitionBound)> {
        let Expr::Binary { lhs, op, rhs } = e else {
            return None;
        };
        let op = match op {
            BinOp::Lt => Op::Lt,
            BinOp::LtEq => Op::Le,
            BinOp::Eq => Op::Eq,
            BinOp::GtEq => Op::Ge,
            BinOp::Gt => Op::Gt,
            _ => return None,
        };
        let (i, lit, op) = match (self.key_index(lhs), self.key_index(rhs)) {
            (Some(i), None) => (i, rhs, op),
            (None, Some(i)) => (i, lhs, flip(op)),
            _ => return None,
        };
        let v = crate::conversions::literal_expr_to_value((**lit).clone()).ok()?;
        let b = match v {
            spg_storage::Value::Text(s) if self.textual[i] => PartitionBound::Text(s.into_owned()),
            v => crate::partition::value_to_bound(&v)?,
        };
        // a bound of another kind (an older image's timestamp on a text key, a fraction or
        // another value held as one) does not order against it: no pruning
        if matches!(b, PartitionBound::Value(_)) {
            return None;
        }
        let text = matches!(b, PartitionBound::Text(_));
        let other_kind = (self.bounds.iter()).any(|bd| {
            matches!(bd[i], PartitionBound::Value(_))
                || !crate::partition::range_bounds::is_infinite(&bd[i])
                    && matches!(bd[i], PartitionBound::Text(_)) != text
        });
        (!other_kind).then_some((i, op, b))
    }

    /// The regions where the first key columns, taken together, compare
    /// to `values` by `op`. A region is compared by its first and last
    /// bound on as many columns as `values` has; a bound that agrees with
    /// `values` on all of them may border rows that match, so the region
    /// stays unless the comparison is strict, covers every key column, or
    /// is an equality whose last column the upper bound follows with
    /// MINVALUE: no row with those values is below it.
    fn step(&self, (op, values): &(Op, Vec<PartitionBound>)) -> Kept {
        let full = values.len() == self.keys.len();
        let min_next =
            |b: &[PartitionBound]| b.get(values.len()) == Some(&PartitionBound::MinValue);
        let regions = (0..self.owner.len())
            .filter(|r| {
                let start = r.checked_sub(1).map(|i| &self.bounds[i][..]);
                let end = self.bounds.get(*r).map(|b| &b[..]);
                let below = match (op, end.map(|e| (e, prefix_cmp(e, values)))) {
                    (Op::Eq, Some((e, Ordering::Equal))) => full || min_next(e),
                    (Op::Ge, Some((_, Ordering::Equal))) => full,
                    (Op::Gt, Some((_, Ordering::Equal))) => true,
                    (Op::Ge | Op::Eq | Op::Gt, Some((_, o))) => o == Ordering::Less,
                    _ => false,
                };
                let above = match (op, start.map(|s| (s, prefix_cmp(s, values)))) {
                    (Op::Lt, Some((_, Ordering::Equal))) => true,
                    (Op::Le | Op::Eq | Op::Lt, Some((_, o))) => o == Ordering::Greater,
                    _ => false,
                };
                !below && !above
            })
            .collect();
        Kept {
            regions,
            default: !full,
        }
    }
}

/// `bound` against `values` on the first `values.len()` columns; an infinity there decides.
fn prefix_cmp(bound: &[PartitionBound], values: &[PartitionBound]) -> Ordering {
    cmp_bounds(&bound[..values.len()], values).0
}

/// `k` intersected with what `result` kept so far.
fn meet(k: Kept, result: &mut Option<Kept>) {
    *result = Some(match result.take() {
        None => k,
        Some(r) => Kept {
            regions: r.regions.intersection(&k.regions).copied().collect(),
            default: r.default && k.default,
        },
    });
}

fn flip(op: Op) -> Op {
    match op {
        Op::Lt => Op::Gt,
        Op::Le => Op::Ge,
        Op::Ge => Op::Le,
        Op::Gt => Op::Lt,
        Op::Eq => Op::Eq,
    }
}

fn flatten_and<'e>(e: &'e Expr, out: &mut Vec<&'e Expr>) {
    match e {
        Expr::Binary {
            lhs,
            op: BinOp::And,
            rhs,
        } => {
            flatten_and(lhs, out);
            flatten_and(rhs, out);
        }
        other => out.push(other),
    }
}

/// The steps the key columns' comparisons give: each comparison on a
/// column, behind every combination of earlier columns' comparisons that
/// may lead it (`=`, or the same direction not strict).
fn steps(clauses: &[Vec<(Op, PartitionBound)>]) -> Vec<(Op, Vec<PartitionBound>)> {
    let mut usable = 0;
    for c in clauses {
        if c.is_empty() {
            break;
        }
        usable += 1;
        if c.iter().any(|(op, _)| matches!(op, Op::Lt | Op::Gt)) {
            break;
        }
    }
    let mut out = Vec::new();
    for k in 0..usable {
        for (op, b) in &clauses[k] {
            let leads = |o: Op| {
                o == Op::Eq
                    || (matches!(op, Op::Lt | Op::Le) && o == Op::Le)
                    || (matches!(op, Op::Gt | Op::Ge) && o == Op::Ge)
            };
            let mut prefixes: Vec<Vec<PartitionBound>> = alloc::vec![Vec::new()];
            for earlier in &clauses[..k] {
                let options: Vec<&PartitionBound> = (earlier.iter())
                    .filter(|(o, _)| leads(*o))
                    .map(|(_, v)| v)
                    .collect();
                prefixes = (prefixes.iter())
                    .flat_map(|p| {
                        options.iter().map(move |v| {
                            let mut q = p.clone();
                            q.push((*v).clone());
                            q
                        })
                    })
                    .collect();
            }
            for mut p in prefixes {
                p.push(b.clone());
                out.push((*op, p));
            }
        }
    }
    out
}
