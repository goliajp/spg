//! The name `pg_typeof` gives each declared type, and the `regtype` it answers.

use alloc::string::{String, ToString};

use spg_storage::Value;

use super::{EvalContext, EvalError};

/// v7.37.16 — pg_typeof spelling for a STATIC column type (the
/// NULL-cell fallback; the value-level table is `pg_typeof_name`).
/// TEXT maps to None because a NULL literal describes as TEXT — the
/// unknown stand-in — and pg_typeof(NULL) must stay "unknown"; every
/// type not listed also returns None (caller keeps the value answer).
pub(crate) fn pg_typeof_name_for_datatype(t: spg_storage::DataType) -> Option<&'static str> {
    use spg_storage::DataType as D;
    if let Some(user) = crate::stmt_ranges::type_name(t) {
        return Some(user);
    }
    Some(match t {
        D::Void => "void",
        D::SmallInt => "smallint",
        D::Int => "integer",
        D::BigInt => "bigint",
        D::Float => "double precision",
        D::Real => "real",
        D::Numeric { .. } => "numeric",
        D::Bool => "boolean",
        D::Date => "date",
        D::Time => "time without time zone",
        D::Timestamp => "timestamp without time zone",
        D::Timestamptz => "timestamp with time zone",
        D::Name => "name",
        // 9.0.0 — see `pg_typeof_name`'s arm for the value.
        D::Char1 => "\"char\"",
        D::Xid => "xid",
        D::Xid8 => "xid8",
        D::TextTyped(
            kind @ (spg_storage::TextKind::PgSnapshot | spg_storage::TextKind::TxidSnapshot),
        ) => kind.type_name(),
        D::TsVector => "tsvector",
        D::TsQuery => "tsquery",
        D::Cid => "cid",
        D::Tid => "tid",
        D::PgLsn => "pg_lsn",
        D::Oid => "oid",
        // v7.39 (round 694) — and its array, for the same reason.
        D::OidArray => "oid[]",
        D::Uuid => "uuid",
        D::Interval => "interval",
        // the rest of what a NULL cast can name, as PG18's `pg_typeof`
        // spells it (`bit varying`, `character varying`, `"char"`)
        D::Text => "text",
        D::Range(k) => match k {
            spg_storage::RangeKind::Int4 => "int4range",
            spg_storage::RangeKind::Int8 => "int8range",
            spg_storage::RangeKind::Num => "numrange",
            spg_storage::RangeKind::Ts => "tsrange",
            spg_storage::RangeKind::TsTz => "tstzrange",
            spg_storage::RangeKind::Date => "daterange",
            spg_storage::RangeKind::Sub(..) => "anyrange",
        },
        D::Multirange(k) => match k {
            spg_storage::RangeKind::Int4 => "int4multirange",
            spg_storage::RangeKind::Int8 => "int8multirange",
            spg_storage::RangeKind::Num => "nummultirange",
            spg_storage::RangeKind::Ts => "tsmultirange",
            spg_storage::RangeKind::TsTz => "tstzmultirange",
            spg_storage::RangeKind::Date => "datemultirange",
            spg_storage::RangeKind::Sub(..) => "anymultirange",
        },
        D::Varchar(_) => "character varying",
        // `char(n)` is "character"; PG's one-byte `"char"` is another type,
        // which SPG also maps onto `Char(u32)`
        D::Char(_) => "character",
        D::Json => "json",
        D::Jsonb => "jsonb",
        D::Bytes => "bytea",
        D::Inet => "inet",
        D::Cidr => "cidr",
        D::Macaddr => "macaddr",
        D::Macaddr8 => "macaddr8",
        D::Bit(_) => "bit",
        D::BitVarying(_) => "bit varying",
        D::Xml => "xml",
        D::Money => "money",
        D::Point => "point",
        D::Lseg => "lseg",
        D::Path => "path",
        D::PgBox => "box",
        D::Polygon => "polygon",
        D::Line => "line",
        D::Circle => "circle",
        D::TextArray => "text[]",
        D::IntArray => "integer[]",
        D::BigIntArray => "bigint[]",
        D::SmallIntArray => "smallint[]",
        D::FloatArray => "double precision[]",
        D::NumericArray => "numeric[]",
        D::BoolArray => "boolean[]",
        D::DateArray => "date[]",
        D::TimestampArray => "timestamp without time zone[]",
        D::TimestamptzArray => "timestamp with time zone[]",
        D::RealArray => "real[]",
        D::TimeArray => "time without time zone[]",
        D::TimeTzArray => "time with time zone[]",
        D::InetArray => "inet[]",
        D::XmlArray => "xml[]",
        D::UuidArray => "uuid[]",
        D::JsonArray => "json[]",
        D::JsonbArray => "jsonb[]",
        D::BytesArray => "bytea[]",
        D::VarcharArray => "character varying[]",
        D::CharArray => "character[]",
        D::IntervalArray => "interval[]",
        D::MoneyArray => "money[]",
        D::ElemArray(e) => e.array_pg_name(),
        D::RegArray(e) => e.array_type_name(),
        // v7.39.13 — the two temporal types this table never named. `timetz` answered correctly
        // through the VALUE path and `unknown` through this one, so `pg_typeof(NULL::timetz)` and
        // `pg_typeof(k)` disagreed about one column.
        D::TimeTz => "time with time zone",
        D::Year => "year",
        _ => return None,
    })
}

/// `pg_typeof`'s type name as the `regtype` it answers, attached here where every arm that names
/// the type leaves; a name no catalog knows keeps its text form rather than inventing an oid.
pub(super) fn pg_typeof_as_regtype(
    v: Value<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    let Value::Text(name) = &v else {
        return Ok(v);
    };
    // a user type or a relation's row type of another schema than public, by its key or its
    // qualified name, shown as regtype shows it
    if let Some(cat) = ctx.catalog
        && let Some(oid) = schema_type_oid(cat, name)
    {
        let shown = crate::reg_names::user_type(cat, oid).unwrap_or_else(|| name.to_string());
        return Ok(Value::RegType(oid, shown.into()));
    }
    let oid = crate::conversions::regtype_name_to_oid(name)
        // `"char"` is the one-byte type by its catalog name
        .or_else(|| {
            let quoted = name.strip_prefix('"')?.strip_suffix('"')?;
            // `"Text"` is no built-in, whatever case the lookup folds
            (quoted == quoted.to_ascii_lowercase())
                .then(|| crate::system_catalog::builtin_type_oid(quoted))?
        })
        .or_else(|| {
            let cat = ctx.catalog?;
            let (e, c, d) = crate::system_catalog::user_type_oids(cat);
            let bare = name.rsplit('.').next().unwrap_or(name);
            e.into_iter()
                .chain(c)
                .chain(d)
                .find(|(n, _)| n.eq_ignore_ascii_case(bare))
                .map(|(_, o)| o)
        });
    Ok(match oid {
        Some(oid) => crate::reg_names::built_in_regtype(
            Value::RegType(oid, name.to_string().into_boxed_str()),
            ctx.catalog,
        ),
        None => v,
    })
}

/// The oid of the type `name` names when it is a schema's type: a key
/// carrying a schema, or `schema.name` for a schema other than `pg_catalog`.
fn schema_type_oid(cat: &spg_storage::Catalog, name: &str) -> Option<i64> {
    use spg_sql::namespace::{is_qualified, qualified_key};
    let key = if is_qualified(name) {
        String::from(name)
    } else {
        let (schema, bare) = name.split_once('.')?;
        if schema.eq_ignore_ascii_case("pg_catalog") || bare.contains('.') {
            return None;
        }
        qualified_key(schema, bare)
    };
    let oid = cat.oid_of(spg_storage::OidClass::Type, &key);
    oid.or_else(|| cat.row_type_oid(&key)).map(i64::from)
}

/// `pg_typeof` of a cast to a relation's row type written with its schema, as the parser writes
/// a bare built-in name the path shadows: that row type, which the name it shows does not tell
/// apart from the built-in.
pub(super) fn cast_row_type(
    args: &[spg_sql::ast::Expr],
    ctx: &EvalContext<'_>,
) -> Option<Value<'static>> {
    use crate::system_catalog::row_types::{row_type_name, row_type_oid};
    let [
        spg_sql::ast::Expr::Cast {
            target: spg_sql::ast::CastTarget::Named(n),
            ..
        },
    ] = args
    else {
        return None;
    };
    if !spg_sql::namespace::is_qualified(n) {
        return None;
    }
    let cat = ctx.catalog?;
    let oid = row_type_oid(cat, n)?;
    Some(Value::RegType(oid, row_type_name(cat, oid)?.into()))
}
