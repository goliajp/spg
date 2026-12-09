//! `CREATE TYPE name AS (field type, …)`, and the type modifier a field's
//! or an attribute's type declares beyond what its `ColumnTypeName` holds.

use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{ColumnTypeName, Statement, TypeKind};
use crate::interval_typmod::IntervalTypmod;
use crate::lexer::Token;

// a numeric typmod packs the signed scale into its low 11 bits
const NUMERIC_SCALE_MASK: i32 = 0x7ff;

impl Parser {
    /// PostgreSQL's `atttypmod` for what the type just read declares that
    /// `ty` has no room for: a time type's precision, an interval's
    /// precision and fields, an array element's length, dimension or numeric
    /// precision and scale; -1 for none.
    pub(super) fn declared_typmod(&self, ty: &ColumnTypeName) -> i32 {
        if matches!(ty, ColumnTypeName::Interval | ColumnTypeName::IntervalArray) {
            let t = IntervalTypmod {
                fields: self.interval_fields,
                precision: self.time_precision,
            };
            return t.typmod();
        }
        if let Some(p) = self.time_precision {
            return i32::from(p);
        }
        if let Some(n) = self.elem_len {
            // a character length is offset by 4, a bit length or a vector's
            // dimension is the typmod itself
            let offset = match ty {
                ColumnTypeName::VarcharArray | ColumnTypeName::CharArray => 4,
                _ => 0,
            };
            return i32::try_from(n).map_or(-1, |n| n.saturating_add(offset));
        }
        self.numeric_elem.map_or(-1, |(p, s)| {
            ((i32::from(p) << 16) | (i32::from(s) & NUMERIC_SCALE_MASK)) + 4
        })
    }

    /// The field list of `CREATE TYPE name AS (`, its `(` consumed.
    pub(super) fn parse_composite_type_body(
        &mut self,
        name: String,
    ) -> Result<Statement, ParseError> {
        let mut fields: Vec<(String, ColumnTypeName)> = Vec::new();
        let mut field_user_types: Vec<Option<String>> = Vec::new();
        let (mut field_collations, mut field_ndims) = (Vec::new(), Vec::new());
        let (mut field_precision_warnings, mut field_typmods) = (Vec::new(), Vec::new());
        // `CREATE TYPE x AS ()` is legal PG, an attribute-less composite
        if matches!(self.peek(), Token::RParen) {
            self.advance();
        } else {
            loop {
                let field_name = self.expect_ident_like()?;
                // a type name that is no builtin's is how a nested composite field names its type
                let (field_type, _, _, field_user_ref, _, explicit, written, ..) =
                    self.parse_type_with_implied_flags()?;
                field_precision_warnings.push(self.take_precision_message());
                field_typmods.push(self.declared_typmod(&field_type));
                fields.push((field_name, field_type));
                field_user_types.push(field_user_ref);
                field_collations.push(written.filter(|_| explicit));
                field_ndims.push(self.array_ndims);
                if matches!(self.peek(), Token::Comma) {
                    self.advance();
                    continue;
                }
                if matches!(self.peek(), Token::RParen) {
                    self.advance();
                    break;
                }
                return Err(self.err(alloc::format!(
                    "expected , or ) in composite field list, got {:?}",
                    self.peek()
                )));
            }
        }
        Ok(Statement::CreateType(crate::ast::CreateTypeStatement {
            name,
            kind: TypeKind::Composite {
                fields,
                field_user_types,
                field_collations,
                field_ndims,
                field_precision_warnings,
                field_typmods,
            },
        }))
    }
}
