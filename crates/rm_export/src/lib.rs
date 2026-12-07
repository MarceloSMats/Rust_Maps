//! Composição cartográfica e exportação de mapas em PNG, JPEG e PDF híbrido.

pub mod font;
pub mod layout;
pub mod pdf;

pub use layout::{
    ExportImageFormat, LegendEntry, MapExportOptions, build_legend_entries,
    compose_cartographic_image, render_cpu_fallback_map,
};
pub use pdf::render_hybrid_pdf;

use image::codecs::jpeg::JpegEncoder;
use image::{ExtendedColorType, ImageFormat, RgbaImage};
use rm_render::Camera2D;
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use thiserror::Error;

/// Erros durante a composição ou gravação do mapa exportado.
#[derive(Debug, Error)]
pub enum ExportError {
    #[error("Falha de E/S ao gravar o mapa em '{path}': {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("Falha ao codificar a imagem exportada: {0}")]
    ImageEncode(#[from] image::ImageError),
    #[error("Dimensões de mapa inválidas ({width}x{height}) para exportação")]
    InvalidDimensions { width: u32, height: u32 },
}

/// Exporta o mapa `map_rgba` com moldura cartográfica para `path` no formato escolhido.
pub fn export_map_to_file(
    path: &Path,
    format: ExportImageFormat,
    map_rgba: &RgbaImage,
    camera: &Camera2D,
    opts: &MapExportOptions,
) -> Result<(), ExportError> {
    if map_rgba.width() == 0 || map_rgba.height() == 0 {
        return Err(ExportError::InvalidDimensions {
            width: map_rgba.width(),
            height: map_rgba.height(),
        });
    }

    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|source| ExportError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    }

    match format {
        ExportImageFormat::Png => {
            let composed = compose_cartographic_image(map_rgba, camera, opts);
            composed.save_with_format(path, ImageFormat::Png)?;
        }
        ExportImageFormat::Jpeg { quality } => {
            let composed = compose_cartographic_image(map_rgba, camera, opts);
            let rgb = rgba_to_rgb(&composed);
            let file = File::create(path).map_err(|source| ExportError::Io {
                path: path.to_path_buf(),
                source,
            })?;
            let writer = BufWriter::new(file);
            let mut encoder = JpegEncoder::new_with_quality(writer, quality.clamp(1, 100));
            encoder.encode(
                &rgb,
                composed.width(),
                composed.height(),
                ExtendedColorType::Rgb8,
            )?;
        }
        ExportImageFormat::Pdf => {
            let bytes = render_hybrid_pdf(map_rgba, camera, opts)?;
            std::fs::write(path, bytes).map_err(|source| ExportError::Io {
                path: path.to_path_buf(),
                source,
            })?;
        }
    }

    Ok(())
}

fn rgba_to_rgb(img: &RgbaImage) -> Vec<u8> {
    let mut rgb = Vec::with_capacity((img.width() as usize) * (img.height() as usize) * 3);
    for px in img.pixels() {
        rgb.extend_from_slice(&px.0[..3]);
    }
    rgb
}

#[cfg(test)]
mod tests {
    use super::*;
    use geo_types::{Geometry, Point};
    use rm_core::{
        AttrValue, ClassificationMethod, ColorRamp, Feature, LayerStyle, NodeId, Symbology,
        TreeNode, TreeNodeKind, VectorLayer, WorkspaceState, classify_categorized,
        classify_graduated,
    };
    use rm_crs::{CoordFormat, LonLat};

    fn create_sample_workspace() -> (WorkspaceState, Camera2D) {
        let mut state = WorkspaceState::default();
        let layer = WorkspaceState::create_sample_layer("Brasília", 0);
        let layer_id = layer.id;
        let node_id = NodeId::new();
        state.root_children.push(node_id);
        state.nodes.insert(
            node_id,
            TreeNode {
                id: node_id,
                parent: None,
                kind: TreeNodeKind::Layer(layer_id),
            },
        );
        state.layers.insert(layer_id, layer);

        let mut cam = Camera2D::default();
        cam.center = LonLat::new(-47.895, -15.798);
        cam.zoom = 12.5;
        cam.bearing_rad = 0.35;
        cam.set_viewport_size(640.0, 480.0);
        (state, cam)
    }

    #[test]
    fn exporta_png_e_jpg_validando_dimensoes_e_leitura() {
        let (ws, cam) = create_sample_workspace();
        let map_rgba = render_cpu_fallback_map(640, 480, &cam, &ws, [232, 238, 245, 255]);
        let opts = MapExportOptions {
            title: "Mapa de Brasília".to_owned(),
            subtitle: "Região Central – Área de Teste".to_owned(),
            width_px: 900,
            height_px: 620,
            coord_format: CoordFormat::Dms,
            attributions: vec!["OSM".to_owned(), "RustMaps".to_owned()],
            legend_entries: build_legend_entries(&ws),
            ..MapExportOptions::default()
        };

        let dir = std::env::temp_dir().join("rm_export_tests_img");
        let _ = std::fs::create_dir_all(&dir);
        let png_path = dir.join("mapa.png");
        let jpg_path = dir.join("mapa.jpg");

        export_map_to_file(&png_path, ExportImageFormat::Png, &map_rgba, &cam, &opts)
            .expect("export PNG");
        export_map_to_file(
            &jpg_path,
            ExportImageFormat::Jpeg { quality: 90 },
            &map_rgba,
            &cam,
            &opts,
        )
        .expect("export JPG");

        let png_bytes = std::fs::read(&png_path).expect("ler png");
        let jpg_bytes = std::fs::read(&jpg_path).expect("ler jpg");
        let png_img = image::load_from_memory(&png_bytes).expect("decodificar png");
        let jpg_img = image::load_from_memory(&jpg_bytes).expect("decodificar jpg");

        assert_eq!((png_img.width(), png_img.height()), (900, 620));
        assert_eq!((jpg_img.width(), jpg_img.height()), (900, 620));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn exporta_pdf_hibrido_com_xref_vetores_dctdecode_e_winansi() {
        let (ws, cam) = create_sample_workspace();
        let map_rgba = render_cpu_fallback_map(480, 360, &cam, &ws, [240, 244, 248, 255]);
        let opts = MapExportOptions {
            title: "Região São Paulo".to_owned(),
            subtitle: "Situação e Ação – Área 10 km²".to_owned(),
            width_px: 800,
            height_px: 600,
            legend_entries: build_legend_entries(&ws),
            attributions: vec!["OpenStreetMap • RustMaps".to_owned()],
            ..MapExportOptions::default()
        };

        let dir = std::env::temp_dir().join("rm_export_tests_pdf");
        let _ = std::fs::create_dir_all(&dir);
        let pdf_path = dir.join("mapa.pdf");
        export_map_to_file(&pdf_path, ExportImageFormat::Pdf, &map_rgba, &cam, &opts)
            .expect("export PDF");

        let bytes = std::fs::read(&pdf_path).expect("ler pdf");
        let has_seq = |pat: &[u8]| bytes.windows(pat.len()).any(|w| w == pat);
        assert!(bytes.starts_with(b"%PDF-1.4\n"));
        assert!(has_seq(b"%%EOF"));
        assert!(has_seq(b"xref"));
        assert!(has_seq(b"startxref"));
        assert!(has_seq(b"/DCTDecode"));
        assert!(has_seq(b"/WinAnsiEncoding"));

        // Operadores vetoriais PDF presentes no fluxo.
        assert!(has_seq(b" re f"));
        assert!(has_seq(b" re S"));
        assert!(has_seq(b" l S"));
        assert!(has_seq(b" rg\n"));
        assert!(has_seq(b" RG\n"));
        assert!(has_seq(b"/Helvetica-Bold"));

        // Texto PT-BR codificado em WinAnsi (CP1252): "Região São Paulo" -> "Regi\xE3o S\xE3o Paulo".
        assert!(has_seq(b"Regi\xE3o S\xE3o Paulo"));
        assert!(has_seq(b"Situa\xE7\xE3o e A\xE7\xE3o"));

        // Verifica que os offsets de 10 dígitos na tabela xref apontam exatamente para `<n> 0 obj`.
        let xref_pos = bytes
            .windows(6)
            .position(|w| w == b"\nxref\n")
            .expect("xref")
            + 1;
        let xref_str = String::from_utf8_lossy(&bytes[xref_pos..]);
        let mut checked = 0usize;
        for line in xref_str.lines().skip(2) {
            if line.starts_with("trailer") {
                break;
            }
            if line.ends_with(" n ") {
                let offset: usize = line[..10].parse().expect("offset 10 digitos");
                checked += 1;
                let expected = format!("{checked} 0 obj\n");
                assert_eq!(
                    &bytes[offset..offset + expected.len()],
                    expected.as_bytes(),
                    "offset incorreto para obj {checked}"
                );
            }
        }
        assert_eq!(checked, 7);

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn add_layer_to_ws(ws: &mut WorkspaceState, layer: VectorLayer) {
        let layer_id = layer.id;
        let node_id = NodeId::new();
        ws.layers.insert(layer_id, layer);
        ws.nodes.insert(
            node_id,
            TreeNode {
                id: node_id,
                parent: None,
                kind: TreeNodeKind::Layer(layer_id),
            },
        );
        ws.root_children.push(node_id);
    }

    #[test]
    fn build_legend_entries_cobre_simples_categorizada_e_graduada() {
        let mut ws = WorkspaceState::default();

        // 1. Camada simples
        add_layer_to_ws(&mut ws, WorkspaceState::create_sample_layer("Simples", 0));

        // 2. Camada categorizada
        let mut cat_layer = VectorLayer::new_empty("Culturas", LayerStyle::preset_for_index(1));
        for (idx, val) in ["Soja", "Milho"].iter().enumerate() {
            let offset = f64::from(u32::try_from(idx).unwrap_or(0)) * 0.01;
            let mut feat = Feature::new(*val, Geometry::Point(Point::new(-47.0 - offset, -15.0)));
            feat.attributes
                .insert("cultura".to_owned(), AttrValue::Text((*val).to_owned()));
            cat_layer.features.push(feat);
        }
        let rules = classify_categorized(&cat_layer, "cultura");
        cat_layer.symbology = Symbology::Categorized {
            field: "cultura".to_owned(),
            categories: rules,
            default_style: cat_layer.style,
        };
        add_layer_to_ws(&mut ws, cat_layer);

        // 3. Camada graduada
        let mut grad_layer = VectorLayer::new_empty("Área (ha)", LayerStyle::preset_for_index(2));
        for (idx, val) in [10.0, 50.0, 120.0, 200.0].iter().enumerate() {
            let offset = f64::from(u32::try_from(idx).unwrap_or(0)) * 0.01;
            let mut feat = Feature::new(
                format!("P{idx}"),
                Geometry::Point(Point::new(-47.1 - offset, -15.1)),
            );
            feat.attributes
                .insert("area".to_owned(), AttrValue::Float(*val));
            grad_layer.features.push(feat);
        }
        let classes = classify_graduated(
            &grad_layer,
            "area",
            ClassificationMethod::EqualInterval,
            3,
            ColorRamp::Viridis,
            grad_layer.style,
        );
        grad_layer.symbology = Symbology::Graduated {
            field: "area".to_owned(),
            method: ClassificationMethod::EqualInterval,
            ramp: ColorRamp::Viridis,
            classes,
            default_style: grad_layer.style,
        };
        add_layer_to_ws(&mut ws, grad_layer);

        // 4. Camada oculta (não deve entrar na legenda)
        let mut hidden = VectorLayer::new_empty("Oculta", LayerStyle::preset_for_index(3));
        hidden.visible = false;
        add_layer_to_ws(&mut ws, hidden);

        let entries = build_legend_entries(&ws);
        // Simples (1) + Categorizada (1 header + 2) + Graduada (1 header + 3) = 8
        assert_eq!(entries.len(), 8);
        assert_eq!(entries[0].label, "Simples");
        assert!(!entries[0].is_group_header);
        assert_eq!(entries[1].label, "Culturas");
        assert!(entries[1].is_group_header);
        assert_eq!(entries[2].label, "Milho");
        assert_eq!(entries[3].label, "Soja");
        assert_eq!(entries[4].label, "Área (ha)");
        assert!(entries[4].is_group_header);
        assert!(!entries.iter().any(|e| e.label == "Oculta"));
    }

    #[test]
    fn exporta_png_com_coordenadas_utm() {
        let (ws, cam) = create_sample_workspace();
        let map_rgba = render_cpu_fallback_map(640, 480, &cam, &ws, [232, 238, 245, 255]);
        let opts = MapExportOptions {
            title: "Mapa UTM".to_owned(),
            subtitle: "Teste de coordenadas UTM".to_owned(),
            width_px: 800,
            height_px: 560,
            coord_format: CoordFormat::Utm,
            include_coords: true,
            ..MapExportOptions::default()
        };

        let img = compose_cartographic_image(&map_rgba, &cam, &opts);
        assert_eq!((img.width(), img.height()), (800, 560));
    }

    #[test]
    fn build_legend_entries_e_render_cpu_omitem_classes_ocultas() {
        use geo_types::{LineString, Polygon, coord};
        use rm_core::{CategoryRule, GraduatedClass};

        let mut ws = WorkspaceState::default();

        // Camada categorizada com 1 regra visível e 1 oculta
        let mut cat_layer = VectorLayer::new_empty("Culturas", LayerStyle::preset_for_index(1));
        let mut poly_hid = Feature::new(
            "SojaHid",
            Geometry::Polygon(Polygon::new(
                LineString::from(vec![
                    coord! { x: -47.95, y: -15.85 },
                    coord! { x: -47.85, y: -15.85 },
                    coord! { x: -47.85, y: -15.75 },
                    coord! { x: -47.95, y: -15.75 },
                    coord! { x: -47.95, y: -15.85 },
                ]),
                vec![],
            )),
        );
        poly_hid
            .attributes
            .insert("cultura".to_owned(), AttrValue::Text("Soja".to_owned()));
        cat_layer.features.push(poly_hid);
        cat_layer.symbology = Symbology::Categorized {
            field: "cultura".to_owned(),
            categories: vec![
                CategoryRule {
                    value: "Milho".to_owned(),
                    label: "Milho".to_owned(),
                    style: cat_layer.style,
                    visible: true,
                },
                CategoryRule {
                    value: "Soja".to_owned(),
                    label: "Soja".to_owned(),
                    style: cat_layer.style,
                    visible: false,
                },
            ],
            default_style: cat_layer.style,
        };
        add_layer_to_ws(&mut ws, cat_layer);

        // Camada graduada com 1 faixa visível e 1 oculta
        let mut grad_layer = VectorLayer::new_empty("Áreas", LayerStyle::preset_for_index(2));
        let mut pt_hid = Feature::new("AreaHid", Geometry::Point(Point::new(-47.90, -15.80)));
        pt_hid
            .attributes
            .insert("area".to_owned(), AttrValue::Float(10.0));
        grad_layer.features.push(pt_hid);
        grad_layer.symbology = Symbology::Graduated {
            field: "area".to_owned(),
            method: ClassificationMethod::EqualInterval,
            ramp: ColorRamp::Viridis,
            classes: vec![
                GraduatedClass {
                    min: 0.0,
                    max: 50.0,
                    label: "0 – 50".to_owned(),
                    style: grad_layer.style,
                    visible: false,
                },
                GraduatedClass {
                    min: 50.0,
                    max: 100.0,
                    label: "50 – 100".to_owned(),
                    style: grad_layer.style,
                    visible: true,
                },
            ],
            default_style: grad_layer.style,
        };
        add_layer_to_ws(&mut ws, grad_layer);

        let entries = build_legend_entries(&ws);
        // Culturas (header) + Milho = 2; Áreas (header) + 50 – 100 = 2 => total 4
        assert!(!entries.iter().any(|e| e.label == "Soja"));
        assert!(!entries.iter().any(|e| e.label == "0 – 50"));
        assert!(entries.iter().any(|e| e.label == "Milho"));
        assert!(entries.iter().any(|e| e.label == "50 – 100"));

        let mut cam = Camera2D::default();
        cam.center = LonLat::new(-47.90, -15.80);
        cam.zoom = 12.0;
        cam.set_viewport_size(128.0, 128.0);
        let bg = [240, 240, 240, 255];

        let img_hidden = render_cpu_fallback_map(128, 128, &cam, &ws, bg);
        let empty_ws = WorkspaceState::default();
        let img_empty = render_cpu_fallback_map(128, 128, &cam, &empty_ws, bg);
        assert_eq!(
            img_hidden.as_raw(),
            img_empty.as_raw(),
            "feições de classes ocultas não devem ser desenhadas no mapa CPU"
        );
    }
}
