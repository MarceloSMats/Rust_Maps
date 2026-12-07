//! Testes integrados de ida-e-volta (exportar → reimportar) para os exportadores
//! vetoriais de `rm_io` (`KML`/`KMZ`, `SHP`, `GPKG`, `CSV`).

use geo_types::{Geometry, LineString, Point, Polygon, coord};
use rm_core::{
    AttrValue, CategoryRule, ColorRgba, CommandHistory, Feature, GroundOverlay, LayerStyle, NodeId,
    Symbology, TreeNodeKind, VectorLayer, WorkspaceCommand, WorkspaceState,
};
use rm_crs::CrsSpec;
use rm_io::{
    CsvExportMode, CsvExportOptions, CsvOptions, ExportError, ExportTarget, GpkgOptions,
    KmlOptions, ShapefileOptions, TextEncoding, export_csv, export_gpkg, export_kml_or_kmz,
    export_shapefile, import_csv, import_gpkg, import_kml_or_kmz, import_shapefile, inspect_csv,
    inspect_gpkg, inspect_shapefile,
};
use rusqlite::Connection;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::path::PathBuf;
use zip::ZipArchive;

fn fresh_temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rustmaps_export_test_{name}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("criar dir temporário");
    dir
}

fn build_kml_test_workspace() -> WorkspaceState {
    let mut state = WorkspaceState::default();
    let mut history = CommandHistory::default();

    let root_folder = NodeId::new();
    let sub_folder = NodeId::new();
    let first_layer_node = NodeId::new();
    let second_layer_node = NodeId::new();

    assert!(history.execute(
        WorkspaceCommand::CreateFolder {
            node_id: root_folder,
            parent: None,
            index: 0,
            name: "Fazenda Modelo".to_owned(),
        },
        &mut state,
    ));
    assert!(history.execute(
        WorkspaceCommand::CreateFolder {
            node_id: sub_folder,
            parent: Some(root_folder),
            index: 0,
            name: "Setor Sul".to_owned(),
        },
        &mut state,
    ));

    let mut layer_a = VectorLayer::new_empty("Talhões", LayerStyle::preset_for_index(0));
    let custom_style = LayerStyle {
        stroke_color: ColorRgba::from_rgba(16, 185, 129, 255),
        stroke_width_px: 3.5,
        fill_color: ColorRgba::from_rgba(16, 185, 129, 120),
        point_color: ColorRgba::from_rgba(244, 63, 94, 255),
        point_radius_px: 9.0,
        point_stroke_color: ColorRgba::WHITE,
    };
    layer_a.symbology = Symbology::Categorized {
        field: "cultura".to_owned(),
        categories: vec![CategoryRule {
            value: "Soja".to_owned(),
            label: "Soja".to_owned(),
            style: custom_style,
            visible: true,
        }],
        default_style: layer_a.style,
    };

    let mut poly_feat = Feature::new(
        "Talhão 01",
        Geometry::Polygon(Polygon::new(
            LineString::from(vec![
                coord! { x: -47.90, y: -15.80 },
                coord! { x: -47.80, y: -15.80 },
                coord! { x: -47.80, y: -15.90 },
                coord! { x: -47.90, y: -15.90 },
                coord! { x: -47.90, y: -15.80 },
            ]),
            vec![],
        )),
    );
    "Área irrigada".clone_into(&mut poly_feat.description);
    poly_feat
        .attributes
        .insert("cultura".to_owned(), AttrValue::Text("Soja".to_owned()));
    poly_feat
        .attributes
        .insert("area_ha".to_owned(), AttrValue::Float(142.5));
    layer_a.features.push(poly_feat);

    let mut pt_feat = Feature::new("Sede", Geometry::Point(Point::new(-47.85, -15.85)));
    pt_feat.icon_href = Some("files/sede.png".to_owned());
    pt_feat.style_override = Some(custom_style);
    layer_a.features.push(pt_feat);
    layer_a
        .embedded_icons
        .insert("files/sede.png".to_owned(), vec![137, 80, 78, 71, 42, 99]);

    let layer_b = build_overlay_layer();

    assert!(history.execute(
        WorkspaceCommand::CreateLayer {
            node_id: first_layer_node,
            parent: Some(sub_folder),
            index: 0,
            layer: layer_a,
        },
        &mut state,
    ));
    assert!(history.execute(
        WorkspaceCommand::CreateLayer {
            node_id: second_layer_node,
            parent: Some(root_folder),
            index: 1,
            layer: layer_b,
        },
        &mut state,
    ));
    state
}

fn build_overlay_layer() -> VectorLayer {
    let mut layer_b = VectorLayer::new_empty("Cartas", LayerStyle::preset_for_index(1));
    layer_b.ground_overlays.push(GroundOverlay {
        name: "Ortofoto 2026".to_owned(),
        description: "Voo drone".to_owned(),
        north: -15.70,
        south: -15.90,
        east: -47.70,
        west: -47.90,
        rotation_deg: 10.0,
        href: "files/ortofoto.png".to_owned(),
        opacity: 0.8,
        image_bytes: Some(vec![137, 80, 78, 71, 7, 8, 9]),
    });
    layer_b
}

#[test]
fn roundtrip_kml_com_pastas_aninhadas_e_aviso_ativos() {
    let dir = fresh_temp_dir("kml");
    let state = build_kml_test_workspace();

    let kml_path = dir.join("fazenda.kml");
    let report =
        export_kml_or_kmz(ExportTarget::Workspace(&state), &kml_path, false).expect("exportar kml");
    assert_eq!(report.files_written, vec![kml_path.clone()]);
    assert_eq!(report.layer_count, 2);
    assert_eq!(report.feature_count, 3);
    assert_ne!(report.warnings, [] as [String; 0]);

    let imported = import_kml_or_kmz(
        &kml_path,
        &KmlOptions {
            style_index: 0,
            layer_name: None,
        },
    )
    .expect("reimportar kml");
    assert_eq!(imported.layers.len(), 2);
    assert!(imported.nodes.iter().any(|n| matches!(
        &n.kind,
        TreeNodeKind::Folder(f) if f.name == "Fazenda Modelo"
    )));
    assert!(imported.nodes.iter().any(|n| matches!(
        &n.kind,
        TreeNodeKind::Folder(f) if f.name == "Setor Sul"
    )));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn roundtrip_kmz_com_pastas_estilos_extended_data_e_icone_embutido() {
    let dir = fresh_temp_dir("kmz");
    let state = build_kml_test_workspace();

    let kmz_path = dir.join("fazenda.kmz");
    let report =
        export_kml_or_kmz(ExportTarget::Workspace(&state), &kmz_path, true).expect("exportar kmz");
    assert_eq!(report.files_written, vec![kmz_path.clone()]);
    assert_eq!(report.warnings, [] as [String; 0]);

    let archive = ZipArchive::new(File::open(&kmz_path).unwrap()).unwrap();
    let names: Vec<String> = (0..archive.len())
        .filter_map(|i| {
            archive
                .name_for_index(i)
                .and_then(Result::ok)
                .map(Cow::into_owned)
        })
        .collect();
    assert!(names.contains(&"doc.kml".to_owned()));
    assert!(names.contains(&"files/sede.png".to_owned()));
    assert!(names.contains(&"files/ortofoto.png".to_owned()));
    drop(archive);

    let imported = import_kml_or_kmz(
        &kmz_path,
        &KmlOptions {
            style_index: 0,
            layer_name: None,
        },
    )
    .expect("reimportar kmz");
    let talhoes = imported
        .layers
        .iter()
        .find(|l| l.name == "Talhões")
        .expect("camada Talhões");
    assert_eq!(talhoes.features.len(), 2);
    assert_eq!(talhoes.features[0].name, "Talhão 01");
    assert_eq!(talhoes.features[0].description, "Área irrigada");
    assert_eq!(
        talhoes.features[0].attributes.get("cultura"),
        Some(&AttrValue::Text("Soja".to_owned()))
    );
    assert_eq!(
        talhoes.features[0].attributes.get("area_ha"),
        Some(&AttrValue::Float(142.5))
    );
    assert_eq!(
        talhoes.style.stroke_color,
        ColorRgba::from_rgba(16, 185, 129, 255)
    );
    assert_eq!(
        talhoes.features[1].icon_href.as_deref(),
        Some("files/sede.png")
    );
    assert_eq!(
        talhoes.embedded_icons.get("files/sede.png"),
        Some(&vec![137, 80, 78, 71, 42, 99])
    );

    let cartas = imported
        .layers
        .iter()
        .find(|l| l.name == "Cartas")
        .expect("camada Cartas");
    assert_eq!(cartas.ground_overlays.len(), 1);
    assert_eq!(
        cartas.ground_overlays[0].image_bytes,
        Some(vec![137, 80, 78, 71, 7, 8, 9])
    );

    let _ = fs::remove_dir_all(&dir);
}

fn build_mixed_shp_layer() -> VectorLayer {
    let mut layer = VectorLayer::new_empty("Cadastro Rural", LayerStyle::preset_for_index(0));

    let mut f_pt = Feature::new(
        "Estação São José",
        Geometry::Point(Point::new(-46.6333, -23.5505)),
    );
    f_pt.attributes.insert(
        "Município de Origem".to_owned(),
        AttrValue::Text("São Paulo — Região Área 1".to_owned()),
    );
    f_pt.attributes.insert(
        "Município Atual".to_owned(),
        AttrValue::Text("Capital".to_owned()),
    );
    f_pt.attributes
        .insert("ativo".to_owned(), AttrValue::Bool(true));

    let mut f_line = Feature::new(
        "Cerca Divisa",
        Geometry::LineString(LineString::from(vec![
            coord! { x: -46.640, y: -23.555 },
            coord! { x: -46.630, y: -23.550 },
        ])),
    );
    f_line
        .attributes
        .insert("comprimento_m".to_owned(), AttrValue::Float(1150.25));

    let mut f_poly = Feature::new(
        "Gleba Ação",
        Geometry::Polygon(Polygon::new(
            LineString::from(vec![
                coord! { x: -46.640, y: -23.560 },
                coord! { x: -46.630, y: -23.560 },
                coord! { x: -46.630, y: -23.550 },
                coord! { x: -46.640, y: -23.550 },
                coord! { x: -46.640, y: -23.560 },
            ]),
            vec![],
        )),
    );
    f_poly
        .attributes
        .insert("area_ha".to_owned(), AttrValue::Float(112.5));

    layer.features.push(f_pt);
    layer.features.push(f_line);
    layer.features.push(f_poly);
    layer
}

#[test]
fn roundtrip_shapefile_sirgas_2000_utm_latin1_e_divisao_por_tipo() {
    let dir = fresh_temp_dir("shp_utm_split");
    let layer = build_mixed_shp_layer();

    let base_shp = dir.join("cadastro.shp");
    let report = export_shapefile(
        ExportTarget::Layer(&layer),
        &base_shp,
        &CrsSpec::Epsg(31983),
        TextEncoding::Windows1252,
    )
    .expect("exportar shp misto");

    assert_eq!(report.feature_count, 3);
    assert_eq!(report.layer_count, 1);
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.contains("_pontos") && w.contains("_linhas") && w.contains("_poligonos"))
    );

    let shp_pontos = dir.join("cadastro_pontos.shp");
    assert!(shp_pontos.is_file());
    assert!(dir.join("cadastro_linhas.shp").is_file());
    let shp_polis = dir.join("cadastro_poligonos.shp");
    assert!(shp_polis.is_file());

    let insp = inspect_shapefile(&shp_pontos, None).expect("inspecionar pontos");
    assert_eq!(
        insp.detected_crs.as_ref().map(|c| &c.spec),
        Some(&CrsSpec::Epsg(31983))
    );
    assert!(insp.from_cpg);
    assert_eq!(insp.detected_encoding, TextEncoding::Windows1252);
    assert!(
        insp.preview_columns
            .iter()
            .all(|c| c.len() <= 10 && c.is_ascii())
    );
    let unique_cols: HashSet<&str> = insp.preview_columns.iter().map(String::as_str).collect();
    assert_eq!(unique_cols.len(), insp.preview_columns.len());

    let re_pts = import_shapefile(
        &shp_pontos,
        &ShapefileOptions {
            crs: insp.detected_crs.unwrap().spec,
            encoding: insp.detected_encoding,
            layer_name: None,
            style_index: 0,
        },
    )
    .expect("reimportar pontos");
    let pt = &re_pts.layers[0].features[0];
    assert_eq!(pt.name, "Estação São José");
    if let Geometry::Point(p) = pt.geometry {
        assert!((p.x() - (-46.6333)).abs() < 1e-4);
        assert!((p.y() - (-23.5505)).abs() < 1e-4);
    } else {
        panic!("esperava ponto");
    }
    assert!(
        pt.attributes
            .values()
            .any(|v| matches!(v, AttrValue::Text(s) if s == "São Paulo — Região Área 1"))
    );
    assert!(
        pt.attributes
            .values()
            .any(|v| matches!(v, AttrValue::Bool(true)))
    );

    let re_polys = import_shapefile(
        &shp_polis,
        &ShapefileOptions {
            crs: CrsSpec::Epsg(31983),
            encoding: TextEncoding::Windows1252,
            layer_name: None,
            style_index: 0,
        },
    )
    .expect("reimportar poligonos");
    assert_eq!(re_polys.layers[0].features.len(), 1);
    let bounds = re_polys.layers[0].bounds_wgs84().unwrap();
    assert!((bounds[0] - (-46.640)).abs() < 1e-3);
    assert!((bounds[2] - (-46.630)).abs() < 1e-3);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn roundtrip_shapefile_familia_unica_sem_sufixo() {
    let dir = fresh_temp_dir("shp_single");
    let mut only_pts = VectorLayer::new_empty("Pontos", LayerStyle::preset_for_index(0));
    only_pts.features.push(Feature::new(
        "Único",
        Geometry::Point(Point::new(-46.6333, -23.5505)),
    ));
    let single_shp = dir.join("apenas_pontos.shp");
    let report = export_shapefile(
        ExportTarget::Layer(&only_pts),
        &single_shp,
        &CrsSpec::wgs84(),
        TextEncoding::Utf8,
    )
    .expect("exportar shp único");
    assert!(single_shp.is_file());
    assert_eq!(report.warnings, [] as [String; 0]);

    let _ = fs::remove_dir_all(&dir);
}

fn build_gpkg_test_workspace() -> WorkspaceState {
    let mut state = WorkspaceState::default();
    let mut history = CommandHistory::default();

    let mut l1 = VectorLayer::new_empty("Municípios & Sedes", LayerStyle::preset_for_index(0));
    let mut p1 = Feature::new("São Paulo", Geometry::Point(Point::new(-46.6333, -23.5505)));
    "Capital paulista".clone_into(&mut p1.description);
    p1.attributes
        .insert("populacao".to_owned(), AttrValue::Int(11_451_245));
    p1.attributes
        .insert("pib_bi".to_owned(), AttrValue::Float(828.9));
    p1.attributes
        .insert("capital".to_owned(), AttrValue::Bool(true));
    l1.features.push(p1);

    let mut l2 = VectorLayer::new_empty("Talhões SIGEF", LayerStyle::preset_for_index(1));
    let mut poly = Feature::new(
        "Fazenda Boa Vista",
        Geometry::Polygon(Polygon::new(
            LineString::from(vec![
                coord! { x: -46.640, y: -23.560 },
                coord! { x: -46.630, y: -23.560 },
                coord! { x: -46.630, y: -23.550 },
                coord! { x: -46.640, y: -23.550 },
                coord! { x: -46.640, y: -23.560 },
            ]),
            vec![],
        )),
    );
    poly.attributes
        .insert("codigo".to_owned(), AttrValue::Text("SIGEF-991".to_owned()));
    l2.features.push(poly);

    assert!(history.execute(
        WorkspaceCommand::CreateLayer {
            node_id: NodeId::new(),
            parent: None,
            index: 0,
            layer: l1,
        },
        &mut state,
    ));
    assert!(history.execute(
        WorkspaceCommand::CreateLayer {
            node_id: NodeId::new(),
            parent: None,
            index: 1,
            layer: l2,
        },
        &mut state,
    ));
    state
}

#[test]
fn roundtrip_geopackage_multicamada_com_atributos_tipados() {
    let dir = fresh_temp_dir("gpkg");
    let state = build_gpkg_test_workspace();

    let gpkg_path = dir.join("exportacao_sigef.gpkg");
    let rep = export_gpkg(
        ExportTarget::Workspace(&state),
        &gpkg_path,
        &CrsSpec::Epsg(31983),
    )
    .expect("exportar gpkg");
    assert_eq!(rep.layer_count, 2);
    assert_eq!(rep.feature_count, 2);

    let conn = Connection::open(&gpkg_path).unwrap();
    let app_id: u32 = conn
        .query_row("PRAGMA application_id", [], |r| r.get(0))
        .unwrap();
    assert_eq!(app_id, 0x4750_4B47);
    drop(conn);

    let insp = inspect_gpkg(&gpkg_path).expect("inspecionar gpkg");
    assert_eq!(insp.tables.len(), 2);
    assert!(insp.tables.iter().all(|t| t.srs_id == 31983));

    let table_names: Vec<String> = insp.tables.iter().map(|t| t.table_name.clone()).collect();
    let re = import_gpkg(
        &gpkg_path,
        &GpkgOptions {
            selected_tables: table_names,
            crs_overrides: HashMap::new(),
            style_index: 0,
        },
    )
    .expect("reimportar gpkg");
    assert_eq!(re.layers.len(), 2);

    let re_mun = re
        .layers
        .iter()
        .find(|l| l.name == "Municípios & Sedes")
        .unwrap();
    assert_eq!(re_mun.features[0].name, "São Paulo");
    assert_eq!(
        re_mun.features[0].attributes.get("populacao"),
        Some(&AttrValue::Int(11_451_245))
    );
    assert_eq!(
        re_mun.features[0].attributes.get("pib_bi"),
        Some(&AttrValue::Float(828.9))
    );
    assert_eq!(
        re_mun.features[0].attributes.get("descricao"),
        Some(&AttrValue::Text("Capital paulista".to_owned()))
    );
    if let Geometry::Point(p) = re_mun.features[0].geometry {
        assert!((p.x() - (-46.6333)).abs() < 1e-4);
        assert!((p.y() - (-23.5505)).abs() < 1e-4);
    } else {
        panic!("esperava ponto");
    }

    let _ = fs::remove_dir_all(&dir);
}

fn build_csv_test_layer() -> VectorLayer {
    let mut layer = VectorLayer::new_empty("Pontos e Áreas", LayerStyle::preset_for_index(0));

    let mut f1 = Feature::new(
        "Marco Zero",
        Geometry::Point(Point::new(-46.6333, -23.5505)),
    );
    "Praça da Sé".clone_into(&mut f1.description);
    f1.attributes.insert(
        "municipio".to_owned(),
        AttrValue::Text("São Paulo".to_owned()),
    );
    f1.attributes
        .insert("altitude".to_owned(), AttrValue::Int(760));

    let mut f2 = Feature::new(
        "Parque Ibirapuera",
        Geometry::Polygon(Polygon::new(
            LineString::from(vec![
                coord! { x: -46.662, y: -23.592 },
                coord! { x: -46.652, y: -23.592 },
                coord! { x: -46.652, y: -23.582 },
                coord! { x: -46.662, y: -23.582 },
                coord! { x: -46.662, y: -23.592 },
            ]),
            vec![],
        )),
    );
    f2.attributes.insert(
        "municipio".to_owned(),
        AttrValue::Text("São Paulo".to_owned()),
    );

    layer.features.push(f1);
    layer.features.push(f2);
    layer
}

#[test]
fn roundtrip_csv_latlon() {
    let dir = fresh_temp_dir("csv_latlon");
    let layer = build_csv_test_layer();

    let latlon_path = dir.join("pontos_latlon.csv");
    let report = export_csv(
        ExportTarget::Layer(&layer),
        &latlon_path,
        &CsvExportOptions {
            geometry_mode: CsvExportMode::LatLon,
            delimiter: b';',
            target_crs: CrsSpec::wgs84(),
            encoding: TextEncoding::Utf8,
            utf8_bom: true,
        },
    )
    .expect("exportar csv latlon");
    assert_eq!(report.feature_count, 2);
    assert!(report.warnings.iter().any(|w| w.contains("âncora")));
    assert!(
        fs::read(&latlon_path)
            .unwrap()
            .starts_with(&[0xEF, 0xBB, 0xBF])
    );

    let insp = inspect_csv(&latlon_path, None, None).expect("inspecionar csv latlon");
    assert_eq!(insp.delimiter, b';');
    let imported = import_csv(
        &latlon_path,
        &CsvOptions {
            encoding: insp.encoding,
            delimiter: insp.delimiter,
            has_headers: true,
            geometry_mode: insp.suggested_mode.unwrap(),
            crs: CrsSpec::wgs84(),
            layer_name: None,
            style_index: 0,
        },
    )
    .expect("reimportar csv latlon");
    assert_eq!(imported.layers[0].features.len(), 2);
    assert_eq!(imported.layers[0].features[0].name, "Marco Zero");
    assert_eq!(
        imported.layers[0].features[0].attributes.get("altitude"),
        Some(&AttrValue::Int(760))
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn roundtrip_csv_wkt_reprojetado() {
    let dir = fresh_temp_dir("csv_wkt");
    let layer = build_csv_test_layer();

    let wkt_path = dir.join("geometrias_wkt.csv");
    let report = export_csv(
        ExportTarget::Layer(&layer),
        &wkt_path,
        &CsvExportOptions {
            geometry_mode: CsvExportMode::Wkt,
            delimiter: b',',
            target_crs: CrsSpec::Epsg(31983),
            encoding: TextEncoding::Windows1252,
            utf8_bom: false,
        },
    )
    .expect("exportar csv wkt");
    assert_eq!(report.feature_count, 2);
    assert_eq!(report.warnings, [] as [String; 0]);

    let insp =
        inspect_csv(&wkt_path, Some(TextEncoding::Windows1252), None).expect("inspecionar wkt");
    let imported = import_csv(
        &wkt_path,
        &CsvOptions {
            encoding: TextEncoding::Windows1252,
            delimiter: insp.delimiter,
            has_headers: true,
            geometry_mode: insp.suggested_mode.unwrap(),
            crs: CrsSpec::Epsg(31983),
            layer_name: None,
            style_index: 1,
        },
    )
    .expect("reimportar csv wkt");
    assert_eq!(imported.layers[0].features.len(), 2);
    assert!(matches!(
        imported.layers[0].features[1].geometry,
        Geometry::Polygon(_)
    ));
    let bounds = imported.layers[0].features[1].bounds_wgs84().unwrap();
    assert!((bounds[0] - (-46.662)).abs() < 1e-3);
    assert!((bounds[2] - (-46.652)).abs() < 1e-3);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn valida_erros_alvo_vazio_ou_invalido() {
    let dir = fresh_temp_dir("invalid_targets");
    let empty_ws = WorkspaceState::default();
    let missing_id = NodeId::new();

    assert!(matches!(
        export_kml_or_kmz(
            ExportTarget::Workspace(&empty_ws),
            &dir.join("vazio.kml"),
            false
        ),
        Err(ExportError::EmptyTarget)
    ));
    assert!(matches!(
        export_csv(
            ExportTarget::Node {
                workspace: &empty_ws,
                node_id: missing_id
            },
            &dir.join("invalido.csv"),
            &CsvExportOptions::default()
        ),
        Err(ExportError::InvalidTarget(_))
    ));

    let _ = fs::remove_dir_all(&dir);
}
