//! The column a UNION in a derived table, a WITH query or a view gives the
//! statement that reads it: the one MySQL 9.7.4 holds every branch's value
//! in. Two strings make a string as wide as the wider, a number or a date
//! beside one is as wide as it prints, and a binary string beside either
//! makes a binary one; a literal and a number have no character set of their
//! own. Two numbers, or two dates, make the type both fit. It is NOT NULL
//! when every branch is.

use alloc::vec::Vec;

use spg_sql::ast::{Expr, Literal, SelectItem, SelectStatement, UnionKind};
use spg_sql::mysql_column::MysqlLobSize;
use spg_storage::{ColumnSchema, DataType, MysqlIntWidth};

mod kind;

use super::{StringShape, string_column};
use crate::EngineError;
use crate::mysql_dec_type::Num;
use crate::mysql_derived::Branch;
use crate::mysql_derived::regexp_shape::Outcome;
use crate::mysql_origins::Ctx;
use kind::{Form, Kind, Text, binary_text, bytes, char_text, of_column, together, varying};

/// The column the `branches` of a UNION make, named `name`; `None` when a
/// branch's is not known.
pub(super) fn column(
    name: &str,
    branches: &[Branch],
    cx: &Ctx<'_>,
) -> Result<Option<ColumnSchema>, EngineError> {
    Ok(merged(branches, cx)?.map(|(_, column)| ColumnSchema {
        name: name.into(),
        ..column
    }))
}

/// Gives the result column `c`, which reads a UNION of `branches`, the
/// integer type or the width MySQL sends.
pub(crate) fn sent(c: &mut ColumnSchema, branches: &[Branch], cx: &Ctx<'_>) {
    let Ok(Some((Some(kind), held))) = merged(branches, cx) else {
        return;
    };
    let chars = matches!(
        c.ty,
        DataType::Text | DataType::Varchar(_) | DataType::Char(_)
    );
    let sent = matches!(
        (held.ty, chars),
        (DataType::Varchar(_) | DataType::Char(_), true)
    ) || held.mysql_binary.is_some() && c.ty == DataType::Bytes;
    if let Kind::Num(Num::Int(int)) = kind
        && int.width().is_some()
    {
        crate::mysql_int_type::set(c, int);
    } else if sent {
        (c.ty, c.mysql_binary, c.mysql_len) = (held.ty, held.mysql_binary, None);
    } else {
        return;
    }
    c.nullable = held.nullable;
}

fn merged(
    branches: &[Branch],
    cx: &Ctx<'_>,
) -> Result<Option<(Option<Kind>, ColumnSchema)>, EngineError> {
    let mut made = Vec::new();
    for (_, expr, select) in branches {
        made.push(branch(expr, select, cx)?);
    }
    let nullable = nullable(
        branches
            .iter()
            .zip(&made)
            .map(|(b, (_, c))| (b.0, c.nullable)),
    );
    let kinds: Option<Vec<Kind>> = made.iter().map(|(kind, _)| kind.clone()).collect();
    let kind = kinds.and_then(together);
    let first = &made[0].1;
    let mut column = match &kind {
        Some(kind) => held(kind, cx.connection),
        // a type with no rule here keeps it beside itself
        None if made.iter().all(|(_, c)| same_type(c, first)) => first.clone(),
        None => return Ok(None),
    };
    column.nullable = nullable;
    column.default = super::implicit_default(&column)?;
    Ok(Some((kind, column)))
}

/// Whether the branches, each with how it is added, can give a NULL:
/// INTERSECT keeps what both sides have, and EXCEPT adds nothing.
fn nullable(branches: impl Iterator<Item = (UnionKind, bool)>) -> bool {
    let (mut before, mut term) = (false, false);
    for (kind, nullable) in branches {
        match kind {
            UnionKind::Intersect | UnionKind::IntersectAll => term &= nullable,
            UnionKind::Except | UnionKind::ExceptAll => (before, term) = (before || term, false),
            UnionKind::Distinct | UnionKind::All => (before, term) = (before || term, nullable),
        }
    }
    before || term
}

fn same_type(a: &ColumnSchema, b: &ColumnSchema) -> bool {
    let written = crate::show::column_text::mysql_type;
    written(a) == written(b) && a.collation_name == b.collation_name
}

/// What `expr` of the branch `select` is, when known, and the column it
/// makes alone.
fn branch(
    expr: &Expr,
    select: &SelectStatement,
    cx: &Ctx<'_>,
) -> Result<(Option<Kind>, ColumnSchema), EngineError> {
    let mut lone = select.clone();
    lone.items = alloc::vec![SelectItem::Expr {
        expr: expr.clone(),
        alias: None,
    }];
    let typing = crate::describe_sample::Typing::Static;
    let described = crate::describe::describe_select_columns(&lone, cx.cat, typing, cx.ctes, 0);
    let mut column = (described.into_iter().next())
        .unwrap_or_else(|| ColumnSchema::new("", DataType::Text, true));
    let scope = crate::mysql_derived::source_columns(select, cx);
    super::item(expr, select, &scope, cx, true, &mut column)?;
    let kind = match expr {
        Expr::Literal(Literal::Null) => Some(Kind::Null),
        Expr::Literal(Literal::String(s)) => Some(Kind::Text(Text {
            width: u32::try_from(s.chars().count()).unwrap_or(u32::MAX),
            form: Form::Varying,
            binary: false,
            per_char: bytes(cx.connection),
            collation: None,
        })),
        Expr::FunctionCall { name, args, .. } => {
            let outcome =
                crate::mysql_derived::regexp_shape::of_item(name, args, select, cx, |s| {
                    Some(match s.outcome {
                        Outcome::Char { collation, chars } => {
                            char_text(chars, varying(chars), collation)
                        }
                        Outcome::Binary { bytes } => binary_text(bytes, varying(bytes)),
                        Outcome::Mismatch { .. } => return None,
                    })
                });
            outcome.map(Kind::Text)
        }
        _ => None,
    };
    let number = || crate::mysql_derived::num_of(expr, select, cx).map(Kind::Num);
    let kind = kind.or_else(number).or_else(|| of_column(&column));
    Ok((kind, column))
}

/// The column that holds `kind`.
fn held(kind: &Kind, connection: &str) -> ColumnSchema {
    let of = |ty| ColumnSchema::new("", ty, true);
    let seconds = |ty, fsp| ColumnSchema {
        mysql_fsp: Some(fsp),
        ..of(ty)
    };
    match kind {
        Kind::Null => {
            let mut c = of(DataType::Bytes);
            string_column(&mut c, StringShape::literal(0, true), connection);
            c
        }
        Kind::Num(n) => number(*n),
        Kind::Real => of(DataType::Real),
        Kind::Double => of(DataType::Float),
        Kind::Year => of(DataType::Year),
        Kind::Date => of(DataType::Date),
        Kind::Time(f) => seconds(DataType::Time, *f),
        Kind::Datetime(f) => seconds(DataType::Timestamp, *f),
        Kind::Timestamp(f) => ColumnSchema {
            mysql_declared_timestamp: true,
            ..seconds(DataType::Timestamp, *f)
        },
        Kind::Json => of(DataType::Json),
        Kind::Members(column, _) => (**column).clone(),
        Kind::Text(t) => string(t, connection),
    }
}

/// The column of an integer or a DECIMAL, as CREATE TABLE stores its type.
fn number(n: Num) -> ColumnSchema {
    use MysqlIntWidth::{Big, Int as Plain, Medium, Small, Tiny};
    let decimal = |precision, scale| DataType::Numeric { precision, scale };
    let (ty, width, unsigned) = match n {
        Num::Dec {
            prec,
            scale,
            unsigned,
        } => {
            let (p, s) = (u16::try_from(prec), i16::try_from(scale));
            (decimal(p.unwrap_or(65), s.unwrap_or(30)), None, unsigned)
        }
        Num::Int(i) => match (i.width(), i.is_unsigned()) {
            (Some(Tiny), u) => (DataType::SmallInt, Some(Tiny), u),
            (Some(Small), false) => (DataType::SmallInt, None, false),
            (Some(Small), true) => (DataType::Int, Some(Small), true),
            (Some(Medium), u) => (DataType::Int, Some(Medium), u),
            (Some(Plain), false) => (DataType::Int, None, false),
            (Some(Plain), true) => (DataType::BigInt, Some(Plain), true),
            (Some(Big), false) => (DataType::BigInt, None, false),
            (Some(Big), true) => (decimal(20, 0), Some(Big), true),
            (None, _) => {
                let digits = u16::try_from(i.digits()).unwrap_or(65);
                (decimal(digits, 0), None, false)
            }
        },
    };
    ColumnSchema {
        mysql_int_width: width,
        is_unsigned: unsigned,
        mysql_len: match n {
            Num::Int(i) if i.width().is_some() => Some(i.len()),
            _ => None,
        },
        ..ColumnSchema::new("", ty, true)
    }
}

fn string(t: &Text, connection: &str) -> ColumnSchema {
    let collation = t.collation.as_deref().unwrap_or(connection);
    let mut c = ColumnSchema::new("", DataType::Text, true);
    let shape = StringShape {
        width: t.width,
        binary: t.binary,
        collation: Some(collation),
    };
    string_column(&mut c, shape, connection);
    let room = t
        .width
        .saturating_mul(if t.binary { 1 } else { bytes(collation) });
    // a VARCHAR past 512 is held as a TEXT
    let lob = t.form == Form::Lob || t.width > 512;
    if lob {
        c.ty = if t.binary {
            DataType::Bytes
        } else {
            DataType::Text
        };
        c.mysql_binary = None;
        let size = MysqlLobSize::holding(u64::from(room));
        c.mysql.get_or_insert_default().size = Some(size);
    } else if t.form == Form::Fixed && t.width <= 255 {
        if let Some(binary) = &mut c.mysql_binary {
            binary.fixed = true;
        } else {
            c.ty = DataType::Char(t.width);
        }
    }
    c
}
