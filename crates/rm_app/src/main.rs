#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Ponto de entrada do aplicativo `RustMaps`.

mod about_dialog;
mod analysis_dialog;
mod app;
mod attribute_table;
mod balloon;
mod basemap_dialog;
mod coord_converter;
mod draw_tools;
mod elevation_service;
mod export_image_dialog;
mod export_layer_dialog;
mod import_dialog;
mod labels;
mod network_links;
mod online_layers_dialog;
mod parse_coord;
mod places_panel;
mod profile_panel;
mod search_panel;
mod settings;
mod strings;
mod style_panel;
mod symbology_ui;
mod theme;
mod viewport;
mod wayback_ui;

use app::RustMapsApp;
use geo_types::{Geometry, LineString, Polygon, coord};
use rm_core::{
    AttrValue, Feature, LayerStyle, NodeId, SpatialIndexCache, TreeNode, TreeNodeKind, VectorLayer,
    WorkspaceState, pick_feature,
};
use rm_crs::{CrsSpec, LonLat};
use rm_io::{ExportTarget, ShapefileOptions, TextEncoding, export_shapefile, import_shapefile};
use rm_render::tessellate_layer_cpu;
use std::fs;
use std::path::PathBuf;
use std::time::Instant;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::format::FmtSpan;
use tracing_subscriber::prelude::*;

fn main() -> eframe::Result {
    let profile_mode = std::env::args().any(|arg| arg == "--profile")
        || std::env::var_os("RUSTMAPS_PROFILE").is_some_and(|v| v == "1" || v == "true");
    init_logging(profile_mode);

    if std::env::args().any(|arg| arg == "--self-test") {
        run_self_test();
        return Ok(());
    }

    if std::env::args().any(|arg| arg == "--check-budget") {
        run_budget_check();
        return Ok(());
    }

    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: egui::ViewportBuilder::default()
            .with_title(strings::APP_NAME)
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([800.0, 520.0]),
        ..Default::default()
    };

    eframe::run_native(
        strings::APP_NAME,
        options,
        Box::new(|cc| Ok(Box::new(RustMapsApp::new(cc)))),
    )
}

fn init_logging(profile_mode: bool) {
    let default_level = if profile_mode { "debug" } else { "warn" };
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default_level));

    let fmt_layer = tracing_subscriber::fmt::layer()
        .with_target(profile_mode)
        .with_span_events(if profile_mode {
            FmtSpan::CLOSE
        } else {
            FmtSpan::NONE
        });

    let registry = tracing_subscriber::registry().with(filter).with(fmt_layer);

    #[cfg(feature = "tracy")]
    let registry = registry.with(tracing_tracy::TracyLayer::default());

    let _ = registry.try_init();
}

fn run_self_test() {
    let start = Instant::now();
    let ctx = egui::Context::default();
    let mut app = RustMapsApp::new_headless(&ctx);
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 800.0),
        )),
        ..Default::default()
    };

    let mut out1 = ctx.run_ui(raw.clone(), |ui| app.draw_ui(ui));
    out1.textures_delta.clear();

    let mut out2 = ctx.run_ui(raw, |ui| app.draw_ui(ui));
    assert!(
        !out2.shapes.is_empty(),
        "nenhuma forma renderizada no self-test"
    );
    out2.textures_delta.clear();

    let diag = app.estimated_memory_diagnostics();
    let elapsed_ms = start.elapsed().as_millis();
    println!(
        "SELF_TEST_OK elapsed_ms={elapsed_ms} workspace_bytes={} rtree_bytes={}",
        diag.workspace_bytes, diag.rtree_bytes
    );
}

#[allow(clippy::cast_precision_loss)]
fn run_budget_check() {
    const POLY_COUNT: usize = 100_000;
    let mut layer = VectorLayer::new_empty("Budget100k", LayerStyle::preset_for_index(0));
    layer.features.reserve(POLY_COUNT);
    let cols = 320usize;
    for i in 0..POLY_COUNT {
        let col = (i % cols) as f64;
        let row = (i / cols) as f64;
        let x0 = -50.0 + col * 0.01;
        let y0 = -24.0 + row * 0.01;
        let x1 = x0 + 0.008;
        let y1 = y0 + 0.008;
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
        feat.attributes
            .insert("NOME".to_owned(), AttrValue::Text(format!("Talhão {i}")));
        layer.features.push(feat);
    }

    let tmp_dir = std::env::temp_dir().join(format!("rm_budget_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(&tmp_dir).expect("criar dir temporário");
    let shp_base = tmp_dir.join("lotes_100k.shp");

    let report = export_shapefile(
        ExportTarget::Layer(&layer),
        &shp_base,
        &CrsSpec::Epsg(31983),
        TextEncoding::Utf8,
    )
    .expect("exportar shp 100k");
    let shp_path: PathBuf = report
        .files_written
        .into_iter()
        .find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("shp")))
        .expect("arquivo .shp");

    let opts = ShapefileOptions {
        crs: CrsSpec::Epsg(31983),
        encoding: TextEncoding::Utf8,
        layer_name: Some("Lotes100k".to_owned()),
        style_index: 0,
    };

    let t_import = Instant::now();
    let imported = import_shapefile(&shp_path, &opts).expect("importar shp 100k");
    let shp_import_ms = t_import.elapsed().as_millis();

    let imported_layer = imported
        .layers
        .into_iter()
        .next()
        .expect("camada importada");
    let est_workspace_mb = (imported_layer.estimated_memory_bytes() as f64) / (1024.0 * 1024.0);

    let t_tess = Instant::now();
    let stats = tessellate_layer_cpu(&imported_layer);
    let tessellate_ms = t_tess.elapsed().as_millis();
    let total_ms = shp_import_ms + tessellate_ms;

    let mut workspace = WorkspaceState::default();
    let lid = imported_layer.id;
    let nid = NodeId::new();
    workspace.layers.insert(lid, imported_layer);
    workspace.nodes.insert(
        nid,
        TreeNode {
            id: nid,
            parent: None,
            kind: TreeNodeKind::Layer(lid),
        },
    );
    workspace.root_children.push(nid);

    let probe = LonLat::new(-50.0 + 10.0 * 0.01 + 0.004, -24.0 + 10.0 * 0.01 + 0.004);
    let mut cache = SpatialIndexCache::default();
    let t_cold = Instant::now();
    let hit = pick_feature(&workspace, &mut cache, probe, 13.0);
    let pick_cold_ms = t_cold.elapsed().as_millis();
    assert!(hit.is_some(), "picking deveria encontrar polígono 100k");

    let t_warm = Instant::now();
    for _ in 0..100 {
        let _ = pick_feature(&workspace, &mut cache, probe, 13.0);
    }
    let pick_warm_us = t_warm.elapsed().as_micros() / 100;

    let _ = fs::remove_dir_all(&tmp_dir);

    println!(
        "BUDGET_CHECK_OK features={POLY_COUNT} shp_import_ms={shp_import_ms} tessellate_ms={tessellate_ms} total_ms={total_ms} pick_cold_ms={pick_cold_ms} pick_warm_us={pick_warm_us} est_workspace_mb={est_workspace_mb:.2} poly_verts={} poly_indices={}",
        stats.poly_vertices, stats.poly_indices
    );
}
