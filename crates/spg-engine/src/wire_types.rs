//! The types a result column reaches a client as, where the catalog knows
//! more than the stored type: an enum, a composite or a table's row type,
//! and arrays of those or of a domain. A binary result writes their values
//! as PostgreSQL does, with the user types' own oids for an array's
//! elements and a record's fields.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, ColumnSchema, DataType, OidClass, Value};

use crate::Engine;
use crate::column_type::anon_record::{RECORD, RECORD_ARRAY};

/// A column's type on the wire.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum WireType {
    /// A value of `ty`, named by `oid`.
    Base { oid: u32, ty: DataType },
    /// An array of `elem`.
    Array { oid: u32, elem: Box<WireType> },
    /// A record of `fields`, in order.
    Record { oid: u32, fields: Vec<WireType> },
    /// An anonymous record whose fields are typed only by its values: one
    /// nested in another `ROW(...)`.
    AnyRecord,
}

impl WireType {
    /// The oid a RowDescription names it by.
    #[must_use]
    pub fn oid(&self) -> u32 {
        match self {
            Self::Base { oid, .. } | Self::Array { oid, .. } | Self::Record { oid, .. } => *oid,
            Self::AnyRecord => RECORD,
        }
    }
}

/// A value laid out as its `WireType`, for the binary format: a leaf is a
/// value of a type with a binary form of its own.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum WireNode {
    Leaf(Value<'static>, DataType),
    Array {
        elem_oid: u32,
        items: Vec<Option<WireNode>>,
    },
    Record(Vec<(u32, Option<WireNode>)>),
}

fn builtin(ty: DataType) -> WireType {
    WireType::Base {
        oid: u32::try_from(crate::system_catalog::pg_type_oid(ty)).unwrap_or(0),
        ty,
    }
}

/// The type a user type's key names, inside an array or a record (where a
/// domain is itself, not its base type).
fn of_key(cat: &Catalog, key: &str, depth: u8) -> Option<WireType> {
    if depth > 8 {
        return None;
    }
    let oid = |k: &str| cat.oid_of(OidClass::Type, k);
    if cat.enum_types().contains_key(key) {
        return Some(WireType::Base {
            oid: oid(key)?,
            ty: DataType::Text,
        });
    }
    if let Some(d) = cat.domain_types().get(key) {
        return Some(WireType::Base {
            oid: oid(key)?,
            ty: d.base_type,
        });
    }
    if let Some((_, ty)) = crate::range_user::stored(cat, key) {
        return Some(WireType::Base { oid: oid(key)?, ty });
    }
    if let Some(c) = cat.composite_types().get(key) {
        let fields = c
            .fields
            .iter()
            .enumerate()
            .map(|(i, (_, ty))| {
                let user = c.field_user_types.get(i).and_then(Option::as_deref);
                field(cat, *ty, user, depth + 1)
            })
            .collect::<Option<Vec<_>>>()?;
        return Some(WireType::Record {
            oid: oid(key)?,
            fields,
        });
    }
    let table = cat.get(key)?;
    let fields = table
        .schema()
        .columns
        .iter()
        .map(|c| column(cat, c, false, depth + 1))
        .collect::<Option<Vec<_>>>()?;
    let oid = crate::system_catalog::row_types::row_type_oid(cat, key)?;
    Some(WireType::Record {
        oid: u32::try_from(oid).ok()?,
        fields,
    })
}

fn field(cat: &Catalog, ty: DataType, user: Option<&str>, depth: u8) -> Option<WireType> {
    let Some(key) = user else {
        return Some(builtin(ty));
    };
    if crate::conversions::array_element_type(ty).is_some() {
        let oid = cat.array_type_oid(key)?;
        return Some(WireType::Array {
            oid,
            elem: Box::new(of_key(cat, key, depth)?),
        });
    }
    of_key(cat, key, depth)
}

/// A column's type; `None` at the top where its stored type stands (a
/// domain there is its base type, as PostgreSQL names it).
fn column(cat: &Catalog, col: &ColumnSchema, top: bool, depth: u8) -> Option<WireType> {
    // an extension's type is named by the oid it has in this database, and
    // an array of one holds elements in that type's own binary form
    let ext_oid = |ty| crate::system_catalog::extension_types::data_type_oid(cat, ty);
    if let DataType::ElemArray(e) = col.ty
        && let (Some(oid), Some(elem)) = (ext_oid(col.ty), ext_oid(e.scalar()))
    {
        return Some(WireType::Array {
            oid: u32::try_from(oid).ok()?,
            elem: Box::new(WireType::Base {
                oid: u32::try_from(elem).ok()?,
                ty: e.scalar(),
            }),
        });
    }
    if let Some(oid) = ext_oid(col.ty) {
        return Some(WireType::Base {
            oid: u32::try_from(oid).ok()?,
            ty: col.ty,
        });
    }
    if let Some(fields) = &col.record_fields {
        let field = |&(oid, ty): &(u32, DataType)| match oid {
            RECORD => WireType::AnyRecord,
            _ => cat
                .object_for_oid(OidClass::Type, oid)
                .and_then(|k| of_key(cat, k, depth + 1))
                .unwrap_or(WireType::Base { oid, ty }),
        };
        let record = match fields.as_slice() {
            [] => WireType::AnyRecord,
            fields => WireType::Record {
                oid: RECORD,
                fields: fields.iter().map(field).collect(),
            },
        };
        if crate::conversions::array_element_type(col.ty).is_some() {
            return Some(WireType::Array {
                oid: RECORD_ARRAY,
                elem: Box::new(record),
            });
        }
        return Some(record);
    }
    let Some((key, array)) = crate::user_type_arrays::column_user_type(cat, col) else {
        return (!top).then(|| builtin(col.ty));
    };
    if array {
        let oid = cat.array_type_oid(key)?;
        return Some(WireType::Array {
            oid,
            elem: Box::new(of_key(cat, key, depth)?),
        });
    }
    if top && cat.domain_types().contains_key(key) && col.user_composite_type.is_none() {
        return None;
    }
    of_key(cat, key, depth).or_else(|| (!top).then(|| builtin(col.ty)))
}

impl Engine {
    /// The type a user type's oid names on the wire, its array's too; `None`
    /// for an oid that is not one.
    #[must_use]
    pub fn wire_type_of_oid(&self, oid: u32) -> Option<WireType> {
        let cat = self.active_catalog();
        let ext = crate::system_catalog::extension_types::name_of_oid(cat, i64::from(oid));
        if let Some((name, false)) = ext {
            let ty = crate::eval::cast::vector::named_target(name).unwrap_or(DataType::Hstore);
            return Some(WireType::Base { oid, ty });
        }
        if let Some(k) = cat.object_for_oid(OidClass::Type, oid) {
            return of_key(cat, k, 0);
        }
        let k = cat.object_for_oid(OidClass::ArrayType, oid)?;
        Some(WireType::Array {
            oid,
            elem: Box::new(of_key(cat, k, 0)?),
        })
    }

    /// Each result column's type on the wire; `None` where its stored type
    /// stands.
    #[must_use]
    pub fn wire_types(&self, cols: &[ColumnSchema]) -> Vec<Option<WireType>> {
        let cat = self.active_catalog();
        cols.iter().map(|c| column(cat, c, true, 0)).collect()
    }
}

/// `v` laid out as `wire`; `None` for a NULL.
///
/// # Errors
/// A value that cannot take the shape `wire` gives it.
pub fn wire_node(v: &Value<'_>, wire: &WireType) -> Result<Option<WireNode>, String> {
    if v.is_null() {
        return Ok(None);
    }
    Ok(Some(match wire {
        WireType::Base { ty, .. } => WireNode::Leaf(leaf(v, *ty)?, *ty),
        WireType::Array { elem, .. } => {
            let items = crate::eval::values::array_elements(v)
                .ok_or_else(|| alloc::format!("not an array: {v:?}"))?;
            let items = items
                .iter()
                .map(|e| wire_node(e, elem))
                .collect::<Result<Vec<_>, _>>()?;
            WireNode::Array {
                elem_oid: elem.oid(),
                items,
            }
        }
        WireType::Record { fields, .. } => {
            let values = record_fields(v)?;
            let laid = fields
                .iter()
                .zip(values)
                .map(|(f, value)| Ok((f.oid(), wire_node(&value, f)?)))
                .collect::<Result<Vec<_>, String>>()?;
            WireNode::Record(laid)
        }
        WireType::AnyRecord => WireNode::Record(
            record_fields(v)?
                .into_iter()
                .map(|f| match f.data_type() {
                    None if !f.is_null() => Ok((RECORD, wire_node(&f, &WireType::AnyRecord)?)),
                    None => Ok((UNKNOWN, None)),
                    Some(ty) => Ok((builtin(ty).oid(), wire_node(&f, &builtin(ty))?)),
                })
                .collect::<Result<Vec<_>, String>>()?,
        ),
    }))
}

/// `unknown`, the type a NULL field of a record typed by its values is told.
const UNKNOWN: u32 = 705;

/// A leaf value as `ty` holds it: text a record or an array carried is
/// read as the field's type.
fn leaf(v: &Value<'_>, ty: DataType) -> Result<Value<'static>, String> {
    let v = v.clone().into_owned();
    if v.data_type() == Some(ty) {
        return Ok(v);
    }
    crate::conversions::coerce_value(v, ty, "", 0).map_err(|e| alloc::format!("{e}"))
}

/// A record's field values: a composite value, or its text form `(a,b)`.
fn record_fields(v: &Value<'_>) -> Result<Vec<Value<'static>>, String> {
    match v {
        Value::Composite(fs) => Ok(fs.iter().map(|(_, f)| f.clone()).collect()),
        Value::Text(s) => {
            let fs = crate::eval::parse_record_text(s)
                .ok_or_else(|| alloc::format!("not a record: {s}"))?;
            Ok(fs
                .into_iter()
                .map(|f| f.map_or(Value::Null, Value::text))
                .collect())
        }
        other => Err(alloc::format!("not a record: {other:?}")),
    }
}
