//! A column definition in CREATE TABLE and ALTER TABLE: its name, its type
//! and the constraints after it, in any order, a REFERENCES among them.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{ColumnConstraintNames, ColumnDef, ForeignKeyConstraint};
use crate::lexer::Token;

impl Parser {
    /// A column definition and the foreign keys its REFERENCES clauses
    /// declare, each normalised into table-level shape (its one column and
    /// the parent's) so the engine sees one constraint list. Constraints may
    /// follow a REFERENCES as they may precede it.
    pub(super) fn parse_column_def_with_fk(
        &mut self,
    ) -> Result<(ColumnDef, Vec<ForeignKeyConstraint>), ParseError> {
        let (mut col, mut seen) = self.parse_column_head()?;
        let mut fks = Vec::new();
        loop {
            self.parse_column_constraints(&mut col, &mut seen)?;
            // a name before REFERENCES is the foreign key's, which PG reports
            // in violations and `SET CONSTRAINTS` matches
            let name = if matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("constraint"))
            {
                self.advance();
                Some(self.expect_ident_like()?)
            } else {
                None
            };
            if !matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("references")) {
                return Ok((col, fks));
            }
            let (
                parent_table,
                parent_columns,
                on_delete,
                on_update,
                match_type,
                deferrable,
                initially_deferred,
            ) = self.parse_references_tail()?;
            fks.push(ForeignKeyConstraint {
                name,
                columns: alloc::vec![col.name.clone()],
                parent_table,
                parent_columns,
                on_delete,
                on_update,
                match_type,
                deferrable,
                initially_deferred,
                not_valid: false,
            });
        }
    }

    /// The column's name and type, with no constraint yet; whether NULL or
    /// NOT NULL has been said, which the type itself can (`serial`).
    fn parse_column_head(&mut self) -> Result<(ColumnDef, bool), ParseError> {
        // v7.20 — PG reserves the table-constraint keywords, so a
        // BARE `UNIQUE` / `PRIMARY` / … in column position is a
        // malformed constraint clause (e.g. `UNIQUE a` missing its
        // parens), not a column named "unique". Since v7.17's
        // unknown-type leniency (`user_type_ref`) such a clause
        // would otherwise parse as a column with a user-defined
        // type — silently accepting invalid DDL. Quoted
        // identifiers ("unique" / `unique`) remain valid names.
        if let Token::Ident(s) = self.peek()
            && [
                "unique",
                "primary",
                "foreign",
                "constraint",
                "check",
                "references",
                "exclude",
            ]
            .iter()
            .any(|kw| s.eq_ignore_ascii_case(kw))
        {
            return Err(self.err(alloc::format!(
                "unexpected reserved keyword '{s}' at start of column definition \
                 (malformed table constraint?)"
            )));
        }
        let name_tok = self.pos;
        let name = self.expect_ident_like()?;
        // v7.39.3 — MySQL 9.7.2 reports a column by the SPELLING it was
        // declared with: `MyCol` stays `MyCol` in SHOW COLUMNS, in
        // information_schema, and in SHOW CREATE (measured). SPG folded
        // an unquoted name, so a table restored from a dump reported
        // names the application had never written.
        //
        // The written form comes back from the source span, which only
        // the MySQL dialect keeps. The span runs to the START of the
        // next token, so a comment or unusual spacing between them
        // arrives with it — hence the check that what came back is the
        // same identifier. It is not decoration: without it,
        // `CREATE TABLE t (MyCol /* c */ INT)` names the column
        // `MyCol /* c */`.
        let name = self
            .source_span(name_tok, name_tok)
            .map(|raw| raw.trim().trim_matches('`').trim_matches('"'))
            .filter(|raw| raw.eq_ignore_ascii_case(&name))
            .map_or(name, alloc::string::String::from);
        let (
            ty,
            implied_auto_increment,
            implied_not_null,
            user_type_ref,
            collation,
            collation_explicit,
            collation_name,
            is_unsigned,
            inline_enum_variants,
            inline_set_variants,
            mysql_int_width,
            mysql_fsp,
            mysql_declared_timestamp,
            mysql_float_md,
        ) = self.parse_type_with_implied_flags()?;
        let time_precision = self.time_precision.take();
        let elem_len = self.elem_len.take();
        let col = ColumnDef {
            name,
            ty,
            nullable: !implied_not_null,
            default: None,
            auto_increment: implied_auto_increment,
            is_primary_key: false,
            is_unique: false,
            unique_nulls_not_distinct: false,
            constraint_deferrable: false,
            constraint_initially_deferred: false,
            check: None,
            check_no_inherit: false,
            constraint_names: ColumnConstraintNames::default(),
            user_type_ref,
            on_update_runtime: None,
            collation,
            collation_explicit,
            collation_name,
            is_unsigned,
            inline_enum_variants,
            inline_set_variants,
            generated_stored_expr: None,
            identity: None,
            identity_options: None,
            mysql_int_width,
            mysql_fsp,
            time_precision,
            elem_len,
            mysql_declared_timestamp,
            mysql_float_md,
        };
        Ok((col, implied_not_null))
    }

    /// The constraints up to the next REFERENCES or the end of the column:
    /// `DEFAULT`, `NOT NULL` / `NULL`, `AUTO_INCREMENT`, the generated and
    /// identity forms, `PRIMARY KEY`, `UNIQUE`, `CHECK`, `[NOT] DEFERRABLE`,
    /// each optionally named by `CONSTRAINT name`.
    fn parse_column_constraints(
        &mut self,
        col: &mut ColumnDef,
        seen: &mut bool,
    ) -> Result<(), ParseError> {
        let mut pending_name: Option<String> = None;
        loop {
            // `CONSTRAINT name` names the constraint the next arm parses
            if matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("constraint")) {
                // v7.39 (round 308, V29) — a name on an inline
                // REFERENCES belongs to the FOREIGN KEY, and the caller
                // (`parse_column_def_with_fk`) is what builds it, so
                // leave the whole clause for it. Dropping the name here
                // is what made `CONSTRAINT fk_a REFERENCES …` come back
                // as the synthesised `c_pid_fkey` — which then could
                // not be matched by `SET CONSTRAINTS fk_a`. Peek only:
                // `advance()` takes tokens by `mem::replace`, so there
                // is no rewinding once consumed.
                if matches!(
                    self.tokens.get(self.pos + 2),
                    Some(Token::Ident(s)) if s.eq_ignore_ascii_case("references")
                ) {
                    return Ok(());
                }
                self.advance();
                pending_name = Some(self.expect_ident_like()?);
                continue;
            }
            if matches!(self.peek(), Token::As) {
                self.parse_short_generated(col)?;
                continue;
            }
            if matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("generated")) {
                self.parse_generated_column(col)?;
                continue;
            }
            // the "ON" of MySQL's `ON UPDATE` is not reserved; peek before consuming
            if matches!(self.peek(), Token::On)
                && matches!(self.tokens.get(self.pos + 1), Some(Token::Ident(s)) if s.eq_ignore_ascii_case("update"))
            {
                self.parse_on_update_now(col)?;
                continue;
            }
            if matches!(self.peek(), Token::Default) {
                if col.default.is_some() {
                    return Err(self.err("DEFAULT specified twice".into()));
                }
                self.advance();
                col.default = Some(self.parse_expr(0)?);
                continue;
            }
            // `NOT DEFERRABLE` also opens with NOT, so it is looked ahead for
            if matches!(self.peek(), Token::Not)
                && matches!(self.tokens.get(self.pos + 1), Some(Token::Ident(s)) if s.eq_ignore_ascii_case("deferrable"))
            {
                // NOT DEFERRABLE — explicit immediate; nothing to carry.
                self.consume_optional_deferrable_clauses()?;
                continue;
            }
            if matches!(self.peek(), Token::Not) {
                if *seen {
                    return Err(self.err("NOT NULL specified twice".into()));
                }
                self.advance();
                if !matches!(self.peek(), Token::Null) {
                    return Err(self.err(format!(
                        "expected NULL after NOT in column def, got {:?}",
                        self.peek()
                    )));
                }
                self.advance();
                col.nullable = false;
                *seen = true;
                col.constraint_names.not_null =
                    pending_name.take().or(col.constraint_names.not_null.take());
                col.constraint_names.not_null_no_inherit = self.parse_no_inherit_suffix();
                continue;
            }
            // a bare `NULL` marks the column nullable (mysqldump writes it)
            if matches!(self.peek(), Token::Null) {
                if *seen && !col.nullable {
                    // v7.39 (round 761, F31 tranche 2 #31) — PG's
                    // sentence, PG18-measured (the table name is the
                    // caller's; the column half is exact).
                    return Err(self.err(alloc::format!(
                        "conflicting NULL/NOT NULL declarations for column \"{}\"",
                        col.name
                    )));
                }
                self.advance();
                col.nullable = true;
                *seen = true;
                continue;
            }
            // `AUTO_INCREMENT` or its abbreviated form `AUTOINCREMENT`
            // arrives as a bare Ident. Match either, case-insensitive.
            if let Token::Ident(s) = self.peek()
                && (s.eq_ignore_ascii_case("auto_increment")
                    || s.eq_ignore_ascii_case("autoincrement"))
            {
                if col.auto_increment {
                    return Err(self.err("AUTO_INCREMENT specified twice".into()));
                }
                self.advance();
                col.auto_increment = true;
                continue;
            }
            // v7.9.13 — inline `PRIMARY KEY` column constraint
            // (mailrs F1). Implies `NOT NULL`. The engine creates
            // a BTree index for the PK column at CREATE TABLE time
            // so FK parent-side index lookups resolve.
            // v7.39 (round 621) — `[NOT] DEFERRABLE [INITIALLY {DEFERRED |
            // IMMEDIATE}]` after an inline PK / UNIQUE / REFERENCES. Every
            // spelling was a parse error, so a pg_dump carrying one stopped
            // mid-restore. The clauses are consumed by the same helper the FK
            // path has used since round 288 and recorded nowhere: SPG enforces
            // the constraint IMMEDIATELY either way, which fails earlier than
            // PG inside a transaction that violates-then-repairs — a refusal,
            // not a wrong answer. True deferral is the open remainder of F08.
            if matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("deferrable") || s.eq_ignore_ascii_case("initially"))
                || (matches!(self.peek(), Token::Not)
                    && matches!(self.tokens.get(self.pos + 1), Some(Token::Ident(s)) if s.eq_ignore_ascii_case("deferrable")))
            {
                // v7.39 (round 711) — CARRIED now (the storing half of
                // F08); round 621 only consumed.
                let (d, idef) = self.consume_deferrable_clauses_timed()?;
                col.constraint_deferrable |= d;
                col.constraint_initially_deferred |= idef;
                continue;
            }
            if matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("primary")) {
                self.parse_inline_primary_key(col, seen, &mut pending_name)?;
                continue;
            }
            if matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("unique")) {
                self.parse_inline_unique(col, &mut pending_name)?;
                continue;
            }
            if matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("check")) {
                self.parse_inline_check(col, &mut pending_name)?;
                continue;
            }
            return Ok(());
        }
    }
}
