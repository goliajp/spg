//! Recall@10 of an HNSW graph against the exact answer, per distance, on
//! a sparse graph (8 neighbours, 48 dimensions) where a weaker build shows.
//! Here each distance finds 0.88–0.90 of the true neighbours; a graph built
//! on L2 distances for cosine or inner product found 0.77–0.81, and
//! pgvector's search width cut to 16 found 0.64–0.68.

use alloc::vec::Vec;

use super::*;

fn next(state: &mut u64) -> f32 {
    *state = state
        .wrapping_add(0x9E37_79B9_7F4A_7C15)
        .wrapping_mul(0xBF58_476D_1CE4_E5B9);
    #[allow(clippy::cast_precision_loss)]
    let u = ((*state >> 32) as u32 as f32) / (u32::MAX as f32);
    2.0 * u - 1.0
}

fn recall(metric: NswMetric) -> f32 {
    const DIM: usize = 48;
    let mut seed: u64 = 0x5EED_0F1D;
    let corpus: Vec<Vec<f32>> = (0..2000)
        .map(|_| (0..DIM).map(|_| next(&mut seed)).collect())
        .collect();
    let queries: Vec<Vec<f32>> = (0..30)
        .map(|_| (0..DIM).map(|_| next(&mut seed)).collect())
        .collect();
    let mut cat = Catalog::new();
    let ty = DataType::Vector {
        dim: u32::try_from(DIM).unwrap(),
        encoding: VecEncoding::F32,
    };
    cat.create_table(TableSchema::new(
        "vecs",
        alloc::vec![
            ColumnSchema::new("id", DataType::Int, false),
            ColumnSchema::new("v", ty, false),
        ],
    ))
    .unwrap();
    let t = cat.get_mut("vecs").unwrap();
    for (i, v) in corpus.iter().enumerate() {
        let row = alloc::vec![
            Value::Int(i32::try_from(i).unwrap()),
            Value::vector(v.clone())
        ];
        t.insert(Row::new(row)).unwrap();
    }
    t.add_nsw_index("v_idx".into(), "v", 8, metric).unwrap();
    let table = cat.get("vecs").unwrap();
    // every node keeps a full layer 0: where diversity alone would leave
    // slots empty, the closest pruned candidates fill them
    let IndexKind::Nsw(g) = &table.indices()[0].kind else {
        panic!("an HNSW index");
    };
    let short = g.layers[0].iter().filter(|n| n.len() < g.m_max_0).count();
    assert_eq!(
        short, 0,
        "{metric:?}: {short} nodes below {} neighbours",
        g.m_max_0
    );
    let mut found = 0_usize;
    for q in &queries {
        let mut exact: Vec<(f32, usize)> = corpus
            .iter()
            .enumerate()
            .map(|(i, v)| (metric_distance(metric, v, q), i))
            .collect();
        exact.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(core::cmp::Ordering::Equal));
        let exact: Vec<usize> = exact.into_iter().take(10).map(|(_, i)| i).collect();
        found += nsw_query(table, "v_idx", q, 10, metric)
            .iter()
            .filter(|h| exact.contains(h))
            .count();
    }
    #[allow(clippy::cast_precision_loss)]
    let r = found as f32 / (10.0 * queries.len() as f32);
    r
}

#[test]
fn each_distance_finds_its_true_neighbours() {
    let got: Vec<(NswMetric, f32)> = [NswMetric::L2, NswMetric::Cosine, NswMetric::InnerProduct]
        .into_iter()
        .map(|m| (m, recall(m)))
        .collect();
    assert!(got.iter().all(|(_, r)| *r >= 0.85), "{got:?}");
}
