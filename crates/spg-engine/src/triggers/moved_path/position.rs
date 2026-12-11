//! Where a statement is in a PL/pgSQL body: the list it is in and its
//! index there, at each statement that holds it. A body read again by
//! other type names has the same shape, so the same position names the
//! same statement in it.

use alloc::string::String;
use alloc::vec::Vec;
use core::mem::discriminant;

use spg_sql::ast::{PlPgSqlBlock, PlPgSqlStmt, PlPgSqlStmtKind as K};

/// At each level, which of the holder's statement lists and the index in it.
pub(crate) type Position = Vec<(usize, usize)>;

/// What holds statements: a block, or a statement with lists of them.
#[derive(Clone, Copy)]
enum Holder<'a> {
    Block(&'a PlPgSqlBlock),
    Stmt(&'a PlPgSqlStmt),
}

impl<'a> Holder<'a> {
    /// The `n`th list of statements this holds, in a fixed order: a
    /// block's statements then each handler's, each branch then the ELSE,
    /// a loop's body.
    fn list(self, n: usize) -> Option<&'a [PlPgSqlStmt]> {
        let kind = match self {
            Self::Block(b) => return block_list(b, n),
            Self::Stmt(s) => &s.kind,
        };
        match kind {
            K::Block(b) => block_list(b, n),
            K::If {
                branches,
                else_branch,
            } => match branches.get(n) {
                Some((_, body)) => Some(body),
                None => (n == branches.len()).then_some(else_branch.as_slice()),
            },
            K::Case {
                branches,
                else_branch,
                ..
            } => match branches.get(n) {
                Some((_, body)) => Some(body),
                None if n == branches.len() => else_branch.as_deref(),
                None => None,
            },
            K::While { body, .. }
            | K::ForRange { body, .. }
            | K::ForEach { body, .. }
            | K::Loop { body, .. }
            | K::ForQuery { body, .. }
            | K::ForCursor { body, .. }
            | K::ForExecute { body, .. } => (n == 0).then_some(body.as_slice()),
            K::Assign { .. }
            | K::SelectInto { .. }
            | K::DmlInto { .. }
            | K::Return(_)
            | K::ReturnNext(_)
            | K::ReturnNextOut
            | K::ReturnQuery(_)
            | K::ReturnQueryExecute { .. }
            | K::Raise { .. }
            | K::EmbeddedSql(_)
            | K::GetDiagnostics { .. }
            | K::Assert { .. }
            | K::Exit { .. }
            | K::Continue { .. }
            | K::ExecuteDynamic { .. }
            | K::Cursor(_) => None,
        }
    }

    /// The position of `target` under this, found by its address.
    fn find(self, target: &PlPgSqlStmt, at: &mut Position) -> bool {
        let mut n = 0;
        while let Some(list) = self.list(n) {
            for (i, s) in list.iter().enumerate() {
                at.push((n, i));
                if core::ptr::eq(s, target) || Holder::Stmt(s).find(target, at) {
                    return true;
                }
                at.pop();
            }
            n += 1;
        }
        false
    }
}

fn block_list(b: &PlPgSqlBlock, n: usize) -> Option<&[PlPgSqlStmt]> {
    match n.checked_sub(1) {
        None => Some(&b.statements),
        Some(h) => b.exception_handlers.get(h).map(|h| h.body.as_slice()),
    }
}

/// Where `target` is in `body`, if it is there.
pub(crate) fn find(body: &PlPgSqlBlock, target: &PlPgSqlStmt) -> Option<Position> {
    let mut at = Vec::new();
    Holder::Block(body).find(target, &mut at).then_some(at)
}

/// The statement at `at` in `body`.
pub(crate) fn at<'a>(body: &'a PlPgSqlBlock, at: &[(usize, usize)]) -> Option<&'a PlPgSqlStmt> {
    let mut holder = Holder::Block(body);
    let mut found = None;
    for &(n, i) in at {
        let s = holder.list(n)?.get(i)?;
        holder = Holder::Stmt(s);
        found = Some(s);
    }
    found
}

/// Whether `from` and `to` hold the same kinds of statement, in lists of
/// the same lengths, down to `at`: an error naming the first place they
/// differ.
pub(crate) fn same_shape(
    from: &PlPgSqlBlock,
    to: &PlPgSqlBlock,
    at: &[(usize, usize)],
) -> Result<(), String> {
    let (mut a, mut b) = (Holder::Block(from), Holder::Block(to));
    for (depth, &(n, i)) in at.iter().enumerate() {
        let (la, lb) = (a.list(n), b.list(n));
        let differs = || alloc::format!("the body reads again in another shape at depth {depth}");
        let (Some(la), Some(lb)) = (la, lb) else {
            return Err(differs());
        };
        let (Some(sa), Some(sb)) = (la.get(i), lb.get(i)) else {
            return Err(differs());
        };
        if la.len() != lb.len() || discriminant(&sa.kind) != discriminant(&sb.kind) {
            return Err(differs());
        }
        (a, b) = (Holder::Stmt(sa), Holder::Stmt(sb));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(src: &str) -> PlPgSqlBlock {
        spg_sql::parse_function_body(src).expect("parses")
    }

    #[test]
    fn a_position_names_the_same_statement_in_a_body_read_again() {
        let src = "DECLARE c CURSOR FOR SELECT 1; BEGIN \
            IF true THEN NULL; ELSE LOOP EXIT; END LOOP; END IF; \
            CASE WHEN true THEN NULL; ELSE BEGIN OPEN c; EXCEPTION WHEN others THEN CLOSE c; END; END CASE; \
            WHILE false LOOP FOR i IN 1..2 LOOP RAISE NOTICE 'x'; END LOOP; END LOOP; END";
        let (a, b) = (body(src), body(src));
        let mut seen = 0;
        let mut check = |s: &PlPgSqlStmt| {
            let at_a = find(&a, s).expect("found");
            assert_eq!(same_shape(&a, &b, &at_a), Ok(()));
            let t = at(&b, &at_a).expect("there");
            assert_eq!(t, s);
            seen += 1;
        };
        // every statement, nested ones too, by walking positions
        let mut stack: Vec<&PlPgSqlStmt> = a.statements.iter().collect();
        while let Some(s) = stack.pop() {
            check(s);
            let mut n = 0;
            while let Some(list) = Holder::Stmt(s).list(n) {
                stack.extend(list);
                n += 1;
            }
        }
        assert_eq!(seen, 12);
    }

    #[test]
    fn another_shape_is_an_error() {
        let a = body("BEGIN IF true THEN NULL; END IF; END");
        let b = body("BEGIN LOOP EXIT; END LOOP; END");
        let at_a = find(&a, &a.statements[0]).expect("found");
        assert!(same_shape(&a, &b, &at_a).is_err());
    }
}
