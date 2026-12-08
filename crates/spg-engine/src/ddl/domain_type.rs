//! What a domain declares beside its constraints: its collation, the
//! modifiers of its type and its NOT NULL, each its own or taken from the
//! domain it is over. A column of the domain takes the collation unless it
//! declares its own, and the modifiers.

use alloc::boxed::Box;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_sql::ast::CreateDomainStatement;
use spg_sql::element_position::Element;
use spg_storage::{Catalog, ColumnSchema, DataType};

use super::collations::Found;
use crate::collate_derive::Derived as D;
use crate::{Engine, EngineError};

impl Engine {
    /// What a new domain declares beside its constraints: its type, collation
    /// and type modifiers, and its DEFAULT, each taken from the domain it is
    /// over when it states none.
    pub(super) fn declared_beside_type(
        &mut self,
        s: &CreateDomainStatement,
        base_type: DataType,
        base_domain: Option<String>,
        default: Option<String>,
    ) -> Result<spg_storage::DomainDef, EngineError> {
        let collation = self.domain_collation(s, base_type, base_domain.as_deref())?;
        let parent =
            (base_domain.as_deref()).and_then(|p| self.active_catalog().domain_types().get(p));
        Ok(spg_storage::DomainDef {
            name: String::new(),
            base_type,
            nullable: true,
            not_null_name: None,
            default: default.or_else(|| parent?.default.clone()),
            checks: alloc::vec::Vec::new(),
            collation,
            time_precision: s.time_precision.or_else(|| parent?.time_precision),
            interval_fields: s.interval_fields.or_else(|| parent?.interval_fields),
            elem_len: s.elem_len.or_else(|| parent?.elem_len),
            base_domain,
        })
    }

    /// The collation a new domain keeps; a COLLATE on a base type that takes none is refused there.
    pub(super) fn domain_collation(
        &mut self,
        s: &CreateDomainStatement,
        base_type: DataType,
        base_domain: Option<&str>,
    ) -> Result<Option<String>, EngineError> {
        let Some(written) = &s.collation else {
            let cat = self.active_catalog();
            return Ok(base_domain.and_then(|p| cat.domain_types().get(p)?.collation.clone()));
        };
        let kept = match self
            .find_collation(written)
            .map_err(EngineError::Unsupported)?
        {
            Some(Found::Builtin(_, name)) => name.to_string(),
            Some(Found::User(key)) => key,
            None if crate::collate::is_known(written) && !self.unlisted_declared(written) => {
                self.warning(alloc::format!(
                    "domain \"{}\" declares COLLATE \"{written}\", which this build cannot \
                     perform; SPG records the declaration and orders its columns by bytes \
                     (the C collation)",
                    spg_sql::namespace::bare_of(&s.name)
                ));
                written.clone()
            }
            None => return Err(crate::collate::unknown_collation_error(written, false)),
        };
        if let Some(shown) = not_collatable(self.active_catalog(), base_type, base_domain) {
            let (word, nth) = s.base_word.clone();
            return Err(EngineError::Located {
                at: Element::Word { from: 0, word, nth },
                inner: Box::new(crate::collate::not_collatable_error(&shown)),
            });
        }
        Ok(Some(kept))
    }

    /// A column's declared collation bound; without one, its domain's taken.
    pub(crate) fn bind_column_collation(&self, c: &mut ColumnSchema) {
        if let Some(written) = c.collation_name.clone() {
            let (name, oid) = self.bound_collation(&written);
            (c.collation_name, c.collation_oid) = (Some(name), oid);
        }
        self.inherit_domain_collation(c);
    }

    /// A column of a domain that declares no collation takes the domain's.
    pub(crate) fn inherit_domain_collation(&self, col: &mut ColumnSchema) {
        if col.collation_name.is_some() {
            return;
        }
        let cat = self.active_catalog();
        let Some(kept) = (col.user_domain_type.as_deref())
            .and_then(|d| cat.domain_types().get(d)?.collation.clone())
        else {
            return;
        };
        (col.collation_name, col.collation_oid) = match cat.collation(&kept) {
            Some(made) => (Some(made.performed_as.clone()), self.collation_oid(&kept)),
            None => (Some(kept), None),
        };
    }
}

/// The type name a COLLATE on this type is refused with; `None` when the
/// type takes one. `declared` is the enum, composite or domain it was written as.
pub(crate) fn not_collatable(
    cat: &Catalog,
    ty: DataType,
    declared: Option<&str>,
) -> Option<String> {
    let Some(d) = declared else {
        let shown = crate::eval::pg_typeof_name_for_datatype(ty).unwrap_or("unknown");
        return (!crate::collate::is_collatable(&ty)).then(|| shown.to_string());
    };
    let shown = spg_sql::namespace::bare_of(d).to_string();
    match cat.domain_types().get(d) {
        Some(dd) => not_collatable(cat, dd.base_type, dd.base_domain.as_deref()).map(|_| shown),
        None => Some(shown),
    }
}

/// The OID of the collation a domain keeps, as `pg_type.typcollation` shows it.
pub(crate) fn oid(cat: &Catalog, d: &spg_storage::DomainDef) -> Option<i64> {
    let kept = d.collation.as_deref()?;
    Some(match cat.collation(kept) {
        Some(_) => cat
            .oid_of(spg_storage::OidClass::Collation, kept)
            .map_or(0, i64::from),
        None => crate::system_catalog::pg_attr_collation_named(DataType::Text, Some(kept)),
    })
}

/// The collation a cast to the type written `written` gives its result, when
/// that type is a domain declaring one: as `kept` holds it, which `shown` maps.
pub(crate) fn of_cast(
    cat: Option<&Catalog>,
    written: &str,
    shown: &dyn Fn(&Catalog, &str) -> String,
) -> Option<String> {
    let cat = cat?;
    let kept = cat
        .domain_types()
        .get(&cat.user_type_key(written)?)?
        .collation
        .clone()?;
    Some(shown(cat, &kept))
}

/// The name a kept collation is performed by: a made one's `performed_as`.
pub(crate) fn performed(cat: &Catalog, kept: &str) -> String {
    cat.collation(kept)
        .map_or_else(|| kept.to_string(), |c| c.performed_as.clone())
}

/// [`of_cast`] answering the name a comparison performs.
pub(crate) fn cast_to(cat: Option<&Catalog>) -> impl Fn(&str) -> Option<String> + '_ {
    move |n| of_cast(cat, n, &performed)
}

/// The collation a projected expression's output column has: a column's own,
/// and under PostgreSQL whatever the expression derives from the columns it
/// reads and the domains it casts to.
pub(crate) fn projected(
    cat: Option<&Catalog>,
    expr: &spg_sql::ast::Expr,
    cols: &[ColumnSchema],
    mysql: bool,
) -> Option<String> {
    let own = |c: &spg_sql::ast::ColumnName| {
        let col = cols
            .iter()
            .find(|sc| sc.name.eq_ignore_ascii_case(&c.name))?;
        col.collation_name.clone()
    };
    match expr {
        spg_sql::ast::Expr::Column(c) => own(c),
        _ if mysql => None,
        // two implicit ones met: the column has none, and says so
        e => match crate::collate_derive::derive_in(e, &own, &cast_to(cat)) {
            D::Conflict(..) | D::Absent => Some(String::from(crate::collate_derive::ABSENT)),
            d => d.name().map(ToString::to_string),
        },
    }
}

/// The domain as a column of its base type would be declared: the one value
/// a CHECK reads, typed, sized and collated as the domain says.
pub(crate) fn as_column(d: &spg_storage::DomainDef) -> ColumnSchema {
    let mut col = ColumnSchema::new("value", d.base_type, true);
    col.time_precision = d.time_precision;
    col.interval_fields = d.interval_fields;
    col.elem_len = d.elem_len;
    col.collation_name.clone_from(&d.collation);
    col
}

/// `pg_type.typtypmod`: the modifier of the type a domain is declared over,
/// none when that is another domain.
pub(crate) fn typmod(d: &spg_storage::DomainDef) -> i32 {
    match d.base_domain {
        Some(_) => -1,
        None => crate::system_catalog::column_atttypmod(&as_column(d)),
    }
}

/// Whether a NULL is refused by domain `key` or one it is over.
pub(crate) fn refuses_null(cat: &Catalog, key: &str) -> bool {
    let mut at = cat.domain_types().get(key);
    while let Some(d) = at {
        if !d.nullable {
            return true;
        }
        at = (d.base_domain.as_deref()).and_then(|p| cat.domain_types().get(p));
    }
    false
}

/// Whether column `col` refuses a NULL for its domain: a column of the
/// domain, not of an array of it.
pub(crate) fn column_refuses_null(cat: &Catalog, col: &ColumnSchema) -> bool {
    let Some(key) = col.user_domain_type.as_deref() else {
        return false;
    };
    let of_domain = cat
        .domain_types()
        .get(key)
        .is_some_and(|d| d.base_type == col.ty);
    of_domain && refuses_null(cat, key)
}

/// The name of a domain's NOT NULL: the one it was given, else `<domain>_not_null`.
pub(crate) fn not_null_name(d: &spg_storage::DomainDef) -> String {
    (d.not_null_name.clone())
        .unwrap_or_else(|| alloc::format!("{}_not_null", spg_sql::namespace::bare_of(&d.name)))
}

/// A column holding domain `key` or one over it: its table, its position,
/// the domain it was declared with, and whether it holds an array of it.
pub(crate) struct Use {
    pub(crate) table: String,
    pub(crate) pos: usize,
    pub(crate) domain: String,
    pub(crate) array: bool,
}

fn is_over(cat: &Catalog, at: &str, key: &str) -> bool {
    let parent = |d: &str| cat.domain_types().get(d)?.base_domain.as_deref();
    core::iter::successors(Some(at), |d| parent(d)).any(|d| d == key)
}

pub(crate) fn uses(cat: &Catalog, key: &str) -> Vec<Use> {
    let mut out = Vec::new();
    for table in cat.table_names() {
        let Some(t) = cat.get_by_key(&table) else {
            continue;
        };
        for (pos, c) in t.schema().columns.iter().enumerate() {
            let Some(d) = c
                .user_domain_type
                .as_deref()
                .filter(|d| is_over(cat, d, key))
            else {
                continue;
            };
            let base = cat.domain_types().get(d).map(|dd| dd.base_type);
            let (table, domain) = (table.clone(), d.to_string());
            out.push(Use {
                table,
                pos,
                domain,
                array: base != Some(c.ty),
            });
        }
    }
    out
}

pub(crate) fn shown_column(cat: &Catalog, u: &Use) -> String {
    let col = cat
        .get_by_key(&u.table)
        .map(|t| t.schema().columns[u.pos].name.clone());
    alloc::format!(
        "{}.{}",
        spg_storage::shown_relname(&u.table),
        col.unwrap_or_default()
    )
}
