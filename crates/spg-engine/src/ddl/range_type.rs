//! `CREATE TYPE name AS RANGE (…)`, refused and named as PostgreSQL 18.6
//! does: the options checked in its order, and the multirange type made
//! beside the range type, `floatrange` making `floatmultirange` and `dr`
//! making `dr_multirange` unless `multirange_type_name` names it.

use alloc::string::String;

use spg_sql::ast::RangeTypeOptions;
use spg_storage::{DataType, RangeSub, RangeTypeDef};

use super::types::{type_exists, type_name_taken};
use crate::{Engine, EngineError, QueryResult};

fn raised(sqlstate: &'static str, message: String) -> EngineError {
    EngineError::Raised {
        sqlstate: sqlstate.into(),
        message,
    }
}

/// The multirange type a range type named `bare` makes by default.
fn default_multirange(bare: &str) -> String {
    match bare.find("range") {
        Some(i) => alloc::format!("{}multirange{}", &bare[..i], &bare[i + 5..]),
        None => alloc::format!("{bare}_multirange"),
    }
}

/// Whether a collation named `name` orders text byte by byte.
fn byte_order(name: &str) -> bool {
    name.eq_ignore_ascii_case("C") || name.eq_ignore_ascii_case("POSIX")
}

/// Whether the bounds of range type `def` are of a composite type.
pub(crate) fn is_record(def: &RangeTypeDef) -> bool {
    def.subtype_type.is_some() && def.subtype == DataType::Jsonb
}

/// The kind of a range type `def`'s values: its subtype and its number.
pub(crate) fn range_kind(def: &RangeTypeDef) -> Option<spg_storage::RangeKind> {
    Some(spg_storage::RangeKind::Sub(range_sub(def)?, def.number))
}

/// The subtype a range type `def` holds its bounds as.
pub(crate) fn range_sub(def: &RangeTypeDef) -> Option<RangeSub> {
    if def.subtype_type.is_some() {
        return Some(if is_record(def) {
            RangeSub::Text
        } else {
            RangeSub::Enum
        });
    }
    RangeSub::of(
        def.subtype,
        def.collation.as_deref().is_some_and(byte_order),
    )
}

/// A column declared with the range or multirange type keyed `name`, which
/// holds the range values of its subtype; `None` when `name` is neither.
pub(crate) fn declare_column(
    cat: &spg_storage::Catalog,
    col: &mut spg_storage::ColumnSchema,
    name: &str,
    array: bool,
) -> Option<Result<(), EngineError>> {
    let (_, ty) = crate::range_user::stored(cat, name)?;
    // an array of it keeps each element as its text
    col.ty = match spg_storage::ArrayElem::of_scalar(ty) {
        Some(e) if array => DataType::ElemArray(e),
        _ => ty,
    };
    // a default read while the column was text is the type's constant
    col.default_text = (col.default_text.take()).map(|t| crate::default_text::retyped(t, col.ty));
    col.user_range_type = Some(String::from(name));
    Some(Ok(()))
}

/// The refusal to drop the multirange type keyed `key` on its own: it goes
/// with the range type keyed `range`.
pub(crate) fn required_by(key: &str, range: &str, cat: &spg_storage::Catalog) -> EngineError {
    let (multi, range) = (
        crate::reg_names::visible_type(cat, key),
        crate::reg_names::visible_type(cat, range),
    );
    raised(
        "2BP01",
        alloc::format!(
            "cannot drop type {multi} because type {range} requires it\nHINT:  You can drop type {range} instead."
        ),
    )
}

impl Engine {
    pub(crate) fn exec_create_range_type(
        &mut self,
        key: String,
        o: RangeTypeOptions,
    ) -> Result<QueryResult, EngineError> {
        if let Some(k) = o.unrecognized {
            return Err(raised(
                "42601",
                alloc::format!("type attribute \"{k}\" not recognized"),
            ));
        }
        let Some(written) = o.subtype else {
            return Err(raised(
                "42601",
                "type attribute \"subtype\" is required".into(),
            ));
        };
        let (subtype, user) = self.resolve_field_type(written, o.subtype_user.as_deref())?;
        let cat = self.active_catalog();
        let record = user
            .as_ref()
            .is_some_and(|k| cat.composite_types().contains_key(k));
        let subtype_type = user.filter(|k| record || cat.enum_types().contains_key(k));
        // a record's bounds are kept as its text, and a record subtype is
        // stored as one is
        let subtype = if record { DataType::Jsonb } else { subtype };
        let name = |parts: &Option<alloc::vec::Vec<String>>| {
            parts.as_ref().and_then(|p| p.last().cloned())
        };
        let collation = name(&o.collation);
        let collatable = subtype_type.is_none()
            && matches!(
                subtype,
                DataType::Text | DataType::Varchar(_) | DataType::Name
            );
        if collation.is_some() && !collatable {
            return Err(raised(
                "42809",
                "range collation specified but subtype does not support collation".into(),
            ));
        }
        if o.canonical.is_some() {
            let hint = "HINT:  Create the type as a shell type, then create its canonicalization \
                        function, then do a full CREATE TYPE.";
            return Err(EngineError::Hinted {
                hint: hint.into(),
                inner: alloc::boxed::Box::new(raised(
                    "42P17",
                    "cannot specify a canonical function without a pre-created shell type".into(),
                )),
            });
        }
        let subtype_opclass = name(&o.subtype_opclass);
        if let Some(opc) = &subtype_opclass {
            self.check_range_opclass(opc, subtype)?;
        }
        let subtype_diff = name(&o.subtype_diff);
        if let Some(f) = &subtype_diff {
            self.check_range_diff(f, subtype)?;
        }
        let number = (self.active_catalog().range_types().values())
            .map(|d| d.number)
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or_else(|| raised("54000", "too many range types".into()))?;
        let def = RangeTypeDef {
            name: key.clone(),
            subtype,
            collation,
            subtype_diff,
            subtype_opclass,
            subtype_type,
            number,
            multirange: match &o.multirange_type_name {
                Some(parts) => {
                    let written = parts.join(&String::from(spg_sql::namespace::SEP));
                    self.object_create_key(&written)?
                }
                None => spg_sql::namespace::sibling_key(
                    &key,
                    &default_multirange(spg_sql::namespace::bare_of(&key)),
                ),
            },
        };
        if range_sub(&def).is_none() {
            return Err(EngineError::Unsupported(alloc::format!(
                "a range type over {} is not supported",
                crate::eval::pg_typeof_name_for_datatype(subtype).unwrap_or("this subtype")
            )));
        }
        if type_name_taken(self.active_catalog(), &def.multirange) {
            return Err(type_exists(&def.multirange));
        }
        self.active_catalog_mut().create_range_type(def);
        self.record_creator(spg_storage::NonTableKind::RangeType, &key);
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: self.catalog_change_is_committed(),
        })
    }

    /// `subtype_opclass` must be a btree operator class for the subtype.
    fn check_range_opclass(&self, opc: &str, subtype: DataType) -> Result<(), EngineError> {
        let btree = crate::system_catalog::opclass_data::OPCLASSES
            .iter()
            .filter(|(_, am, n, ..)| *am == 403 && n.eq_ignore_ascii_case(opc));
        let intype = crate::system_catalog::pg_type_oid(subtype);
        let mut found = false;
        for (.., opcintype, _, _) in btree {
            found = true;
            if *opcintype == intype {
                return Ok(());
            }
        }
        let typ = crate::eval::pg_typeof_name_for_datatype(subtype).unwrap_or("unknown");
        Err(if found {
            raised(
                "42804",
                alloc::format!("operator class \"{opc}\" does not accept data type {typ}"),
            )
        } else {
            raised(
                "42704",
                alloc::format!(
                    "operator class \"{opc}\" does not exist for access method \"btree\""
                ),
            )
        })
    }

    /// `subtype_diff` must be a function of two subtype values.
    fn check_range_diff(&self, f: &str, subtype: DataType) -> Result<(), EngineError> {
        let built_in = crate::system_catalog::function_oids::listed_procs()
            .any(|(_, n, _, nargs, _)| n.eq_ignore_ascii_case(f) && *nargs == 2);
        let user = !self.active_catalog().functions_on_path(f).is_empty();
        if built_in || user {
            return Ok(());
        }
        let typ = crate::eval::pg_typeof_name_for_datatype(subtype).unwrap_or("unknown");
        Err(raised(
            "42883",
            alloc::format!("function {f}({typ}, {typ}) does not exist"),
        ))
    }
}
