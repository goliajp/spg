//! What a statement knows about the range types of its database, for the
//! code that compares and names range values without seeing the session.
//!
//! The bounds of a range of `text` or `varchar` compare under the
//! collation the range type declares, else the database's, as
//! PostgreSQL's do (`tr('a', 'B')` is a range under `en_US` and misordered
//! under `C`); a type declared `C` or `POSIX` has its own byte-ordered
//! subtype. A user range value carries its type's number, which names it
//! in errors. Both are kept per thread for the statement, and each
//! comparison of a range says which type it compares on entry.

#[cfg(feature = "std")]
extern crate std;

use alloc::string::String;
use core::cmp::Ordering;

use spg_storage::{DataType, RangeKind, RangeSub};

/// A range type of the database, as a statement sees it.
struct Declared {
    number: u16,
    /// the range type's key and its multirange's, which with the search
    /// path decide the names
    keys: [String; 2],
    /// its name, its multirange's, and an array of each
    names: [&'static str; 4],
    /// its oid, its multirange's and its subtype's
    oids: [i64; 3],
    /// the collation its text bounds compare under, when not the database's
    collation: Option<String>,
}

/// How the text bounds of the range being compared order.
#[derive(Clone, Copy)]
enum Mode {
    Bytes,
    Database,
    Declared(u16),
}

#[cfg(feature = "std")]
std::thread_local! {
    /// The database's collation for this statement; `None` for byte order.
    static DATABASE: core::cell::RefCell<Option<String>> = const { core::cell::RefCell::new(None) };
    static TYPES: core::cell::RefCell<alloc::vec::Vec<Declared>> =
        const { core::cell::RefCell::new(alloc::vec::Vec::new()) };
    /// the search path the names were shown under
    static PATH: core::cell::RefCell<alloc::vec::Vec<String>> =
        const { core::cell::RefCell::new(alloc::vec::Vec::new()) };
    static COMPARING: core::cell::Cell<Mode> = const { core::cell::Cell::new(Mode::Bytes) };
}

/// The database a statement runs in: its collation and its range types.
/// Every query asks, nested ones too, so the types are only gathered again
/// when they or the search path that names them changed.
pub(crate) fn set_statement(cat: &spg_storage::Catalog) {
    #[cfg(feature = "std")]
    {
        let name = cat.db_collation();
        DATABASE.with(|d| {
            let wanted = (!crate::collate::is_byte_wise(name)).then_some(name);
            if d.borrow().as_deref() != wanted {
                *d.borrow_mut() = wanted.map(String::from);
            }
        });
        let defs = cat.range_types();
        let declared = |d: &spg_storage::RangeTypeDef| {
            (d.collation.as_deref())
                .filter(|c| !c.eq_ignore_ascii_case("default"))
                .map(String::from)
        };
        TYPES.with(|t| {
            let mut t = t.borrow_mut();
            if t.is_empty() && defs.values().next().is_none() {
                return;
            }
            let path = cat.effective_search_path();
            let same = t.len() == defs.values().count()
                && t.iter().zip(defs.values()).all(|(h, d)| {
                    h.number == d.number
                        && h.keys[0] == d.name
                        && h.keys[1] == d.multirange
                        && h.collation == declared(d)
                })
                && PATH.with(|p| *p.borrow() == path);
            if same {
                return;
            }
            PATH.with(|p| *p.borrow_mut() = path);
            t.clear();
            let shown = |key: &str| crate::user_type_arrays::typeof_shown(cat, key);
            t.extend(defs.values().map(|d| Declared {
                number: d.number,
                keys: [d.name.clone(), d.multirange.clone()],
                oids: {
                    let oid = |k: &str| {
                        cat.oid_of(spg_storage::OidClass::Type, k)
                            .map_or(0, i64::from)
                    };
                    [
                        oid(&d.name),
                        oid(&d.multirange),
                        crate::system_catalog::pg_type_oid(d.subtype),
                    ]
                },
                names: {
                    let (r, m) = (shown(&d.name), shown(&d.multirange));
                    let arrays = [alloc::format!("{r}[]"), alloc::format!("{m}[]")];
                    [
                        intern(r),
                        intern(m),
                        intern(arrays[0].clone()),
                        intern(arrays[1].clone()),
                    ]
                },
                collation: declared(d),
            }));
        });
    }
    #[cfg(not(feature = "std"))]
    let _ = cat;
}

/// While it lives, a text bound compares as a range of the kind entered orders it.
pub(crate) struct Entered(Mode);

pub(crate) fn enter(kind: RangeKind) -> Entered {
    let mode = match kind {
        RangeKind::Sub(RangeSub::Text | RangeSub::Varchar, n) => {
            if with_declared(n, |d| d.collation.is_some()) == Some(true) {
                Mode::Declared(n)
            } else {
                Mode::Database
            }
        }
        _ => Mode::Bytes,
    };
    #[cfg(feature = "std")]
    return Entered(COMPARING.with(|c| c.replace(mode)));
    #[cfg(not(feature = "std"))]
    Entered(mode)
}

/// [`enter`] for a range or multirange value; byte order for any other.
pub(crate) fn enter_value(v: &spg_storage::Value<'_>) -> Entered {
    match v {
        spg_storage::Value::Range { kind, .. } | spg_storage::Value::Multirange { kind, .. } => {
            enter(*kind)
        }
        _ => enter(RangeKind::Int4),
    }
}

impl Drop for Entered {
    fn drop(&mut self) {
        #[cfg(feature = "std")]
        COMPARING.with(|c| c.set(self.0));
    }
}

/// `f` of the range type numbered `n`.
fn with_declared<R>(n: u16, f: impl FnOnce(&Declared) -> R) -> Option<R> {
    #[cfg(feature = "std")]
    return TYPES.with(|t| t.borrow().iter().find(|d| d.number == n).map(f));
    #[cfg(not(feature = "std"))]
    {
        let _ = (n, f);
        None
    }
}

/// `f` of the collation the range being compared orders its text bounds by.
fn with_collation<R>(f: impl FnOnce(&str) -> Option<R>) -> Option<R> {
    #[cfg(feature = "std")]
    return match COMPARING.with(core::cell::Cell::get) {
        Mode::Bytes => None,
        Mode::Database => DATABASE.with(|d| f(d.borrow().as_deref()?)),
        Mode::Declared(n) => with_declared(n, |d| f(d.collation.as_deref()?)).flatten(),
    };
    #[cfg(not(feature = "std"))]
    {
        let _ = f;
        None
    }
}

/// Two text bounds of the range being compared.
pub(crate) fn cmp(a: &str, b: &str) -> Ordering {
    with_collation(|c| crate::collate::compare(c, a, b))
        .unwrap_or_else(|| a.as_bytes().cmp(b.as_bytes()))
}

/// The sort key of a bound of a range of `kind`: a collated text bound
/// sorts by the collation's key, and `None` asks for the plain key.
pub(crate) fn bound_key(
    kind: RangeKind,
    v: &spg_storage::Value<'_>,
) -> Option<crate::orderby::OrderKey> {
    let spg_storage::Value::Text(s) = v else {
        return None;
    };
    let _entered = enter(kind);
    with_collation(|c| crate::collate::sort_key(c, s)).map(crate::orderby::OrderKey::Bytes)
}

/// `name` kept for the life of the process, once however often it is
/// asked for, so a type's name can stand where the built-in types' static
/// names do; what it holds grows with the names, not the statements.
#[cfg(feature = "std")]
fn intern(name: String) -> &'static str {
    static NAMES: std::sync::Mutex<alloc::collections::BTreeSet<&'static str>> =
        std::sync::Mutex::new(alloc::collections::BTreeSet::new());
    let mut names = NAMES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(held) = names.get(name.as_str()) {
        return held;
    }
    let held: &'static str = alloc::boxed::Box::leak(name.into_boxed_str());
    names.insert(held);
    held
}

/// The name of a user range type, its multirange or an array of either.
pub(crate) fn type_name(t: DataType) -> Option<&'static str> {
    let (kind, multi, array) = match t {
        DataType::Range(k) => (k, false, false),
        DataType::Multirange(k) => (k, true, false),
        DataType::ElemArray(spg_storage::ArrayElem::Range(k)) => (k, false, true),
        DataType::ElemArray(spg_storage::ArrayElem::Multirange(k)) => (k, true, true),
        _ => return None,
    };
    with_declared(kind.number()?, |d| {
        d.names[usize::from(multi) + 2 * usize::from(array)]
    })
}

/// The name of the type of a user range or multirange value.
pub(crate) fn value_type_name(v: &spg_storage::Value<'_>) -> Option<&'static str> {
    match v {
        spg_storage::Value::Range { kind, .. } => type_name(DataType::Range(*kind)),
        spg_storage::Value::Multirange { kind, .. } => type_name(DataType::Multirange(*kind)),
        _ => None,
    }
}

/// The oid of a user range or multirange type.
pub(crate) fn type_oid(t: DataType) -> Option<i64> {
    let (kind, multi) = match t {
        DataType::Range(k) => (k, false),
        DataType::Multirange(k) => (k, true),
        _ => return None,
    };
    with_declared(kind.number()?, |d| d.oids[usize::from(multi)])
}

/// Of the user range or multirange type of oid `oid`: whether it is the
/// multirange, its subtype's oid and its range type's oid.
pub(crate) fn user_oid(oid: i64) -> Option<(bool, i64, i64)> {
    #[cfg(feature = "std")]
    return TYPES.with(|t| {
        (t.borrow().iter()).find_map(|d| {
            let multi = match oid {
                o if o == d.oids[0] => false,
                o if o == d.oids[1] => true,
                _ => return None,
            };
            Some((multi, d.oids[2], d.oids[0]))
        })
    });
    #[cfg(not(feature = "std"))]
    {
        let _ = oid;
        None
    }
}

/// The subtype's oid of the range type a call named `name` constructs.
pub(crate) fn constructor_subtype(name: &str) -> Option<i64> {
    let bare = spg_sql::namespace::bare_of(name);
    #[cfg(feature = "std")]
    return TYPES.with(|t| {
        (t.borrow().iter())
            .find(|d| spg_sql::namespace::bare_of(&d.keys[0]).eq_ignore_ascii_case(bare))
            .map(|d| d.oids[2])
    });
    #[cfg(not(feature = "std"))]
    {
        let _ = bare;
        None
    }
}
