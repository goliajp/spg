//! INSERT, UPDATE and DELETE printed back as SQL that runs as the same
//! statement: a bound statement is executed, and logged, as this text.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::fmt;

use super::table_ref_display::write_target;
use super::{
    DeleteStatement, DmlOrderLimit, Expr, InsertStatement, Overriding, SelectItem,
    UpdateFromSources, UpdateStatement, WrittenDml, fmt_with_clause, quote_ident, write_returning,
};

impl WrittenDml {
    /// A DELETE's RETURNING as written, kept for PG's form only.
    pub(crate) fn returning(pg: bool, returning: &Option<Vec<SelectItem>>) -> Option<Box<Self>> {
        pg.then(|| {
            Box::new(Self {
                assignments: Vec::new(),
                returning: returning.clone(),
            })
        })
    }
}

impl fmt::Display for InsertStatement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // every part a bound statement's text carries to its execution
        fmt_with_clause(&self.ctes, f)?;
        f.write_str(if self.mysql_ignore {
            "INSERT IGNORE INTO "
        } else {
            "INSERT INTO "
        })?;
        let alias = self.alias.as_deref();
        write_target(f, &self.table, self.table_qualified, false, alias)?;
        // no column and one empty row: DEFAULT VALUES, which both dialects read
        if self.columns.as_ref().is_some_and(Vec::is_empty)
            && matches!(self.rows.as_slice(), [r] if r.is_empty())
        {
            f.write_str(" DEFAULT VALUES")?;
            if let Some(oc) = &self.on_conflict {
                write!(f, " {oc}")?;
            }
            return write_returning(self.returning.as_deref(), f);
        }
        if let Some(cols) = &self.columns {
            f.write_str(" (")?;
            for (i, c) in cols.iter().enumerate() {
                if i > 0 {
                    f.write_str(", ")?;
                }
                f.write_str(&quote_ident(c))?;
            }
            f.write_str(")")?;
        }
        f.write_str(match self.overriding {
            Overriding::None => "",
            Overriding::System => " OVERRIDING SYSTEM VALUE",
            Overriding::User => " OVERRIDING USER VALUE",
        })?;
        // v7.13.0 — INSERT…SELECT renders as `... SELECT …`,
        // skipping the VALUES list (mailrs round-5 G4).
        if let Some(sel) = &self.select_source {
            write!(f, " {sel}")?;
        } else {
            f.write_str(" VALUES ")?;
            for (ri, row) in self.rows.iter().enumerate() {
                if ri > 0 {
                    f.write_str(", ")?;
                }
                f.write_str("(")?;
                for (i, v) in row.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{v}")?;
                }
                f.write_str(")")?;
            }
        }
        // v7.30.1 (mailrs round-24) — ON CONFLICT must survive the
        // Display round trip: WAL persistence renders the bind-final
        // AST through this impl, and a replayed bare INSERT turns a
        // legal upsert no-op into a UNIQUE violation that refuses to
        // open the catalog.
        if let Some(oc) = &self.on_conflict {
            write!(f, " {oc}")?;
        }
        write_returning(self.returning.as_deref(), f)?;
        Ok(())
    }
}

impl fmt::Display for UpdateStatement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt_with_clause(&self.ctes, f)?;
        f.write_str(if self.mysql_ignore {
            "UPDATE IGNORE "
        } else {
            "UPDATE "
        })?;
        let alias = self.alias.as_deref();
        write_target(f, &self.table, self.table_qualified, self.only, alias)?;
        // `… FROM src` as written: the lowering leaves an unqualified name
        // for the engine to resolve against the sources this text carries
        let written =
            (self.from_sources.as_deref()).and_then(|src| src.written.as_deref().map(|w| (src, w)));
        let assignments = written.map_or(&self.assignments, |(_, w)| &w.assignments);
        f.write_str(" SET ")?;
        for (i, (col, expr)) in assignments.iter().enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            write!(f, "{} = {expr}", quote_ident(col))?;
        }
        match written {
            Some((src, _)) => write_sources(f, " FROM ", src)?,
            None => write_where(f, self.where_.as_ref())?,
        }
        write_order_limit(f, self.order_limit.as_deref())?;
        let returning = written.map_or(self.returning.as_deref(), |(_, w)| w.returning.as_deref());
        write_returning(returning, f)
    }
}

impl fmt::Display for DeleteStatement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt_with_clause(&self.ctes, f)?;
        f.write_str(if self.mysql_ignore {
            "DELETE IGNORE FROM "
        } else {
            "DELETE FROM "
        })?;
        let alias = self.alias.as_deref();
        write_target(f, &self.table, self.table_qualified, self.only, alias)?;
        write_where(f, self.where_.as_ref())?;
        write_order_limit(f, self.order_limit.as_deref())?;
        write_returning(self.returning.as_deref(), f)
    }
}

fn write_where(f: &mut fmt::Formatter<'_>, w: Option<&Expr>) -> fmt::Result {
    match w {
        Some(w) => write!(f, " WHERE {w}"),
        None => Ok(()),
    }
}

/// ` FROM src WHERE cond` / ` USING src WHERE cond` as the statement wrote it.
fn write_sources(f: &mut fmt::Formatter<'_>, word: &str, src: &UpdateFromSources) -> fmt::Result {
    write!(f, "{word}{}", src.from)?;
    write_where(f, src.sub_where.as_ref())
}

/// MySQL's `… ORDER BY … LIMIT n` on UPDATE and DELETE.
fn write_order_limit(f: &mut fmt::Formatter<'_>, ol: Option<&DmlOrderLimit>) -> fmt::Result {
    let Some(ol) = ol else {
        return Ok(());
    };
    if !ol.order_by.is_empty() {
        f.write_str(" ORDER BY ")?;
        for (i, o) in ol.order_by.iter().enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            write!(f, "{}", o.expr)?;
            if o.desc {
                f.write_str(" DESC")?;
            }
            match o.nulls_first {
                Some(true) => f.write_str(" NULLS FIRST")?,
                Some(false) => f.write_str(" NULLS LAST")?,
                None => {}
            }
        }
    }
    match ol.limit {
        Some(n) => write!(f, " LIMIT {n}"),
        None => Ok(()),
    }
}
