//! What a PL/pgSQL body's statements are, at any depth.

use spg_sql::ast::{MaintainKind, PlPgSqlStmt, PlPgSqlStmtKind, Statement};

/// Whether a body writes: an INSERT, UPDATE, DELETE, MERGE or TRUNCATE it
/// runs (with RETURNING … INTO, or as `RETURN QUERY` of what it returns,
/// too), CLUSTER, or a CALL or EXECUTE, which may.
pub(crate) fn body_writes(block: &spg_sql::ast::PlPgSqlBlock) -> bool {
    block_any(block, &|k| {
        let returned = matches!(k, PlPgSqlStmtKind::ReturnQuery(q)
            if q.ctes.iter().any(|c| c.body.is_modifying()));
        let into = returned || matches!(k, PlPgSqlStmtKind::DmlInto { .. });
        let cursor = matches!(
            k,
            PlPgSqlStmtKind::Cursor(_) | PlPgSqlStmtKind::ForCursor { .. }
        );
        let written = matches!(k, PlPgSqlStmtKind::ForQuery { query, .. }
            if !matches!(&**query, Statement::Select(s) if s.ctes.iter().all(|c| !c.body.is_modifying())))
            || matches!(k, PlPgSqlStmtKind::ForExecute { .. });
        into || cursor
            || written
            || matches!(k, PlPgSqlStmtKind::ExecuteDynamic { .. })
            || matches!(k, PlPgSqlStmtKind::EmbeddedSql(st) if matches!(
                **st,
                Statement::Insert(_)
                    | Statement::Update(_)
                    | Statement::Delete(_)
                    | Statement::Merge(_)
                    | Statement::Truncate { .. }
                    | Statement::Maintain {
                        kind: MaintainKind::Whole | MaintainKind::ClusterRelation,
                        ..
                    }
                    | Statement::Call { .. }
                    | Statement::SetParameter { .. }
                    | Statement::SetParameterList(_)
                    | Statement::ResetParameter(_)
            ))
    })
}

/// Whether `text` calls `set_config`, which changes the session.
pub(crate) fn names_set_config(text: &str) -> bool {
    use spg_sql::lexer::Token;
    let Ok(tokens) = spg_sql::lexer::tokenize_stored(text) else {
        return false;
    };
    tokens.windows(2).any(
        |w| matches!(w, [Token::Ident(f), Token::LParen] if f.eq_ignore_ascii_case("set_config")),
    )
}

/// Whether any statement of `block`, at any depth, is one `f` names.
pub(crate) fn block_any(
    block: &spg_sql::ast::PlPgSqlBlock,
    f: &dyn Fn(&PlPgSqlStmtKind) -> bool,
) -> bool {
    fn any(stmts: &[PlPgSqlStmt], f: &dyn Fn(&PlPgSqlStmtKind) -> bool) -> bool {
        stmts.iter().any(|s| {
            f(&s.kind)
                || match &s.kind {
                    PlPgSqlStmtKind::Block(b) => block_any(b, f),
                    PlPgSqlStmtKind::If {
                        branches,
                        else_branch,
                    } => branches.iter().any(|(_, b)| any(b, f)) || any(else_branch, f),
                    PlPgSqlStmtKind::Case {
                        branches,
                        else_branch,
                        ..
                    } => {
                        branches.iter().any(|(_, b)| any(b, f))
                            || else_branch.as_deref().is_some_and(|b| any(b, f))
                    }
                    PlPgSqlStmtKind::While { body, .. }
                    | PlPgSqlStmtKind::ForRange { body, .. }
                    | PlPgSqlStmtKind::Loop { body, .. }
                    | PlPgSqlStmtKind::ForEach { body, .. }
                    | PlPgSqlStmtKind::ForQuery { body, .. }
                    | PlPgSqlStmtKind::ForCursor { body, .. }
                    | PlPgSqlStmtKind::ForExecute { body, .. } => any(body, f),
                    _ => false,
                }
        })
    }
    any(&block.statements, f) || block.exception_handlers.iter().any(|h| any(&h.body, f))
}
