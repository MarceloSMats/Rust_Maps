//! Benchmarks `criterion` de importação Shapefile com reprojeção (`rm_io`).

use criterion::{Criterion, black_box, criterion_group, criterion_main};
use geo_types::{Geometry, LineString, Polygon, coord};
use rm_core::{AttrValue, Feature, LayerStyle, VectorLayer};
use rm_crs::CrsSpec;
use rm_io::{ExportTarget, ShapefileOptions, TextEncoding, export_shapefile, import_shapefile};
use std::fs;
use std::path::PathBuf;

fn build_synthetic_layer(count: usize) -> VectorLayer {
    let mut layer = VectorLayer::new_empty("BenchShp", LayerStyle::preset_for_index(0));
    layer.features.reserve(count);
    let cols = 100usize;
    for i in 0..count {
        #[allow(clippy::cast_precision_loss)]
        let col = (i % cols) as f64;
        #[allow(clippy::cast_precision_loss)]
        let row = (i / cols) as f64;
        let x0 = -47.0 + col * 0.004;
        let y0 = -23.0 + row * 0.004;
        let x1 = x0 + 0.003;
        let y1 = y0 + 0.003;
        let mut feat = Feature::new(
            format!("Lote {i}"),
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
        );
        feat.attributes.insert(
            "NOME".to_owned(),
            AttrValue::Text(format!("Fazenda São José {i}")),
        );
        feat.attributes
            .insert("AREA_HA".to_owned(), AttrValue::Float(12.5));
        layer.features.push(feat);
    }
    layer
}

fn bench_import_shapefile_10k(c: &mut Criterion) {
    let dir = std::env::temp_dir().join("rm_bench_shp_10k");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("criar dir temporário");
    let base_path = dir.join("lotes_utm.shp");

    let layer = build_synthetic_layer(10_000);
    let report = export_shapefile(
        ExportTarget::Layer(&layer),
        &base_path,
        &CrsSpec::Epsg(31983),
        TextEncoding::Utf8,
    )
    .expect("exportar shp sintético");

    let shp_path: PathBuf = report
        .files_written
        .into_iter()
        .find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("shp")))
        .expect("arquivo .shp gerado");

    let opts = ShapefileOptions {
        crs: CrsSpec::Epsg(31983),
        encoding: TextEncoding::Utf8,
        layer_name: Some("Bench10k".to_owned()),
        style_index: 0,
    };

    let mut group = c.benchmark_group("import_shapefile");
    group.sample_size(10);
    group.bench_function("10k_polygons_sirgas_utm23s", |b| {
        b.iter(|| import_shapefile(black_box(&shp_path), black_box(&opts)).expect("importar shp"));
    });
    group.finish();

    let _ = fs::remove_dir_all(&dir);
}

criterion_group!(benches, bench_import_shapefile_10k);
criterion_main!(benches);
