//! A WITH query PostgreSQL 18.6 reads in place rather than running first:
//! a SELECT that does not read itself, not written MATERIALIZED, read once
//! or written NOT MATERIALIZED, and calling nothing volatile. Read in place, only the
//! rows and columns the query asks for are computed, so `WITH c AS
//! (SELECT 1/0 x) SELECT 1 WHERE EXISTS (SELECT * FROM c)` is 1.

use alloc::boxed::Box;
use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CteBody, Expr, SelectStatement, TableRef};
use spg_storage::Catalog;

use crate::dml::with_scope::{Meant, free_names, reads, same};

/// Each SELECT in `s`, `s` first: its WITH queries, FROM items, set
/// operations and the subqueries of its expressions.
fn each_select(s: &mut SelectStatement, f: &mut dyn FnMut(&mut SelectStatement)) {
    f(s);
    for c in &mut s.ctes {
        if let CteBody::Select(b) = &mut c.body {
            each_select(b, f);
        }
    }
    if let Some(from) = &mut s.from {
        let items =
            core::iter::once(&mut from.primary).chain(from.joins.iter_mut().map(|j| &mut j.table));
        for t in items {
            if let Some(q) = t.lateral_subquery.as_deref_mut() {
                each_select(q, f);
            }
        }
    }
    for (_, peer) in &mut s.unions {
        each_select(peer, f);
    }
    let _ = crate::substitute::walk_select_exprs_mut(s, &mut |e: &mut Expr| {
        e.for_each_subquery_mut(&mut |q| {
            each_select(q, f);
            Ok(())
        })
    });
}

/// The FROM items of `s` that name the WITH query `name`.
fn refs_in<'a>(s: &'a mut SelectStatement, name: &str) -> impl Iterator<Item = &'a mut TableRef> {
    let from = s.from.as_mut();
    let items = from.into_iter().flat_map(|f| {
        core::iter::once(&mut f.primary).chain(f.joins.iter_mut().map(|j| &mut j.table))
    });
    items.filter(move |t| t.names_a_relation() && !t.qualified && t.name.eq_ignore_ascii_case(name))
}

/// Whether a SELECT in `body` locks the rows it reads.
fn locks(body: &mut SelectStatement) -> bool {
    let mut any = false;
    each_select(body, &mut |q| any |= q.locking.is_some());
    any
}

/// Whether `body` calls a function that is not immutable or stable.
fn volatile(cat: &Catalog, body: &SelectStatement) -> bool {
    use spg_sql::lexer::Token;
    let tokens = spg_sql::lexer::tokenize(&alloc::format!("{body}")).unwrap_or_default();
    tokens.windows(2).any(|w| match w {
        [Token::Ident(f), Token::LParen] => {
            crate::mutable_builtins::is_mutable_builtin(f)
                || cat
                    .functions_on_path(f)
                    .iter()
                    .any(|d| d.volatility == spg_storage::FN_VOLATILE)
        }
        _ => false,
    })
}

/// The WITH queries of `s` a name would change its meaning by: one before it
/// reads the relation of its name, or it reads that of one after it.
fn read_past(s: &mut SelectStatement, mysql: bool) -> Vec<String> {
    let mut past = Vec::new();
    if s.ctes.len() < 2 || s.ctes[0].recursive {
        return past;
    }
    // none is after the last
    for i in 0..s.ctes.len() - 1 {
        let mut read: BTreeSet<String> = BTreeSet::new();
        if s.ctes[i].body.is_modifying() {
            free_names(&mut s.ctes[i].body, mysql, &mut read);
        }
        let c = &s.ctes[i];
        let Some(body) = c.body.as_select() else {
            for later in &s.ctes[i + 1..] {
                if read.iter().any(|n| same(n, &later.name, mysql)) {
                    past.push(later.name.clone());
                }
            }
            continue;
        };
        each_select(&mut body.clone(), &mut |q| {
            let from = q.from.iter();
            let items = from
                .flat_map(|f| core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)));
            let named = items.filter(|t| t.names_a_relation() && !t.qualified);
            read.extend(named.map(|t| t.name.to_ascii_lowercase()));
        });
        for later in &s.ctes[i + 1..] {
            if read.contains(&later.name.to_ascii_lowercase()) {
                past.extend([c.name.clone(), later.name.clone()]);
            }
        }
    }
    past
}

/// Where a WITH query is read: all that is written as its name, or the
/// references at these addresses.
enum Places {
    All,
    These(BTreeSet<usize>),
}

/// The references of `s`, which is without the query `name` of the body
/// `own`, that are to be the query itself: by their addresses, or all that
/// are written so. None where it has to stay in its list. `places` references
/// are written so in a SELECT, `count` of them where a derived table's are
/// come to twice.
///
/// A query that writes has a list of its own, which may answer for the name
/// or for one the body reads, and reads what no SELECT in it holds: its FROM,
/// USING or source. A name that means a query not there yet stays taken, and
/// the statement is refused: it would read a table of the name.
///
/// One written NOT MATERIALIZED is read in place wherever a SELECT does, and
/// also stays in the list for what else reads it.
fn read_at(
    s: &mut SelectStatement,
    name: &str,
    own: &mut SelectStatement,
    mysql: bool,
    (places, count, often): (usize, usize, bool),
) -> Option<Places> {
    let (mut outer, mut others, mut ahead) = (0, 0, false);
    let mut around = BTreeSet::new();
    reads(s, name, mysql, &mut |_, meant, bound| match meant {
        Meant::Outside => {
            outer += 1;
            around.extend(bound.iter().map(|(n, _)| n.clone()));
        }
        Meant::Inside => others += 1,
        Meant::Ahead => ahead = true,
    });
    if ahead {
        return None;
    }
    if !around.is_empty() {
        let mut read = BTreeSet::new();
        free_names(own, mysql, &mut read);
        if (around.iter()).any(|n| read.iter().any(|r| same(r, n, mysql))) {
            return None;
        }
    }
    // each place is a reference the walk comes to: equal numbers, equal sets
    if others == 0 && outer == places {
        return (often || count == 1).then_some(Places::All);
    }
    let mut mean_it = BTreeSet::new();
    reads(s, name, mysql, &mut |at, meant, _| {
        if meant == Meant::Outside {
            mean_it.insert(at);
        }
    });
    let (mut touched, mut count) = (BTreeSet::new(), 0);
    each_select(s, &mut |q| {
        let at = refs_in(q, name).map(|t| core::ptr::from_ref(t).addr());
        for at in at.filter(|at| mean_it.contains(at)) {
            count += 1;
            touched.insert(at);
        }
    });
    (often || (touched == mean_it && count == 1)).then_some(Places::These(mean_it))
}

/// Read in place each WITH query of `s` PostgreSQL would. A `mysql` session
/// compares their names in any case.
pub(super) fn inline_ctes(cat: &Catalog, s: &mut SelectStatement, mysql: bool) {
    let past = read_past(s, mysql);
    let writes = s.ctes.iter().any(|c| c.body.as_select().is_none());
    let mut i = 0;
    while i < s.ctes.len() {
        let c = &s.ctes[i];
        let CteBody::Select(body) = &c.body else {
            i += 1;
            continue;
        };
        let _ = body;
        let name = c.name.clone();
        // its references, and the WITH queries of the name: another one hides it
        let (mut count, mut declared) = (0, 0);
        // a derived table's subqueries are come to twice, each of their items has one address
        let mut places = Vec::new();
        each_select(s, &mut |q| {
            for t in refs_in(q, &name) {
                count += 1;
                let place = core::ptr::from_ref(t).addr();
                if writes && !places.contains(&place) {
                    places.push(place);
                }
            }
            declared += q
                .ctes
                .iter()
                .filter(|o| o.name.eq_ignore_ascii_case(&name))
                .count();
        });
        let c = &s.ctes[i];
        let body = match &c.body {
            CteBody::Select(b) => b,
            _ => unreachable!("matched above"),
        };
        // RECURSIVE is said of the whole WITH; a query that reads itself is run first
        let mut own = body.clone();
        let mut reads_itself = 0;
        each_select(&mut own, &mut |q| reads_itself += refs_in(q, &name).count());
        if writes && c.recursive {
            // also where no SELECT shows it; without RECURSIVE the name is a relation's there
            reads(&mut own, &name, mysql, &mut |_, meant, _| {
                reads_itself += usize::from(meant == Meant::Outside);
            });
        }
        let often = c.materialized == Some(false);
        let inline = reads_itself == 0
            && !past.contains(&name)
            && c.materialized != Some(true)
            && (often || count == 1 || (writes && count > 1))
            && declared == 1
            && !locks(&mut own)
            && !volatile(cat, body);
        if !inline {
            i += 1;
            continue;
        }
        let c = s.ctes.remove(i);
        let (mut at, mut stays) = (None, None);
        if writes {
            let Some(mean_it) = read_at(s, &name, &mut own, mysql, (places.len(), count, often))
            else {
                s.ctes.insert(i, c);
                i += 1;
                continue;
            };
            if let Places::These(places) = mean_it {
                at = Some(places);
            }
            if often && at.is_some() {
                stays = Some(c.clone());
            }
        }
        let CteBody::Select(body) = c.body else {
            unreachable!("matched above")
        };
        let columns = c.column_overrides;
        each_select(s, &mut |q| {
            for t in refs_in(q, &name) {
                let here = core::ptr::from_ref(&*t).addr();
                if at.as_ref().is_some_and(|at| !at.contains(&here)) {
                    continue;
                }
                // under its own name still, so a reference past an alias is told it is hidden
                let alias = t.alias.clone().unwrap_or_else(|| String::from(&*name));
                *t = TableRef {
                    name: String::from(&*name),
                    alias: Some(alias),
                    lateral_subquery: Some(Box::new(body.clone())),
                    unnest_column_aliases: columns.clone(),
                    ..TableRef::default()
                };
            }
        });
        // what nothing reads any more does not run
        if let Some(c) = stays {
            s.ctes.insert(i, c);
            i += 1;
        }
    }
}
