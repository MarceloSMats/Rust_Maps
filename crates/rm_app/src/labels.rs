//! Renderização de rótulos cartográficos sobre o mapa com anti-colisão AABB e halo legível.

use crate::viewport::MapViewport;
use egui::{Color32, FontId, Pos2, Rect, Vec2, vec2};
use geo_types::Geometry;
use rm_core::symbology::feature_category_value;
use rm_core::{ColorRgba, Feature, WorkspaceState};
use rm_crs::LonLat;
use rm_render::Camera;
use std::sync::Arc;

const MAX_LABELS_PER_FRAME: usize = 250;
const VIEWPORT_MARGIN_PX: f32 = 40.0;
const COLLISION_PADDING_PX: f32 = 3.0;
const HALO_OFFSETS: [Vec2; 8] = [
    vec2(-1.2, 0.0),
    vec2(1.2, 0.0),
    vec2(0.0, -1.2),
    vec2(0.0, 1.2),
    vec2(-0.9, -0.9),
    vec2(0.9, -0.9),
    vec2(-0.9, 0.9),
    vec2(0.9, 0.9),
];

/// Desenha os rótulos das camadas visíveis com detecção gulosa de colisão AABB.
pub fn draw_map_labels(
    painter: &egui::Painter,
    viewport: &MapViewport,
    map_rect: Rect,
    workspace: &WorkspaceState,
) {
    if !map_rect.is_positive() {
        return;
    }
    let _span = tracing::debug_span!("draw_map_labels").entered();

    let zoom = viewport.camera.zoom();
    let padded_rect = map_rect.expand(VIEWPORT_MARGIN_PX);
    let mut occupied: Vec<Rect> = Vec::with_capacity(64);
    let mut drawn_count = 0usize;

    // Itera das camadas superiores para as inferiores para priorizar rótulos no topo.
    for (layer_id, _) in workspace.ordered_visible_layers().into_iter().rev() {
        if drawn_count >= MAX_LABELS_PER_FRAME {
            break;
        }
        let Some(layer) = workspace.layers.get(&layer_id) else {
            continue;
        };
        if !layer.labeling.enabled || zoom < layer.labeling.min_zoom {
            continue;
        }

        let cfg = &layer.labeling;

        for feat in &layer.features {
            if drawn_count >= MAX_LABELS_PER_FRAME {
                break;
            }
            if !layer.is_feature_visible(feat) {
                continue;
            }
            let (enabled, field, font_size_px, min_zoom) = match &feat.label_override {
                Some(ov) => (ov.enabled, ov.field.as_str(), ov.font_size_px, cfg.min_zoom),
                None => (
                    cfg.enabled,
                    cfg.field.as_str(),
                    cfg.font_size_px,
                    cfg.min_zoom,
                ),
            };
            if !enabled || zoom < min_zoom {
                continue;
            }

            // Faz o culling geográfico antes de formatar texto ou criar FontId/galley.
            let Some([lon, lat]) = feat.label_anchor_wgs84() else {
                continue;
            };
            let screen_pos = viewport.lonlat_to_screen(LonLat::new(lon, lat), map_rect);
            if !padded_rect.contains(screen_pos) {
                continue;
            }

            let Some(text) = feature_category_value(feat, field) else {
                continue;
            };
            if text.is_empty() {
                continue;
            }

            let font_id = FontId::proportional(font_size_px.clamp(8.0, 28.0));
            let text_color = to_color32(cfg.text_color);
            let halo_color = to_color32(cfg.halo_color);

            let anchor = label_screen_anchor(screen_pos, feat);
            let main_galley = painter.layout_no_wrap(text.clone(), font_id.clone(), text_color);
            let label_rect = Rect::from_center_size(anchor, main_galley.size());
            let test_rect = label_rect.expand(COLLISION_PADDING_PX);

            if occupied
                .iter()
                .any(|existing| existing.intersects(test_rect))
            {
                continue;
            }
            occupied.push(test_rect);

            if halo_color.a() > 0 {
                let halo_galley = painter.layout_no_wrap(text, font_id.clone(), halo_color);
                for offset in HALO_OFFSETS {
                    painter.galley(
                        label_rect.min + offset,
                        Arc::clone(&halo_galley),
                        halo_color,
                    );
                }
            }
            painter.galley(label_rect.min, main_galley, text_color);
            drawn_count += 1;
        }
    }
}

const fn label_screen_anchor(screen_pos: Pos2, feat: &Feature) -> Pos2 {
    if matches!(feat.geometry, Geometry::Point(_) | Geometry::MultiPoint(_)) {
        Pos2::new(screen_pos.x, screen_pos.y - 12.0)
    } else {
        screen_pos
    }
}

fn to_color32(color: ColorRgba) -> Color32 {
    Color32::from_rgba_unmultiplied(color.0[0], color.0[1], color.0[2], color.0[3])
}

#[cfg(test)]
mod tests {
    use super::*;
    use rm_core::{
        AttrValue, CategoryRule, ClassificationMethod, ColorRamp, GraduatedClass, LABEL_FIELD_NAME,
        LabelConfig, LayerStyle, Symbology, VectorLayer,
    };

    fn collect_drawn_texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<String> {
        fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(ts) => out.push(ts.galley.text().to_owned()),
                egui::Shape::Vec(children) => {
                    for child in children {
                        walk(child, out);
                    }
                }
                _ => {}
            }
        }
        let mut texts = Vec::new();
        for cs in shapes {
            walk(&cs.shape, &mut texts);
        }
        texts
    }

    fn render_labels_for_layer(layer: VectorLayer) -> Vec<String> {
        let ctx = egui::Context::default();
        let mut workspace = WorkspaceState::default();
        let lid = layer.id;
        let nid = rm_core::NodeId::new();
        workspace.layers.insert(lid, layer);
        workspace.nodes.insert(
            nid,
            rm_core::TreeNode {
                id: nid,
                parent: None,
                kind: rm_core::TreeNodeKind::Layer(lid),
            },
        );
        workspace.root_children.push(nid);

        let mut viewport = MapViewport::default();
        viewport.camera.set_viewport_size(800.0, 600.0);
        viewport
            .camera
            .fly_to(LonLat::new(-47.8825, -15.7942), 12.0);
        viewport.camera.zoom = 12.0;

        let map_rect = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(map_rect),
                ..Default::default()
            },
            |ui| {
                let painter = ui.painter_at(map_rect);
                draw_map_labels(&painter, &viewport, map_rect, &workspace);
            },
        );
        out.textures_delta.clear();
        collect_drawn_texts(&out.shapes)
    }

    #[test]
    fn desenharia_rotulos_sem_sobreposicao_e_respeita_min_zoom() {
        let mut layer = VectorLayer::new_empty("Pontos", LayerStyle::preset_for_index(0));
        layer.labeling = LabelConfig {
            enabled: true,
            field: LABEL_FIELD_NAME.to_owned(),
            min_zoom: 4.0,
            ..LabelConfig::default()
        };
        // Dois pontos idênticos: apenas o primeiro rótulo deve passar pela colisão AABB.
        layer.features.push(Feature::new(
            "Ponto A",
            Geometry::Point(geo_types::Point::new(-47.8825, -15.7942)),
        ));
        layer.features.push(Feature::new(
            "Ponto B",
            Geometry::Point(geo_types::Point::new(-47.8825, -15.7942)),
        ));
        let texts = render_labels_for_layer(layer);
        assert!(texts.iter().any(|t| t == "Ponto A"));
        assert!(!texts.iter().any(|t| t == "Ponto B"));
    }

    #[test]
    fn nao_desenha_rotulos_de_categorias_e_classes_graduadas_ocultas() {
        let mut cat_layer = VectorLayer::new_empty("Categorizada", LayerStyle::preset_for_index(0));
        cat_layer.labeling = LabelConfig {
            enabled: true,
            field: LABEL_FIELD_NAME.to_owned(),
            min_zoom: 0.0,
            ..LabelConfig::default()
        };
        let mut f_vis = Feature::new(
            "Categoria Visível",
            Geometry::Point(geo_types::Point::new(-47.8825, -15.7942)),
        );
        f_vis
            .attributes
            .insert("uso".to_owned(), AttrValue::Text("A".to_owned()));
        let mut f_hid = Feature::new(
            "Categoria Oculta",
            Geometry::Point(geo_types::Point::new(-47.8700, -15.7850)),
        );
        f_hid
            .attributes
            .insert("uso".to_owned(), AttrValue::Text("B".to_owned()));
        cat_layer.features.push(f_vis);
        cat_layer.features.push(f_hid);
        cat_layer.symbology = Symbology::Categorized {
            field: "uso".to_owned(),
            categories: vec![
                CategoryRule {
                    value: "A".to_owned(),
                    label: "A".to_owned(),
                    style: LayerStyle::preset_for_index(0),
                    visible: true,
                },
                CategoryRule {
                    value: "B".to_owned(),
                    label: "B".to_owned(),
                    style: LayerStyle::preset_for_index(1),
                    visible: false,
                },
            ],
            default_style: LayerStyle::preset_for_index(0),
        };

        let cat_texts = render_labels_for_layer(cat_layer);
        assert!(cat_texts.iter().any(|t| t == "Categoria Visível"));
        assert!(!cat_texts.iter().any(|t| t == "Categoria Oculta"));

        let mut grad_layer = VectorLayer::new_empty("Graduada", LayerStyle::preset_for_index(0));
        grad_layer.labeling = LabelConfig {
            enabled: true,
            field: LABEL_FIELD_NAME.to_owned(),
            min_zoom: 0.0,
            ..LabelConfig::default()
        };
        let mut g_vis = Feature::new(
            "Faixa Visível",
            Geometry::Point(geo_types::Point::new(-47.8825, -15.7942)),
        );
        g_vis
            .attributes
            .insert("area".to_owned(), AttrValue::Float(15.0));
        let mut g_hid = Feature::new(
            "Faixa Oculta",
            Geometry::Point(geo_types::Point::new(-47.8700, -15.7850)),
        );
        g_hid
            .attributes
            .insert("area".to_owned(), AttrValue::Float(85.0));
        grad_layer.features.push(g_vis);
        grad_layer.features.push(g_hid);
        grad_layer.symbology = Symbology::Graduated {
            field: "area".to_owned(),
            method: ClassificationMethod::EqualInterval,
            ramp: ColorRamp::Viridis,
            classes: vec![
                GraduatedClass {
                    min: 0.0,
                    max: 50.0,
                    label: "0..50".to_owned(),
                    style: LayerStyle::preset_for_index(0),
                    visible: true,
                },
                GraduatedClass {
                    min: 50.0,
                    max: 100.0,
                    label: "50..100".to_owned(),
                    style: LayerStyle::preset_for_index(1),
                    visible: false,
                },
            ],
            default_style: LayerStyle::preset_for_index(0),
        };

        let grad_texts = render_labels_for_layer(grad_layer);
        assert!(grad_texts.iter().any(|t| t == "Faixa Visível"));
        assert!(!grad_texts.iter().any(|t| t == "Faixa Oculta"));
    }
}
