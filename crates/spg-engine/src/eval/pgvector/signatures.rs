//! pgvector's overloads, and the choice PostgreSQL makes among them for a
//! call's argument types: an exact match wins over an implicit cast, an
//! untyped literal takes any type, and a tie is refused as not unique.
//! `sparsevec`, which SPG lacks, keeps its `l2_norm` listed: a vector
//! casts implicitly to it as to a halfvec, so `l2_norm(vector)` is not
//! unique.

use spg_storage::{DataType, VecEncoding};

/// A parameter's type.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum P {
    Vector,
    Half,
    Sparse,
    Bit,
    Int,
    Bool,
    Float8s,
    Ints,
    Reals,
    Numerics,
}

/// A result's type.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum R {
    Int,
    Float,
    Vector,
    Half,
    Bit,
    Reals,
}

use P::{Bit, Bool, Float8s, Half, Int, Ints, Numerics, Reals, Sparse, Vector};

const ARRAYS: [P; 4] = [Ints, Reals, Float8s, Numerics];

/// Every overload: name, parameters, result.
pub(super) static OVERLOADS: &[(&str, &[P], R)] = &[
    ("vector_dims", &[Vector], R::Int),
    ("vector_dims", &[Half], R::Int),
    ("vector_norm", &[Vector], R::Float),
    ("l2_norm", &[Half], R::Float),
    ("l2_norm", &[Sparse], R::Float),
    ("l2_normalize", &[Vector], R::Vector),
    ("l2_normalize", &[Half], R::Half),
    ("binary_quantize", &[Vector], R::Bit),
    ("binary_quantize", &[Half], R::Bit),
    ("subvector", &[Vector, Int, Int], R::Vector),
    ("subvector", &[Half, Int, Int], R::Half),
    ("hamming_distance", &[Bit, Bit], R::Float),
    ("jaccard_distance", &[Bit, Bit], R::Float),
    ("vector_avg", &[Float8s], R::Vector),
    ("halfvec_avg", &[Float8s], R::Half),
    ("vector_to_float4", &[Vector, Int, Bool], R::Reals),
    ("halfvec_to_float4", &[Half, Int, Bool], R::Reals),
    ("vector_to_halfvec", &[Vector, Int, Bool], R::Half),
    ("halfvec_to_vector", &[Half, Int, Bool], R::Vector),
    ("vector", &[Vector, Int, Bool], R::Vector),
    ("halfvec", &[Half, Int, Bool], R::Half),
];

/// The distances every element type has, and each type's own functions.
const DISTANCES: [&str; 4] = [
    "l2_distance",
    "inner_product",
    "cosine_distance",
    "l1_distance",
];
const OWN: [&str; 8] = [
    "add",
    "sub",
    "mul",
    "concat",
    "l2_squared_distance",
    "negative_inner_product",
    "spherical_distance",
    "cmp",
];

/// Whether `name` is one of pgvector's functions.
pub(super) fn known(name: &str) -> bool {
    crate::bump_counter!(crate::cost_counters::PGVECTOR_NAME_LOOKUPS);
    overloads(name).next().is_some()
}

/// The overloads named `name`, with the families written out.
fn overloads(name: &str) -> impl Iterator<Item = (alloc::vec::Vec<P>, R)> + '_ {
    let listed = OVERLOADS
        .iter()
        .filter(move |(n, ..)| *n == name)
        .map(|(_, ps, r)| (ps.to_vec(), *r));
    let distance = DISTANCES
        .contains(&name)
        .then_some([(Vector, R::Float), (Half, R::Float)])
        .into_iter()
        .flatten()
        .map(|(p, r)| (alloc::vec![p, p], r));
    let own = [("vector_", Vector, R::Vector), ("halfvec_", Half, R::Half)]
        .into_iter()
        .filter_map(move |(prefix, p, r)| {
            let rest = name
                .strip_prefix(prefix)
                .filter(|rest| OWN.contains(rest))?;
            let r = if rest == "cmp" {
                R::Int
            } else if rest.ends_with("distance") || rest.ends_with("product") {
                R::Float
            } else {
                r
            };
            Some((alloc::vec![p, p], r))
        });
    let from_array = [
        ("array_to_vector", R::Vector),
        ("array_to_halfvec", R::Half),
    ]
    .into_iter()
    .filter(move |(n, _)| *n == name)
    .flat_map(|(_, r)| ARRAYS.map(|a| (alloc::vec![a, Int, Bool], r)));
    listed.chain(distance).chain(own).chain(from_array)
}

/// Whether an argument of type `t` fits `p`: `Some(true)` exactly,
/// `Some(false)` through an implicit cast.
fn fits(t: DataType, p: P) -> Option<bool> {
    use DataType as D;
    let vector = |e: VecEncoding| e != VecEncoding::F16;
    match (t, p) {
        (D::Vector { encoding, .. }, Vector) if vector(encoding) => Some(true),
        (D::Vector { encoding, .. }, Half) => Some(!vector(encoding)),
        (D::Vector { .. }, Sparse) => Some(false),
        (D::Bit(_), Bit) | (D::Int, Int) | (D::Bool, Bool) => Some(true),
        (D::BitVarying(_), Bit) | (D::SmallInt, Int) => Some(false),
        (D::FloatArray, Float8s) | (D::IntArray, Ints) | (D::RealArray, Reals) => Some(true),
        (D::NumericArray, Numerics) => Some(true),
        // an array casts implicitly as its elements do
        (D::RealArray, Float8s) | (D::NumericArray, Reals | Float8s) => Some(false),
        (D::SmallIntArray | D::IntArray | D::BigIntArray, Reals | Float8s | Numerics) => {
            Some(false)
        }
        _ => None,
    }
}

/// Why no overload was chosen.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Refusal {
    /// none takes these types: `function …(…) does not exist`
    Missing,
    /// more than one does, equally well
    NotUnique,
}

/// The overload PostgreSQL calls for arguments of `types`, `None` being
/// an untyped literal.
pub(super) fn resolve(
    name: &str,
    types: &[Option<DataType>],
) -> Result<(alloc::vec::Vec<P>, R), Refusal> {
    let scored: alloc::vec::Vec<(usize, (alloc::vec::Vec<P>, R))> = overloads(name)
        .filter(|(ps, _)| ps.len() == types.len())
        .filter_map(|o| {
            let mut exact = 0;
            for (t, p) in types.iter().zip(&o.0) {
                if let Some(t) = t {
                    exact += usize::from(fits(*t, *p)?);
                }
            }
            Some((exact, o))
        })
        .collect();
    let best = scored
        .iter()
        .map(|(e, _)| *e)
        .max()
        .ok_or(Refusal::Missing)?;
    let mut top = scored.into_iter().filter(|(e, _)| *e == best);
    let chosen = top.next().expect("the best is one of them").1;
    if top.next().is_some() {
        return Err(Refusal::NotUnique);
    }
    Ok(chosen)
}

/// The type an untyped literal is read as for `p`.
pub(super) fn written(p: P) -> &'static str {
    match p {
        Vector => "vector",
        Half | Sparse => "halfvec",
        Bit => "bit varying",
        Int => "integer",
        Bool => "boolean",
        Float8s => "float8_array",
        Ints => "int4_array",
        Reals => "float4_array",
        Numerics => "numeric_array",
    }
}
