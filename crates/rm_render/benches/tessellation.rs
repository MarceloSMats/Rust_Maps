//! Benchmarks `criterion` de tesselação e projeção vetorial (`rm_render`).

use criterion::{BenchmarkId, Criterion, black_box, criterion_group, criterion_main};
use geo_types::{Geometry, LineString, Polygon, coord};
use rm_core::{Feature, LayerStyle, VectorLayer};
use rm_render::tessellate_layer_cpu;

fn build_synthetic_polygons(count: usize) -> VectorLayer {
    let mut layer = VectorLayer::new_empty("BenchPolys", LayerStyle::preset_for_index(0));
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
        let poly = Polygon::new(
            LineString::from(vec![
                coord! { x: x0, y: y0 },
                coord! { x: x1, y: y0 },
                coord! { x: x1, y: y1 },
                coord! { x: x0, y: y1 },
                coord! { x: x0, y: y0 },
            ]),
            vec![],
        );
        layer.features.push(Feature::new(
            format!("Poligono {i}"),
            Geometry::Polygon(poly),
        ));
    }
    layer
}

fn bench_tessellation(c: &mut Criterion) {
    let mut group = c.benchmark_group("tessellate_polygons");
    for count in [1_000usize, 10_000, 100_000] {
        let layer = build_synthetic_polygons(count);
        if count >= 100_000 {
            group.sample_size(10);
        }
        group.bench_with_input(BenchmarkId::from_parameter(count), &layer, |b, lyr| {
            b.iter(|| tessellate_layer_cpu(black_box(lyr)));
        });
    }
    group.finish();
}

criterion_group!(benches, bench_tessellation);
criterion_main!(benches);
