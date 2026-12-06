//! Viewport 2D do mapa: integração da `Camera2D`, renderização `wgpu` (tiles + vetores),
//! grade geográfica opcional, controles flutuantes, atribuição e clique para picking.

use crate::strings;
use crate::theme::Palette;
use eframe::egui_wgpu::{self, CallbackResources, CallbackTrait};
use eframe::wgpu;
use egui::{
    Align2, Color32, CornerRadius, FontId, Frame, Margin, PointerButton, Pos2, Rect, Sense, Stroke,
    StrokeKind, Vec2, vec2,
};
use egui_phosphor::regular as icons;
use rm_core::{LayerId, VectorLayer};
use rm_crs::{LonLat, mercator};
use rm_render::{
    Camera, Camera2D, DecodedTileUpload, FrameScene, LayerDrawSpec, TileRenderer, VectorRenderer,
    VectorScene,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;

/// Parâmetros visuais e de camadas enviados para renderização do frame.
pub struct MapRenderParams<'a> {
    pub has_wgpu: bool,
    pub show_graticule: bool,
    pub allow_primary_pan: bool,
    pub tile_layers: Vec<LayerDrawSpec>,
    pub pending_uploads: Vec<DecodedTileUpload>,
    pub attributions: &'a [String],
    pub vector_layers: Arc<HashMap<LayerId, Arc<VectorLayer>>>,
    pub vector_scene: VectorScene,
}

/// Eventos de interação devolvidos pelo viewport no frame.
#[derive(Debug, Clone, Copy)]
pub struct MapOutput {
    pub map_rect: Rect,
    pub clicked_lonlat: Option<LonLat>,
    pub double_clicked_at: Option<LonLat>,
    pub secondary_clicked_at: Option<LonLat>,
    pub pointer_down_at: Option<LonLat>,
    pub pointer_dragged_at: Option<LonLat>,
    pub pointer_released_at: Option<LonLat>,
    pub hover_lonlat: Option<LonLat>,
    /// Retângulo de seleção em tela durante Shift+arrasto (ponto inicial, ponto atual).
    pub selection_drag: Option<(Pos2, Pos2)>,
}

impl Default for MapOutput {
    fn default() -> Self {
        Self {
            map_rect: Rect::NOTHING,
            clicked_lonlat: None,
            double_clicked_at: None,
            secondary_clicked_at: None,
            pointer_down_at: None,
            pointer_dragged_at: None,
            pointer_released_at: None,
            hover_lonlat: None,
            selection_drag: None,
        }
    }
}

struct MapPaintCallback {
    tile_scene: FrameScene,
    uploads: Vec<DecodedTileUpload>,
    vector_layers: Arc<HashMap<LayerId, Arc<VectorLayer>>>,
    vector_scene: VectorScene,
}

impl CallbackTrait for MapPaintCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen_descriptor: &egui_wgpu::ScreenDescriptor,
        _egui_encoder: &mut wgpu::CommandEncoder,
        callback_resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if let Some(tile_renderer) = callback_resources.get_mut::<TileRenderer>() {
            if !self.uploads.is_empty() {
                tile_renderer.upload_tiles(device, queue, &self.uploads);
            }
            tile_renderer.prepare(device, queue, &self.tile_scene);
        }
        if let Some(vector_renderer) = callback_resources.get_mut::<VectorRenderer>() {
            vector_renderer.prepare(device, queue, &self.vector_layers, &self.vector_scene);
        }
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        render_pass: &mut wgpu::RenderPass<'static>,
        callback_resources: &CallbackResources,
    ) {
        if let Some(tile_renderer) = callback_resources.get::<TileRenderer>() {
            tile_renderer.paint(render_pass);
        }
        if let Some(vector_renderer) = callback_resources.get::<VectorRenderer>() {
            vector_renderer.paint(render_pass);
        }
    }
}

/// Estado da câmera e interação do viewport 2D.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct MapViewport {
    pub camera: Camera2D,
    #[serde(skip)]
    pub cursor_lonlat: Option<LonLat>,
    #[serde(skip)]
    last_frame_time: Option<f64>,
    #[serde(skip)]
    selection_drag_start: Option<Pos2>,
}

impl MapViewport {
    /// Converte coordenada geográfica (WGS84) para posição na tela dentro de `rect`.
    #[must_use]
    pub fn lonlat_to_screen(&self, ll: LonLat, rect: Rect) -> Pos2 {
        let local = self.camera.lonlat_to_local_px(ll);
        Pos2::new(rect.left() + local[0], rect.top() + local[1])
    }

    /// Converte posição na tela dentro de `rect` para coordenada geográfica (WGS84).
    #[must_use]
    pub fn screen_to_lonlat(&self, pos: Pos2, rect: Rect) -> LonLat {
        self.camera
            .local_px_to_lonlat([pos.x - rect.left(), pos.y - rect.top()])
    }

    /// Enquadra uma caixa `[min_lon, min_lat, max_lon, max_lat]` em WGS84 no viewport.
    #[allow(clippy::cast_possible_truncation)]
    pub fn zoom_to_bounds(&mut self, bounds: [f64; 4]) {
        let [min_lon, min_lat, max_lon, max_lat] = bounds;
        let center = LonLat::new(
            f64::midpoint(min_lon, max_lon),
            f64::midpoint(min_lat, max_lat),
        );
        let (u0, v0) = mercator::lonlat_to_unit(LonLat::new(min_lon, max_lat));
        let (u1, v1) = mercator::lonlat_to_unit(LonLat::new(max_lon, min_lat));
        let du = (u1 - u0).abs().max(1e-7);
        let dv = (v1 - v0).abs().max(1e-7);

        let [vp_w, vp_h] = self.camera.viewport_size_px();
        let target_w = f64::from(vp_w * 0.72).max(64.0);
        let target_h = f64::from(vp_h * 0.72).max(64.0);
        let zoom_x = (target_w / (256.0 * du)).log2();
        let zoom_y = (target_h / (256.0 * dv)).log2();
        let zoom = zoom_x.min(zoom_y).clamp(rm_render::MIN_ZOOM, 17.5);
        self.camera.fly_to(center, zoom);
        self.camera.zoom = zoom;
    }

    /// Renderiza o mapa, lida com mouse/roda/inércia e desenha controles e atribuições.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        palette: &Palette,
        params: MapRenderParams<'_>,
    ) -> MapOutput {
        let rect = ui.available_rect_before_wrap();
        self.camera.set_viewport_size(rect.width(), rect.height());

        let response = ui.allocate_rect(rect, Sense::click_and_drag());
        let now = ui.input(|i| i.time);
        let dt = self
            .last_frame_time
            .map_or(0.016, |prev| (now - prev).clamp(0.001, 0.05));
        self.last_frame_time = Some(now);

        let output = self.handle_input(ui.ctx(), &response, rect, dt, params.allow_primary_pan);
        if self.camera.step(dt) {
            ui.ctx().request_repaint();
        }

        let painter = ui.painter_at(rect);
        let has_tile_layers = !params.tile_layers.is_empty();

        if params.has_wgpu {
            let bg = if has_tile_layers {
                palette.map_bg
            } else {
                palette.map_outside
            };
            let tile_scene = FrameScene {
                camera: self.camera.clone(),
                background_rgba: bg.to_normalized_gamma_f32(),
                layers: params.tile_layers,
            };
            let mut vector_scene = params.vector_scene;
            vector_scene.camera = self.camera.clone();

            let callback = egui_wgpu::Callback::new_paint_callback(
                rect,
                MapPaintCallback {
                    tile_scene,
                    uploads: params.pending_uploads,
                    vector_layers: params.vector_layers,
                    vector_scene,
                },
            );
            painter.add(callback);
        } else {
            painter.rect_filled(rect, CornerRadius::ZERO, palette.map_outside);
        }

        if params.show_graticule || !has_tile_layers {
            self.draw_graticule(
                &painter,
                rect,
                palette,
                !has_tile_layers && !params.has_wgpu,
            );
        }

        self.draw_floating_controls(ui, rect, palette);
        Self::draw_attribution_bar(&painter, rect, palette, params.attributions);
        output
    }

    fn handle_input(
        &mut self,
        ctx: &egui::Context,
        response: &egui::Response,
        rect: Rect,
        dt: f64,
        allow_primary_pan: bool,
    ) -> MapOutput {
        self.handle_pan_and_zoom(ctx, response, rect, dt, allow_primary_pan);

        let clicked_lonlat = if response.clicked_by(PointerButton::Primary) {
            response
                .interact_pointer_pos()
                .map(|p| self.screen_to_lonlat(p, rect))
        } else {
            None
        };
        let double_clicked_at = if response.double_clicked_by(PointerButton::Primary) {
            response
                .interact_pointer_pos()
                .map(|p| self.screen_to_lonlat(p, rect))
        } else {
            None
        };
        let secondary_clicked_at = if response.secondary_clicked() {
            response
                .interact_pointer_pos()
                .map(|p| self.screen_to_lonlat(p, rect))
        } else {
            None
        };

        let (primary_pressed, primary_released, hover_pos) = ctx.input(|i| {
            (
                i.pointer.button_pressed(PointerButton::Primary),
                i.pointer.button_released(PointerButton::Primary),
                i.pointer.hover_pos(),
            )
        });

        let pointer_down_at = if response.hovered() && primary_pressed {
            hover_pos.map(|p| self.screen_to_lonlat(p, rect))
        } else {
            None
        };
        let pointer_dragged_at =
            if !allow_primary_pan && response.dragged_by(PointerButton::Primary) {
                response
                    .interact_pointer_pos()
                    .map(|p| self.screen_to_lonlat(p, rect))
            } else {
                None
            };
        let pointer_released_at = if response.drag_stopped_by(PointerButton::Primary)
            || (response.hovered() && primary_released)
        {
            response
                .interact_pointer_pos()
                .or(hover_pos)
                .map(|p| self.screen_to_lonlat(p, rect))
        } else {
            None
        };

        let hover_in_map = hover_pos.filter(|p| rect.contains(*p) && response.hovered());
        let hover_lonlat = hover_in_map.map(|p| self.screen_to_lonlat(p, rect));
        self.cursor_lonlat = hover_lonlat;

        // Seleção por retângulo com Shift+arrasto primário.
        let shift = ctx.input(|i| i.modifiers.shift);
        let primary_dragging = response.dragged_by(PointerButton::Primary);
        let primary_pressed =
            response.hovered() && ctx.input(|i| i.pointer.button_pressed(PointerButton::Primary));
        let primary_released = response.drag_stopped_by(PointerButton::Primary)
            || (response.hovered()
                && ctx.input(|i| i.pointer.button_released(PointerButton::Primary)));

        let selection_drag = if shift && primary_dragging && !allow_primary_pan {
            if primary_pressed {
                self.selection_drag_start = hover_pos;
            }
            let current = hover_pos.unwrap_or(rect.center());
            let start = self.selection_drag_start.unwrap_or(current);
            Some((start, current))
        } else {
            self.selection_drag_start = None;
            None
        };

        if primary_released {
            self.selection_drag_start = None;
        }

        MapOutput {
            map_rect: rect,
            clicked_lonlat,
            double_clicked_at,
            secondary_clicked_at,
            pointer_down_at,
            pointer_dragged_at,
            pointer_released_at,
            hover_lonlat,
            selection_drag,
        }
    }

    fn handle_pan_and_zoom(
        &mut self,
        ctx: &egui::Context,
        response: &egui::Response,
        rect: Rect,
        dt: f64,
        allow_primary_pan: bool,
    ) {
        let pan_middle_started = response.drag_started_by(PointerButton::Middle);
        let pan_middle_active = response.dragged_by(PointerButton::Middle);
        let pan_middle_stopped = response.drag_stopped_by(PointerButton::Middle);

        if (allow_primary_pan && response.drag_started_by(PointerButton::Primary))
            || pan_middle_started
        {
            self.camera.begin_drag();
        }
        if (allow_primary_pan && response.dragged_by(PointerButton::Primary)) || pan_middle_active {
            let delta = response.drag_delta();
            if delta != Vec2::ZERO {
                self.camera.drag_by([delta.x, delta.y], dt);
            }
        }
        if (allow_primary_pan && response.drag_stopped_by(PointerButton::Primary))
            || pan_middle_stopped
        {
            self.camera.end_drag();
        }

        if response.dragged_by(PointerButton::Secondary) {
            self.camera.rotate_by_px(response.drag_delta().x);
        }

        if allow_primary_pan
            && response.double_clicked()
            && let Some(pos) = response.interact_pointer_pos()
        {
            self.camera
                .zoom_around_animated([pos.x - rect.left(), pos.y - rect.top()], 1.0);
        }

        if response.hovered() {
            let (scroll_y, hover_pos) =
                ctx.input(|i| (i.smooth_scroll_delta.y, i.pointer.hover_pos()));
            if scroll_y.abs() > f32::EPSILON {
                let anchor = hover_pos.unwrap_or_else(|| rect.center());
                let zoom_delta = f64::from(scroll_y) * 0.0045;
                self.camera.zoom_around_animated(
                    [anchor.x - rect.left(), anchor.y - rect.top()],
                    zoom_delta,
                );
            }
        }
    }

    fn draw_graticule(
        &self,
        painter: &egui::Painter,
        rect: Rect,
        palette: &Palette,
        fill_world: bool,
    ) {
        let world_corners = [
            self.lonlat_to_screen(LonLat::new(-180.0, mercator::MAX_LAT), rect),
            self.lonlat_to_screen(LonLat::new(180.0, mercator::MAX_LAT), rect),
            self.lonlat_to_screen(LonLat::new(180.0, -mercator::MAX_LAT), rect),
            self.lonlat_to_screen(LonLat::new(-180.0, -mercator::MAX_LAT), rect),
        ];

        let world_fill = if fill_world {
            palette.map_bg
        } else {
            Color32::TRANSPARENT
        };

        if self.camera.bearing_rad().abs() < 1e-6 {
            let world_rect = Rect::from_two_pos(world_corners[0], world_corners[2]);
            if fill_world {
                let visible_world = world_rect.intersect(rect);
                if visible_world.is_positive() {
                    painter.rect_filled(visible_world, CornerRadius::ZERO, world_fill);
                }
            }
            painter.rect_stroke(
                world_rect,
                CornerRadius::ZERO,
                Stroke::new(1.0, palette.map_grid_major),
                StrokeKind::Middle,
            );
        } else {
            painter.add(egui::Shape::convex_polygon(
                world_corners.to_vec(),
                world_fill,
                Stroke::new(1.0, palette.map_grid_major),
            ));
        }

        let (min_lon, max_lon, min_lat, max_lat) = self.camera.visible_lonlat_bounds();
        let step = graticule_step(self.camera.zoom());
        let label_font = FontId::monospace(10.5);

        let first_lon = (min_lon / step).ceil() * step;
        let mut lon = first_lon;
        while lon <= max_lon + 1e-9 {
            let is_major = lon.abs() < 1e-6;
            let stroke = Stroke::new(
                if is_major { 1.2 } else { 0.8 },
                if is_major {
                    palette.map_grid_major
                } else {
                    palette.map_grid
                },
            );
            let p0 = self.lonlat_to_screen(LonLat::new(lon, max_lat), rect);
            let p1 = self.lonlat_to_screen(LonLat::new(lon, min_lat), rect);
            painter.line_segment([p0, p1], stroke);

            if rect.x_range().contains(p0.x) {
                painter.text(
                    Pos2::new(p0.x + 3.0, rect.top() + 4.0),
                    Align2::LEFT_TOP,
                    format_grid_deg(lon, 'L', 'O', step),
                    label_font.clone(),
                    palette.muted,
                );
            }
            lon += step;
        }

        let first_lat = (min_lat / step).ceil() * step;
        let mut lat = first_lat;
        while lat <= max_lat + 1e-9 {
            let is_major = lat.abs() < 1e-6;
            let stroke = Stroke::new(
                if is_major { 1.2 } else { 0.8 },
                if is_major {
                    palette.map_grid_major
                } else {
                    palette.map_grid
                },
            );
            let p0 = self.lonlat_to_screen(LonLat::new(min_lon, lat), rect);
            let p1 = self.lonlat_to_screen(LonLat::new(max_lon, lat), rect);
            painter.line_segment([p0, p1], stroke);

            if rect.y_range().contains(p0.y) {
                painter.text(
                    Pos2::new(rect.left() + 6.0, p0.y - 2.0),
                    Align2::LEFT_BOTTOM,
                    format_grid_deg(lat, 'N', 'S', step),
                    label_font.clone(),
                    palette.muted,
                );
            }
            lat += step;
        }
    }

    fn draw_floating_controls(&mut self, ui: &mut egui::Ui, rect: Rect, palette: &Palette) {
        let pad = 14.0;

        let nav_rect = Rect::from_min_size(
            Pos2::new(
                (rect.right() - pad - 38.0).max(rect.left()),
                rect.top() + pad,
            ),
            vec2(38.0, 150.0),
        )
        .intersect(rect);

        if nav_rect.is_positive() {
            ui.scope_builder(egui::UiBuilder::new().max_rect(nav_rect), |ui| {
                Frame::new()
                    .fill(palette.map_overlay_bg)
                    .stroke(Stroke::new(1.0, palette.border))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::same(4))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = vec2(0.0, 4.0);
                        let btn_size = vec2(28.0, 28.0);
                        let north_active = self.camera.bearing_rad().abs() > 1e-3;
                        let compass_btn = egui::Button::new(icons::COMPASS)
                            .min_size(btn_size)
                            .fill(if north_active {
                                palette.accent.gamma_multiply(0.25)
                            } else {
                                Color32::TRANSPARENT
                            });
                        if ui
                            .add(compass_btn)
                            .on_hover_text(strings::TOOL_NORTH)
                            .clicked()
                        {
                            self.camera.reset_north();
                        }
                        if ui
                            .add(egui::Button::new(icons::PLUS).min_size(btn_size))
                            .on_hover_text(strings::TOOL_ZOOM_IN)
                            .clicked()
                        {
                            self.camera.zoom_by_animated(1.0);
                        }
                        if ui
                            .add(egui::Button::new(icons::MINUS).min_size(btn_size))
                            .on_hover_text(strings::TOOL_ZOOM_OUT)
                            .clicked()
                        {
                            self.camera.zoom_by_animated(-1.0);
                        }
                        if ui
                            .add(egui::Button::new(icons::HOUSE).min_size(btn_size))
                            .on_hover_text(strings::ACT_RESET_VIEW)
                            .clicked()
                        {
                            self.camera.reset_view();
                        }
                    });
            });
        }

        let (scale_label, scale_px) = self.camera.nice_scale_bar();
        let bar_box_w = (scale_px + 20.0).max(80.0);
        let scale_rect = Rect::from_min_size(
            Pos2::new(
                rect.left() + pad,
                (rect.bottom() - pad - 34.0).max(rect.top()),
            ),
            vec2(bar_box_w, 34.0),
        )
        .intersect(rect);

        if scale_rect.is_positive() {
            let p = ui.painter_at(rect);
            p.rect_filled(scale_rect, CornerRadius::same(6), palette.map_overlay_bg);
            p.rect_stroke(
                scale_rect,
                CornerRadius::same(6),
                Stroke::new(1.0, palette.border),
                StrokeKind::Inside,
            );

            let line_y = scale_rect.bottom() - 7.0;
            let x0 = scale_rect.left() + 10.0;
            let x1 = (x0 + scale_px).min(scale_rect.right() - 10.0);
            let tick = Stroke::new(1.5, palette.text);
            p.line_segment([Pos2::new(x0, line_y), Pos2::new(x1, line_y)], tick);
            p.line_segment([Pos2::new(x0, line_y - 5.0), Pos2::new(x0, line_y)], tick);
            p.line_segment([Pos2::new(x1, line_y - 5.0), Pos2::new(x1, line_y)], tick);
            p.text(
                Pos2::new(f32::midpoint(x0, x1), scale_rect.top() + 5.0),
                Align2::CENTER_TOP,
                scale_label,
                FontId::proportional(11.0),
                palette.text,
            );
        }
    }

    fn draw_attribution_bar(
        painter: &egui::Painter,
        rect: Rect,
        palette: &Palette,
        attributions: &[String],
    ) {
        if attributions.is_empty() {
            return;
        }
        let text = attributions.join("  |  ");
        let font = FontId::proportional(11.0);
        let galley = painter.layout_no_wrap(text, font, palette.text);
        let pad_x = 8.0;
        let pad_y = 4.0;
        let box_size = vec2(
            (galley.size().x + pad_x * 2.0).min(rect.width() * 0.62),
            galley.size().y + pad_y * 2.0,
        );
        let box_rect = Rect::from_min_size(
            Pos2::new(
                (rect.right() - 14.0 - box_size.x).max(rect.left() + 8.0),
                (rect.bottom() - 14.0 - box_size.y).max(rect.top() + 8.0),
            ),
            box_size,
        );
        painter.rect_filled(box_rect, CornerRadius::same(5), palette.map_overlay_bg);
        painter.rect_stroke(
            box_rect,
            CornerRadius::same(5),
            Stroke::new(1.0, palette.border),
            StrokeKind::Inside,
        );
        painter.galley(
            Pos2::new(box_rect.left() + pad_x, box_rect.top() + pad_y),
            galley,
            palette.text,
        );
    }
}

const fn graticule_step(zoom: f64) -> f64 {
    if zoom < 3.0 {
        30.0
    } else if zoom < 4.5 {
        15.0
    } else if zoom < 6.5 {
        5.0
    } else if zoom < 9.0 {
        1.0
    } else if zoom < 12.0 {
        0.25
    } else if zoom < 15.0 {
        0.05
    } else {
        0.01
    }
}

fn format_grid_deg(value: f64, pos_hemi: char, neg_hemi: char, step: f64) -> String {
    if value.abs() < 1e-6 {
        return "0°".to_owned();
    }
    let hemi = if value >= 0.0 { pos_hemi } else { neg_hemi };
    let abs = value.abs();
    if step >= 1.0 {
        format!("{abs:.0}° {hemi}")
    } else {
        format!("{abs:.2}° {hemi}")
    }
}
