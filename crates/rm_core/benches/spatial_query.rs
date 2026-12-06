//! Benchmarks `criterion` de construção e consulta espacial R-tree (`rm_core`).

use criterion::{BenchmarkId, Criterion, black_box, criterion_group, criterion_main};
use geo_types::{Geometry, LineString, Polygon, coord};
use rm_core::{
    Feature, LayerStyle, NodeId, SpatialIndexCache, TreeNode, TreeNodeKind, VectorLayer,
    WorkspaceState, pick_feature,
};
use rm_crs::LonLat;

fn build_workspace(count: usize) -> (WorkspaceState, LonLat) {
    let mut state = WorkspaceState::default();
    let mut layer = VectorLayer::new_empty("SpatialBench", LayerStyle::preset_for_index(0));
    layer.features.reserve(count);
    let cols = 320usize;
    for i in 0..count {
        #[allow(clippy::cast_precision_loss)]
        let col = (i % cols) as f64;
        #[allow(clippy::cast_precision_loss)]
        let row = (i / cols) as f64;
        let x0 = -50.0 + col * 0.02;
        let y0 = -25.0 + row * 0.02;
        let x1 = x0 + 0.015;
        let y1 = y0 + 0.015;
        layer.features.push(Feature::new(
            format!("F{i}"),
            Geometry::Polygon(Polygon::new(
                LineString::from(vec![
                    coord! { x: x0, y: y0 },
                    coord! { x: x1, y: y0 },
                    coord! { x: x1, y: y1 },
                    coord! { x: x0, y: y1 },
                    coord! { x: x0, y: y0 },
                ]),
                vec![],
            )),
        ));
    }

    let lid = layer.id;
    let nid = NodeId::new();
    state.layers.insert(lid, layer);
    state.nodes.insert(
        nid,
        TreeNode {
            id: nid,
            parent: None,
            kind: TreeNodeKind::Layer(lid),
        },
    );
    state.root_children.push(nid);

    // Ponto exatamente sobre um polígono intermediário.
    let probe = LonLat::new(-50.0 + 10.0 * 0.02 + 0.007, -25.0 + 10.0 * 0.02 + 0.007);
    (state, probe)
}

fn bench_spatial_query(c: &mut Criterion) {
    let mut group = c.benchmark_group("spatial_rtree");

    for count in [10_000usize, 100_000] {
        let (state, probe) = build_workspace(count);

        if count >= 100_000 {
            group.sample_size(10);
        }
        group.bench_with_input(
            BenchmarkId::new("cold_build_and_pick", count),
            &state,
            |b, st| {
                b.iter(|| {
                    let mut cache = SpatialIndexCache::default();
                    pick_feature(black_box(st), &mut cache, probe, 13.0)
                });
            },
        );

        let mut warm_cache = SpatialIndexCache::default();
        let _ = pick_feature(&state, &mut warm_cache, probe, 13.0);
        group.bench_with_input(BenchmarkId::new("warm_pick", count), &state, |b, st| {
            b.iter(|| pick_feature(black_box(st), &mut warm_cache, probe, 13.0));
        });
    }

    group.finish();
}

criterion_group!(benches, bench_spatial_query);
criterion_main!(benches);
