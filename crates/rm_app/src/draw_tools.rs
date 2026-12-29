//! Ferramentas interativas no mapa: desenho, edição de vértices e régua geodésica.

use crate::places_panel::PlacesPanelState;
use crate::settings::AlqueireKind;
use crate::strings;
use crate::theme::Palette;
use crate::viewport::{MapOutput, MapViewport};
use egui::{
    Align2, Area, Color32, CornerRadius, FontId, Frame, Key, Margin, Order, Pos2, Rect, RichText,
    Stroke, StrokeKind, Window, pos2, vec2,
};
use egui_phosphor::regular as icons;
use geo_types::{
    Coord, Geometry, LineString, MultiLineString, MultiPoint, MultiPolygon, Point, Polygon,
};
use rm_core::{
    AttrValue, CommandHistory, Feature, FeatureId, LayerId, NodeId, SpatialIndexCache,
    TreeNodeKind, VectorLayer, WorkspaceCommand, WorkspaceState, pick_feature,
};
use rm_crs::LonLat;
use rm_geom::{
    area_summary, format_area_pt, format_azimuth_pt, format_distance_pt, geodesic_circle_polygon,
    geodesic_distance_and_azimuth, geodesic_line_length_m, geodesic_polygon_area_perimeter,
    geodesic_ring_area_perimeter,
};
use rm_render::Camera;

const VERTEX_HIT_PX: f32 = 10.0;
const MIDPOINT_HIT_PX: f32 = 9.0;
/// Raio de aderência (snap) da régua geodésica em pixels de tela.
pub const RULER_SNAP_TOLERANCE_PX: f64 = 14.0;

/// Nome da coluna automática de latitude (`WGS 84`) em marcadores.
pub const ATTR_LATITUDE: &str = "latitude";
/// Nome da coluna automática de longitude (`WGS 84`) em marcadores.
pub const ATTR_LONGITUDE: &str = "longitude";
/// Nome da coluna automática de coordenada `UTM` em marcadores.
pub const ATTR_UTM: &str = "utm";
/// Nome da coluna automática de altitude em metros em marcadores.
pub const ATTR_ALTITUDE_M: &str = "altitude_m";

/// Arredonda uma altitude finita em metros para 1 casa decimal (normalizando `-0.0`).
#[must_use]
pub fn round_altitude_m(elev_m: f64) -> Option<f64> {
    if !elev_m.is_finite() {
        return None;
    }
    let rounded = (elev_m * 10.0).round() / 10.0;
    Some(if rounded == 0.0 { 0.0 } else { rounded })
}

/// Preenche os atributos automáticos (`latitude`, `longitude`, `utm`, `altitude_m`) de um marcador.
pub fn populate_placemark_attributes(feature: &mut Feature, ll: LonLat, elevation_m: Option<f64>) {
    feature
        .attributes
        .insert(ATTR_LATITUDE.to_owned(), AttrValue::Float(ll.lat));
    feature
        .attributes
        .insert(ATTR_LONGITUDE.to_owned(), AttrValue::Float(ll.lon));
    feature.attributes.insert(
        ATTR_UTM.to_owned(),
        AttrValue::Text(rm_crs::format_lonlat(ll, rm_crs::CoordFormat::Utm)),
    );
    let alt_value = elevation_m
        .and_then(round_altitude_m)
        .map_or(AttrValue::Null, AttrValue::Float);
    feature
        .attributes
        .insert(ATTR_ALTITUDE_M.to_owned(), alt_value);
}

/// Se `feature` for `Geometry::Point`, atualiza seus atributos automáticos e retorna `Some(ll)`.
pub fn sync_placemark_attributes_if_point(
    feature: &mut Feature,
    elevation_m: Option<f64>,
) -> Option<LonLat> {
    let Geometry::Point(pt) = feature.geometry else {
        return None;
    };
    let ll = LonLat::new(pt.x(), pt.y());
    populate_placemark_attributes(feature, ll, elevation_m);
    Some(ll)
}

/// Ferramenta ativa no mapa.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ActiveTool {
    #[default]
    Navigate,
    Placemark,
    Polygon,
    Path,
    Circle,
    EditVertices,
    Ruler,
}

impl ActiveTool {
    /// Indica se o botão esquerdo do mouse deve mover a câmera livremente.
    #[must_use]
    pub const fn allows_primary_pan(self) -> bool {
        matches!(self, Self::Navigate)
    }

    /// Texto de status correspondente à ferramenta ativa.
    #[must_use]
    pub const fn status_hint(self) -> &'static str {
        match self {
            Self::Navigate => strings::STATUS_READY,
            Self::Placemark => strings::TOOL_PLACEMARK,
            Self::Polygon => strings::TOOL_POLYGON,
            Self::Path => strings::TOOL_PATH,
            Self::Circle => strings::TOOL_CIRCLE,
            Self::EditVertices => strings::TOOL_EDIT_VERTICES,
            Self::Ruler => strings::TOOL_RULER,
        }
    }
}

/// Submodo de medição da régua geodésica.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RulerMode {
    #[default]
    Line,
    Polygon,
    Circle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct VertexRef {
    part: usize,
    ring: usize,
    vertex: usize,
}

#[derive(Debug, Clone)]
enum EditDrag {
    Vertex {
        target: VertexRef,
        original: Feature,
    },
    MoveFeature {
        start: LonLat,
        original: Feature,
    },
}

/// Estado das ferramentas de desenho, edição de vértices e régua.
#[derive(Debug, Default)]
pub struct ToolsState {
    pub draft_points: Vec<LonLat>,
    pub circle_center: Option<LonLat>,
    active_drag: Option<EditDrag>,
    pub ruler_mode: RulerMode,
    pub ruler_points: Vec<LonLat>,
    /// Quando `true`, a régua está ativamente adicionando pontos/ajustando o raio.
    /// Quando `false` mas há pontos, a medição está finalizada (mantida no mapa).
    pub ruler_plotting: bool,
    pub ruler_circle_center: Option<LonLat>,
    pub ruler_circle_radius_m: f64,
    ruler_circle_locked: bool,
    /// Vértice de polígono atualmente aderido pelo cursor na ferramenta Régua.
    pub ruler_snap_vertex: Option<LonLat>,
    pending_placemark_elevations: Vec<(LayerId, FeatureId, LonLat)>,
}

impl ToolsState {
    /// Drena marcadores recém-criados ou movidos aguardando consulta assíncrona de altitude.
    pub fn take_pending_placemark_elevations(&mut self) -> Vec<(LayerId, FeatureId, LonLat)> {
        std::mem::take(&mut self.pending_placemark_elevations)
    }

    /// Cancela qualquer rascunho ou arrasto em andamento ao trocar/cancelar ferramenta.
    pub fn cancel_active(&mut self, workspace: &mut WorkspaceState, places: &PlacesPanelState) {
        self.restore_pending_drag(workspace, places);
        self.draft_points.clear();
        self.circle_center = None;
        self.ruler_plotting = false;
        self.ruler_snap_vertex = None;
    }

    fn restore_pending_drag(&mut self, workspace: &mut WorkspaceState, places: &PlacesPanelState) {
        let Some(drag) = self.active_drag.take() else {
            return;
        };
        let Some((layer_id, feature_id)) = places.selected_features.first().copied() else {
            return;
        };
        let original = match drag {
            EditDrag::Vertex { original, .. } | EditDrag::MoveFeature { original, .. } => original,
        };
        if let Some(layer) = workspace.layers.get_mut(&layer_id)
            && let Some(slot) = layer.features.iter_mut().find(|f| f.id == feature_id)
        {
            *slot = original;
            layer.bump_revision();
        }
    }

    /// Processa cliques, arrastos e teclas de atalho da ferramenta ativa.
    #[allow(clippy::too_many_arguments)]
    pub fn handle_input(
        &mut self,
        ctx: &egui::Context,
        active_tool: &mut ActiveTool,
        output: &MapOutput,
        viewport: &MapViewport,
        workspace: &mut WorkspaceState,
        history: &mut CommandHistory,
        places: &mut PlacesPanelState,
        spatial_cache: &mut SpatialIndexCache,
    ) {
        let wants_kb = ctx.egui_wants_keyboard_input();
        let (enter, esc, backspace, shift, alt) = ctx.input(|i| {
            (
                !wants_kb && i.key_pressed(Key::Enter),
                !wants_kb && i.key_pressed(Key::Escape),
                !wants_kb && i.key_pressed(Key::Backspace),
                i.modifiers.shift,
                i.modifiers.alt,
            )
        });

        if esc {
            self.handle_escape(active_tool, workspace, places);
            if *active_tool != ActiveTool::Ruler {
                self.ruler_snap_vertex = None;
            }
            return;
        }

        if *active_tool != ActiveTool::Ruler {
            self.ruler_snap_vertex = None;
        }

        match *active_tool {
            ActiveTool::Navigate => {}
            ActiveTool::Placemark => {
                if let Some(ll) = output.clicked_lonlat {
                    let feature = create_point_feature(ll, next_feature_num(workspace));
                    if let Some((lid, fid)) =
                        commit_new_feature(feature, workspace, history, places)
                    {
                        self.pending_placemark_elevations.push((lid, fid, ll));
                    }
                }
            }
            ActiveTool::Path => {
                self.handle_poly_draft(
                    false, output, viewport, enter, backspace, workspace, history, places,
                );
            }
            ActiveTool::Polygon => {
                self.handle_poly_draft(
                    true, output, viewport, enter, backspace, workspace, history, places,
                );
            }
            ActiveTool::Circle => {
                self.handle_circle_draft(output, workspace, history, places);
            }
            ActiveTool::EditVertices => {
                self.handle_vertex_edit(
                    output,
                    viewport,
                    shift,
                    workspace,
                    history,
                    places,
                    spatial_cache,
                );
            }
            ActiveTool::Ruler => {
                self.handle_ruler_input(output, viewport, backspace, alt, workspace, spatial_cache);
            }
        }
    }

    fn handle_escape(
        &mut self,
        active_tool: &mut ActiveTool,
        workspace: &mut WorkspaceState,
        places: &PlacesPanelState,
    ) {
        match *active_tool {
            ActiveTool::Navigate => {}
            ActiveTool::Ruler => {
                if self.ruler_plotting {
                    // Encerra a plotagem mantendo a medição já feita (sem segmento até o cursor).
                    self.ruler_plotting = false;
                } else if !self.ruler_points.is_empty() || self.ruler_circle_center.is_some() {
                    // Segunda ESC (ou medição já finalizada): limpa a medição.
                    self.clear_ruler();
                } else {
                    *active_tool = ActiveTool::Navigate;
                }
            }
            ActiveTool::EditVertices => {
                if self.active_drag.is_some() {
                    self.restore_pending_drag(workspace, places);
                } else {
                    *active_tool = ActiveTool::Navigate;
                }
            }
            _ => {
                if !self.draft_points.is_empty() || self.circle_center.is_some() {
                    self.draft_points.clear();
                    self.circle_center = None;
                } else {
                    *active_tool = ActiveTool::Navigate;
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_poly_draft(
        &mut self,
        is_polygon: bool,
        output: &MapOutput,
        viewport: &MapViewport,
        enter: bool,
        backspace: bool,
        workspace: &mut WorkspaceState,
        history: &mut CommandHistory,
        places: &mut PlacesPanelState,
    ) {
        if backspace {
            self.draft_points.pop();
        }
        if let Some(ll) = output.clicked_lonlat
            && !is_duplicate_screen_point(
                self.draft_points.last().copied(),
                ll,
                viewport,
                output.map_rect,
            )
        {
            self.draft_points.push(ll);
        }
        let finish = enter || output.double_clicked_at.is_some();
        let min_pts = if is_polygon { 3 } else { 2 };
        if finish && self.draft_points.len() >= min_pts {
            self.commit_poly_draft(is_polygon, workspace, history, places);
        }
    }

    fn commit_poly_draft(
        &mut self,
        is_polygon: bool,
        workspace: &mut WorkspaceState,
        history: &mut CommandHistory,
        places: &mut PlacesPanelState,
    ) {
        let min_pts = if is_polygon { 3 } else { 2 };
        if self.draft_points.len() < min_pts {
            return;
        }
        let idx = next_feature_num(workspace);
        let feature = if is_polygon {
            create_polygon_feature(&self.draft_points, idx)
        } else {
            create_path_feature(&self.draft_points, idx)
        };
        commit_new_feature(feature, workspace, history, places);
        self.draft_points.clear();
    }

    fn handle_circle_draft(
        &mut self,
        output: &MapOutput,
        workspace: &mut WorkspaceState,
        history: &mut CommandHistory,
        places: &mut PlacesPanelState,
    ) {
        let Some(ll) = output.clicked_lonlat else {
            return;
        };
        if let Some(center) = self.circle_center {
            let (radius_m, _) = geodesic_distance_and_azimuth(center, ll);
            if radius_m >= 0.5 {
                let feature = create_circle_feature(center, radius_m, next_feature_num(workspace));
                commit_new_feature(feature, workspace, history, places);
                self.circle_center = None;
            }
        } else {
            self.circle_center = Some(ll);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_vertex_edit(
        &mut self,
        output: &MapOutput,
        viewport: &MapViewport,
        shift: bool,
        workspace: &mut WorkspaceState,
        history: &mut CommandHistory,
        places: &mut PlacesPanelState,
        spatial_cache: &mut SpatialIndexCache,
    ) {
        if self.active_drag.is_none()
            && let Some(click_ll) = output.clicked_lonlat
        {
            self.pick_feature_if_outside_handles(
                click_ll,
                viewport,
                output.map_rect,
                workspace,
                places,
                spatial_cache,
            );
        }

        let Some((layer_id, feature_id)) = places.selected_features.first().copied() else {
            return;
        };

        if self.active_drag.is_none()
            && let Some(sec_ll) = output.secondary_clicked_at
        {
            Self::try_remove_vertex_at(
                sec_ll,
                layer_id,
                feature_id,
                viewport,
                output.map_rect,
                workspace,
                history,
            );
            return;
        }

        if self.active_drag.is_none()
            && let Some(down_ll) = output.pointer_down_at
        {
            self.try_start_vertex_drag(
                down_ll,
                shift,
                layer_id,
                feature_id,
                viewport,
                output.map_rect,
                workspace,
            );
        }

        if let Some(drag_ll) = output.pointer_dragged_at {
            self.apply_live_drag(layer_id, feature_id, drag_ll, workspace);
        }

        if output.pointer_released_at.is_some() {
            self.commit_drag_release(layer_id, feature_id, workspace, history);
        }
    }

    fn pick_feature_if_outside_handles(
        &self,
        click_ll: LonLat,
        viewport: &MapViewport,
        map_rect: Rect,
        workspace: &WorkspaceState,
        places: &mut PlacesPanelState,
        spatial_cache: &mut SpatialIndexCache,
    ) {
        let _ = self;
        let hit_handle = places.selected_features.first().and_then(|(lid, fid)| {
            workspace
                .layers
                .get(lid)
                .and_then(|l| l.features.iter().find(|f| f.id == *fid))
                .filter(|f| {
                    find_nearest_vertex(&f.geometry, click_ll, viewport, map_rect).is_some()
                        || find_nearest_midpoint(&f.geometry, click_ll, viewport, map_rect)
                            .is_some()
                })
        });
        if hit_handle.is_none()
            && let Some(picked) =
                pick_feature(workspace, spatial_cache, click_ll, viewport.camera.zoom())
        {
            places.selected_features = vec![(picked.layer_id, picked.feature_id)];
        }
    }

    fn try_remove_vertex_at(
        sec_ll: LonLat,
        layer_id: LayerId,
        feature_id: FeatureId,
        viewport: &MapViewport,
        map_rect: Rect,
        workspace: &mut WorkspaceState,
        history: &mut CommandHistory,
    ) {
        let Some(orig) = workspace
            .layers
            .get(&layer_id)
            .and_then(|l| l.features.iter().find(|f| f.id == feature_id))
            .cloned()
        else {
            return;
        };
        let Some(vref) = find_nearest_vertex(&orig.geometry, sec_ll, viewport, map_rect) else {
            return;
        };
        let mut updated = orig.clone();
        if remove_vertex(&mut updated.geometry, vref) {
            history.execute(
                WorkspaceCommand::UpdateFeature {
                    layer_id,
                    feature_id,
                    before: Box::new(orig),
                    after: Box::new(updated),
                },
                workspace,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn try_start_vertex_drag(
        &mut self,
        down_ll: LonLat,
        shift: bool,
        layer_id: LayerId,
        feature_id: FeatureId,
        viewport: &MapViewport,
        map_rect: Rect,
        workspace: &mut WorkspaceState,
    ) {
        let Some(orig) = workspace
            .layers
            .get(&layer_id)
            .and_then(|l| l.features.iter().find(|f| f.id == feature_id))
            .cloned()
        else {
            return;
        };

        if shift {
            self.active_drag = Some(EditDrag::MoveFeature {
                start: down_ll,
                original: orig,
            });
        } else if let Some(target) =
            find_nearest_vertex(&orig.geometry, down_ll, viewport, map_rect)
        {
            self.active_drag = Some(EditDrag::Vertex {
                target,
                original: orig,
            });
        } else if let Some(mid) = find_nearest_midpoint(&orig.geometry, down_ll, viewport, map_rect)
        {
            let mut updated = orig.clone();
            if let Some(inserted_ref) = insert_vertex(&mut updated.geometry, mid, down_ll) {
                if let Some(layer_mut) = workspace.layers.get_mut(&layer_id)
                    && let Some(slot) = layer_mut.features.iter_mut().find(|f| f.id == feature_id)
                {
                    *slot = updated;
                    layer_mut.bump_revision();
                }
                self.active_drag = Some(EditDrag::Vertex {
                    target: inserted_ref,
                    original: orig,
                });
            }
        }
    }

    fn apply_live_drag(
        &self,
        layer_id: LayerId,
        feature_id: FeatureId,
        drag_ll: LonLat,
        workspace: &mut WorkspaceState,
    ) {
        let Some(drag) = &self.active_drag else {
            return;
        };
        let Some(layer_mut) = workspace.layers.get_mut(&layer_id) else {
            return;
        };
        let Some(slot) = layer_mut.features.iter_mut().find(|f| f.id == feature_id) else {
            return;
        };
        match drag {
            EditDrag::Vertex { target, .. } => {
                set_vertex(&mut slot.geometry, *target, drag_ll);
            }
            EditDrag::MoveFeature { start, original } => {
                let dlon = drag_ll.lon - start.lon;
                let dlat = drag_ll.lat - start.lat;
                slot.geometry = translate_geometry(&original.geometry, dlon, dlat);
            }
        }
        layer_mut.bump_revision();
    }

    fn commit_drag_release(
        &mut self,
        layer_id: LayerId,
        feature_id: FeatureId,
        workspace: &mut WorkspaceState,
        history: &mut CommandHistory,
    ) {
        let Some(drag) = self.active_drag.take() else {
            return;
        };
        let original = match drag {
            EditDrag::Vertex { original, .. } | EditDrag::MoveFeature { original, .. } => original,
        };
        if let Some(mut current) = workspace
            .layers
            .get(&layer_id)
            .and_then(|l| l.features.iter().find(|f| f.id == feature_id))
            .cloned()
            && current != original
        {
            let moved_point = sync_placemark_attributes_if_point(&mut current, None);
            if history.execute(
                WorkspaceCommand::UpdateFeature {
                    layer_id,
                    feature_id,
                    before: Box::new(original),
                    after: Box::new(current),
                },
                workspace,
            ) && let Some(new_ll) = moved_point
            {
                self.pending_placemark_elevations
                    .push((layer_id, feature_id, new_ll));
            }
        }
    }

    fn handle_ruler_input(
        &mut self,
        output: &MapOutput,
        viewport: &MapViewport,
        backspace: bool,
        alt: bool,
        workspace: &WorkspaceState,
        spatial_cache: &mut SpatialIndexCache,
    ) {
        let zoom = viewport.camera.zoom();
        let snapped_hover = if alt {
            None
        } else {
            output.hover_lonlat.and_then(|ll| {
                rm_core::snap_polygon_vertex(
                    workspace,
                    spatial_cache,
                    ll,
                    zoom,
                    RULER_SNAP_TOLERANCE_PX,
                )
            })
        };
        self.ruler_snap_vertex = snapped_hover;

        // Clique direito encerra a plotagem mantendo a medição já feita.
        if output.secondary_clicked_at.is_some() && self.ruler_plotting {
            self.ruler_plotting = false;
            return;
        }

        if backspace && self.ruler_mode != RulerMode::Circle && self.ruler_plotting {
            self.ruler_points.pop();
        }

        let snap_point = |ll: LonLat, cache: &mut SpatialIndexCache| -> LonLat {
            if alt {
                ll
            } else {
                rm_core::snap_polygon_vertex(workspace, cache, ll, zoom, RULER_SNAP_TOLERANCE_PX)
                    .unwrap_or(ll)
            }
        };

        match self.ruler_mode {
            RulerMode::Line | RulerMode::Polygon => {
                if let Some(ll) = output.clicked_lonlat {
                    let snapped = snap_point(ll, spatial_cache);
                    if !self.ruler_plotting {
                        // Novo clique esquerdo inicia uma nova medição.
                        self.clear_ruler();
                        self.ruler_plotting = true;
                    }
                    if !is_duplicate_screen_point(
                        self.ruler_points.last().copied(),
                        snapped,
                        viewport,
                        output.map_rect,
                    ) {
                        self.ruler_points.push(snapped);
                    }
                }
            }
            RulerMode::Circle => {
                if let Some(hover_ll) = snapped_hover.or(output.hover_lonlat)
                    && let Some(center) = self.ruler_circle_center
                    && !self.ruler_circle_locked
                {
                    self.ruler_circle_radius_m = geodesic_distance_and_azimuth(center, hover_ll).0;
                }
                if let Some(click_ll) = output.clicked_lonlat {
                    let snapped = snap_point(click_ll, spatial_cache);
                    if self.ruler_circle_center.is_none() {
                        // Inicia novo círculo: define o centro.
                        self.clear_ruler();
                        self.ruler_circle_center = Some(snapped);
                        self.ruler_circle_radius_m = 0.0;
                        self.ruler_circle_locked = false;
                        self.ruler_plotting = true;
                    } else if !self.ruler_circle_locked {
                        // Trava o raio e finaliza a plotagem.
                        if let Some(center) = self.ruler_circle_center {
                            self.ruler_circle_radius_m =
                                geodesic_distance_and_azimuth(center, snapped).0;
                            self.ruler_circle_locked = true;
                            self.ruler_plotting = false;
                        }
                    } else {
                        // Círculo já finalizado: novo clique inicia uma nova medição.
                        self.clear_ruler();
                        self.ruler_circle_center = Some(snapped);
                        self.ruler_circle_radius_m = 0.0;
                        self.ruler_circle_locked = false;
                        self.ruler_plotting = true;
                    }
                }
            }
        }

        self.ruler_snap_vertex = snapped_hover;
    }

    pub fn clear_ruler(&mut self) {
        self.ruler_points.clear();
        self.ruler_plotting = false;
        self.ruler_circle_center = None;
        self.ruler_circle_radius_m = 0.0;
        self.ruler_circle_locked = false;
        self.ruler_snap_vertex = None;
    }

    /// Renderiza guias visuais de desenho, vértices e régua sobre o mapa.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_overlays(
        &self,
        painter: &egui::Painter,
        viewport: &MapViewport,
        rect: Rect,
        palette: &Palette,
        active_tool: ActiveTool,
        hover_lonlat: Option<LonLat>,
        workspace: &WorkspaceState,
        places: &PlacesPanelState,
    ) {
        match active_tool {
            ActiveTool::Path | ActiveTool::Polygon => {
                draw_poly_draft_overlay(
                    painter,
                    viewport,
                    rect,
                    palette,
                    &self.draft_points,
                    hover_lonlat,
                    active_tool == ActiveTool::Polygon,
                );
            }
            ActiveTool::Circle => {
                draw_circle_overlay(
                    painter,
                    viewport,
                    rect,
                    palette.accent,
                    self.circle_center,
                    hover_lonlat,
                    None,
                );
            }
            ActiveTool::EditVertices => {
                if let Some((lid, fid)) = places.selected_features.first().copied()
                    && let Some(feat) = workspace
                        .layers
                        .get(&lid)
                        .and_then(|l| l.features.iter().find(|f| f.id == fid))
                {
                    draw_vertex_handles(painter, viewport, rect, palette, &feat.geometry);
                }
            }
            ActiveTool::Ruler => {
                self.draw_ruler_overlay(painter, viewport, rect, palette, hover_lonlat);
            }
            ActiveTool::Navigate | ActiveTool::Placemark => {}
        }
    }

    fn draw_ruler_overlay(
        &self,
        painter: &egui::Painter,
        viewport: &MapViewport,
        rect: Rect,
        palette: &Palette,
        hover_lonlat: Option<LonLat>,
    ) {
        let color = Color32::from_rgb(245, 166, 35);
        let effective_hover = self.ruler_snap_vertex.or(hover_lonlat);
        // Só desenha o segmento até o cursor enquanto a plotagem está ativa.
        let hover = if self.ruler_plotting {
            effective_hover
        } else {
            None
        };
        match self.ruler_mode {
            RulerMode::Line | RulerMode::Polygon => {
                draw_poly_draft_overlay(
                    painter,
                    viewport,
                    rect,
                    palette,
                    &self.ruler_points,
                    hover,
                    self.ruler_mode == RulerMode::Polygon,
                );
                // Rótulos de distância em cada segmento medido.
                for pair in self.ruler_points.windows(2) {
                    let (dist, _) = geodesic_distance_and_azimuth(pair[0], pair[1]);
                    let p0 = viewport.lonlat_to_screen(pair[0], rect);
                    let p1 = viewport.lonlat_to_screen(pair[1], rect);
                    let mid = pos2(f32::midpoint(p0.x, p1.x), f32::midpoint(p0.y, p1.y));
                    draw_badge_label(painter, mid, &format_distance_pt(dist), color);
                }
            }
            RulerMode::Circle => {
                draw_circle_overlay(
                    painter,
                    viewport,
                    rect,
                    color,
                    self.ruler_circle_center,
                    if self.ruler_circle_locked {
                        None
                    } else {
                        effective_hover
                    },
                    self.ruler_circle_locked
                        .then_some(self.ruler_circle_radius_m),
                );
            }
        }

        if let Some(snap_ll) = self.ruler_snap_vertex {
            draw_snap_indicator(painter, viewport.lonlat_to_screen(snap_ll, rect), color);
        }
    }

    /// Renderiza a barra flutuante de rascunho e a janela flutuante da régua geodésica.
    ///
    /// Retorna `Some(coords)` quando o usuário solicita abrir o perfil de elevação da régua.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_floating_ui(
        &mut self,
        ctx: &egui::Context,
        rect: Rect,
        palette: &Palette,
        active_tool: &mut ActiveTool,
        alqueire: AlqueireKind,
        workspace: &mut WorkspaceState,
        history: &mut CommandHistory,
        places: &mut PlacesPanelState,
    ) -> Option<Vec<LonLat>> {
        if matches!(
            *active_tool,
            ActiveTool::Placemark
                | ActiveTool::Path
                | ActiveTool::Polygon
                | ActiveTool::Circle
                | ActiveTool::EditVertices
        ) {
            self.draw_draft_bar(ctx, rect, palette, active_tool, workspace, history, places);
        }

        if *active_tool == ActiveTool::Ruler {
            return self.draw_ruler_window(
                ctx,
                rect,
                palette,
                active_tool,
                alqueire,
                workspace,
                history,
                places,
            );
        }
        None
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_draft_bar(
        &mut self,
        ctx: &egui::Context,
        rect: Rect,
        palette: &Palette,
        active_tool: &mut ActiveTool,
        workspace: &mut WorkspaceState,
        history: &mut CommandHistory,
        places: &mut PlacesPanelState,
    ) {
        let hint = match *active_tool {
            ActiveTool::Placemark => strings::DRAFT_HINT_POINT,
            ActiveTool::Path => strings::DRAFT_HINT_PATH,
            ActiveTool::Polygon => strings::DRAFT_HINT_POLYGON,
            ActiveTool::Circle => {
                if self.circle_center.is_some() {
                    strings::DRAFT_HINT_CIRCLE_RADIUS
                } else {
                    strings::DRAFT_HINT_CIRCLE_CENTER
                }
            }
            ActiveTool::EditVertices => {
                if places.selected_features.is_empty() {
                    strings::DRAFT_NO_FEATURE_EDIT
                } else {
                    strings::DRAFT_HINT_EDIT_VERTICES
                }
            }
            _ => "",
        };

        Area::new(egui::Id::unique("rm_draft_floating_bar"))
            .order(Order::Foreground)
            .anchor(Align2::CENTER_TOP, vec2(0.0, 12.0))
            .constrain_to(rect)
            .show(ctx, |ui| {
                Frame::new()
                    .fill(palette.map_overlay_bg)
                    .stroke(Stroke::new(1.0, palette.accent.gamma_multiply(0.6)))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(12, 6))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(hint).small().color(palette.text));
                            if matches!(*active_tool, ActiveTool::Path | ActiveTool::Polygon) {
                                let min_pts = if *active_tool == ActiveTool::Polygon {
                                    3
                                } else {
                                    2
                                };
                                if !self.draft_points.is_empty()
                                    && ui.small_button(strings::DRAFT_UNDO_VERTEX).clicked()
                                {
                                    self.draft_points.pop();
                                }
                                if self.draft_points.len() >= min_pts
                                    && ui.small_button(strings::DRAFT_FINISH).clicked()
                                {
                                    self.commit_poly_draft(
                                        *active_tool == ActiveTool::Polygon,
                                        workspace,
                                        history,
                                        places,
                                    );
                                }
                            }
                            if ui.small_button(strings::DRAFT_CANCEL).clicked() {
                                self.cancel_active(workspace, places);
                                *active_tool = ActiveTool::Navigate;
                            }
                        });
                    });
            });
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_ruler_window(
        &mut self,
        ctx: &egui::Context,
        rect: Rect,
        palette: &Palette,
        active_tool: &mut ActiveTool,
        alqueire: AlqueireKind,
        workspace: &mut WorkspaceState,
        history: &mut CommandHistory,
        places: &mut PlacesPanelState,
    ) -> Option<Vec<LonLat>> {
        let mut open = true;
        let mut profile_coords = None;
        Window::new(format!("{} {}", icons::RULER, strings::RULER_TITLE))
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .constrain_to(rect)
            .default_pos(pos2(rect.left() + 14.0, rect.top() + 14.0))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    for (mode, label) in [
                        (RulerMode::Line, strings::RULER_MODE_LINE),
                        (RulerMode::Polygon, strings::RULER_MODE_POLYGON),
                        (RulerMode::Circle, strings::RULER_MODE_CIRCLE),
                    ] {
                        if ui
                            .selectable_label(self.ruler_mode == mode, label)
                            .clicked()
                        {
                            self.ruler_mode = mode;
                            self.clear_ruler();
                        }
                    }
                });
                ui.separator();
                self.draw_ruler_metrics(ui, palette, alqueire);
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    if self.ruler_mode != RulerMode::Circle
                        && !self.ruler_points.is_empty()
                        && ui.small_button(strings::DRAFT_UNDO_VERTEX).clicked()
                    {
                        self.ruler_points.pop();
                    }
                    if ui.small_button(strings::RULER_CLEAR).clicked() {
                        self.clear_ruler();
                    }
                    let can_save = match self.ruler_mode {
                        RulerMode::Line => self.ruler_points.len() >= 2,
                        RulerMode::Polygon => self.ruler_points.len() >= 3,
                        RulerMode::Circle => {
                            self.ruler_circle_center.is_some() && self.ruler_circle_radius_m >= 0.5
                        }
                    };
                    if ui
                        .add_enabled(can_save, egui::Button::new(strings::RULER_SAVE).small())
                        .clicked()
                    {
                        self.save_ruler_to_places(alqueire, workspace, history, places);
                    }
                    if self.ruler_mode == RulerMode::Line
                        && self.ruler_points.len() >= 2
                        && ui
                            .small_button(format!(
                                "{} {}",
                                icons::MOUNTAINS,
                                strings::ELEV_PROFILE_TITLE
                            ))
                            .clicked()
                    {
                        profile_coords = Some(self.ruler_points.clone());
                    }
                });
            });

        if !open {
            *active_tool = ActiveTool::Navigate;
            self.ruler_snap_vertex = None;
        }
        profile_coords
    }

    fn draw_ruler_metrics(&self, ui: &mut egui::Ui, palette: &Palette, alqueire: AlqueireKind) {
        match self.ruler_mode {
            RulerMode::Line => {
                if self.ruler_points.len() < 2 {
                    ui.label(
                        RichText::new(strings::RULER_HINT)
                            .small()
                            .color(palette.muted),
                    );
                    return;
                }
                let coords = lonlats_to_coords(&self.ruler_points);
                let total = geodesic_line_length_m(&coords);
                let n = self.ruler_points.len();
                let (last_len, az) = geodesic_distance_and_azimuth(
                    self.ruler_points[n - 2],
                    self.ruler_points[n - 1],
                );
                metric_row(ui, strings::RULER_TOTAL_DIST, &format_distance_pt(total));
                metric_row(ui, strings::RULER_LAST_SEG, &format_distance_pt(last_len));
                metric_row(ui, strings::RULER_AZIMUTH, &format_azimuth_pt(az));
            }
            RulerMode::Polygon => {
                if self.ruler_points.len() < 3 {
                    ui.label(
                        RichText::new(strings::RULER_HINT)
                            .small()
                            .color(palette.muted),
                    );
                    return;
                }
                let coords = lonlats_to_coords(&self.ruler_points);
                let (area_m2, perim_m) = geodesic_ring_area_perimeter(&coords);
                let summary = area_summary(area_m2, alqueire.sq_meters());
                metric_row(ui, strings::RULER_PERIMETER, &format_distance_pt(perim_m));
                metric_row(
                    ui,
                    strings::RULER_AREA,
                    &format_area_pt(area_m2, alqueire.sq_meters(), "alq"),
                );
                metric_row(
                    ui,
                    alqueire.label(),
                    &format!("{:.4} alq", summary.alqueires),
                );
            }
            RulerMode::Circle => {
                let Some(center) = self.ruler_circle_center else {
                    ui.label(
                        RichText::new(strings::RULER_HINT)
                            .small()
                            .color(palette.muted),
                    );
                    return;
                };
                let r = self.ruler_circle_radius_m;
                let (area_m2, perim_m) = if r >= 0.5 {
                    let poly = geodesic_circle_polygon(center, r, 72);
                    geodesic_polygon_area_perimeter(&poly)
                } else {
                    (0.0, 0.0)
                };
                let summary = area_summary(area_m2, alqueire.sq_meters());
                metric_row(ui, strings::RULER_RADIUS, &format_distance_pt(r));
                metric_row(ui, strings::RULER_PERIMETER, &format_distance_pt(perim_m));
                metric_row(
                    ui,
                    strings::RULER_AREA,
                    &format_area_pt(area_m2, alqueire.sq_meters(), "alq"),
                );
                metric_row(
                    ui,
                    alqueire.label(),
                    &format!("{:.4} alq", summary.alqueires),
                );
            }
        }
    }

    fn save_ruler_to_places(
        &self,
        alqueire: AlqueireKind,
        workspace: &mut WorkspaceState,
        history: &mut CommandHistory,
        places: &mut PlacesPanelState,
    ) {
        let idx = next_feature_num(workspace);
        let mut feature = match self.ruler_mode {
            RulerMode::Line => {
                let mut f = create_path_feature(&self.ruler_points, idx);
                f.name = format!("Medição Linha {idx}");
                let coords = lonlats_to_coords(&self.ruler_points);
                let total = geodesic_line_length_m(&coords);
                f.attributes
                    .insert("comprimento_m".to_owned(), AttrValue::Float(total));
                f
            }
            RulerMode::Polygon => {
                let mut f = create_polygon_feature(&self.ruler_points, idx);
                f.name = format!("Medição Área {idx}");
                let coords = lonlats_to_coords(&self.ruler_points);
                let (area_m2, perim_m) = geodesic_ring_area_perimeter(&coords);
                let summary = area_summary(area_m2, alqueire.sq_meters());
                f.attributes
                    .insert("area_m2".to_owned(), AttrValue::Float(area_m2));
                f.attributes
                    .insert("area_ha".to_owned(), AttrValue::Float(summary.ha));
                f.attributes
                    .insert("alqueires".to_owned(), AttrValue::Float(summary.alqueires));
                f.attributes
                    .insert("perimetro_m".to_owned(), AttrValue::Float(perim_m));
                f
            }
            RulerMode::Circle => {
                let Some(center) = self.ruler_circle_center else {
                    return;
                };
                let mut f = create_circle_feature(center, self.ruler_circle_radius_m, idx);
                f.name = format!("Medição Círculo {idx}");
                let poly = geodesic_circle_polygon(center, self.ruler_circle_radius_m, 72);
                let (area_m2, perim_m) = geodesic_polygon_area_perimeter(&poly);
                let summary = area_summary(area_m2, alqueire.sq_meters());
                f.attributes.insert(
                    "raio_m".to_owned(),
                    AttrValue::Float(self.ruler_circle_radius_m),
                );
                f.attributes
                    .insert("area_m2".to_owned(), AttrValue::Float(area_m2));
                f.attributes
                    .insert("alqueires".to_owned(), AttrValue::Float(summary.alqueires));
                f.attributes
                    .insert("perimetro_m".to_owned(), AttrValue::Float(perim_m));
                f
            }
        };
        feature.description = format!("Salvo pela {}", strings::RULER_TITLE);
        commit_new_feature(feature, workspace, history, places);
    }
}

fn metric_row(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("{label}:")).small());
        ui.label(RichText::new(value).small().strong().monospace());
    });
}

fn is_duplicate_screen_point(
    prev: Option<LonLat>,
    next: LonLat,
    viewport: &MapViewport,
    rect: Rect,
) -> bool {
    let Some(p0) = prev else {
        return false;
    };
    let s0 = viewport.lonlat_to_screen(p0, rect);
    let s1 = viewport.lonlat_to_screen(next, rect);
    s0.distance(s1) < 2.5
}

fn next_feature_num(workspace: &WorkspaceState) -> usize {
    workspace
        .layers
        .values()
        .map(|l| l.features.len())
        .sum::<usize>()
        + 1
}

/// Salva uma nova feição criando uma nova camada dedicada com o nome do elemento:
/// - se uma pasta estiver selecionada, insere a camada dentro dela;
/// - se uma camada estiver selecionada, agrupa ambas em uma nova pasta e inicia renomeação;
/// - se nada estiver selecionado, insere na raiz de "Meus Lugares".
pub(crate) fn commit_new_feature(
    feature: Feature,
    workspace: &mut WorkspaceState,
    history: &mut CommandHistory,
    places: &mut PlacesPanelState,
) -> Option<(LayerId, FeatureId)> {
    let layer_name = {
        let trimmed = feature.name.trim();
        if trimmed.is_empty() {
            strings::PLACES_DEFAULT_LAYER
        } else {
            trimmed
        }
    };
    let style = rm_core::LayerStyle::preset_for_index(workspace.layers.len());
    let mut layer = VectorLayer::new_empty(layer_name, style);
    let layer_id = layer.id;
    let fid = feature.id;
    layer.features.push(feature);
    let new_node_id = NodeId::new();

    let selected = places
        .selected_node
        .and_then(|nid| workspace.nodes.get(&nid).map(|n| (nid, &n.kind)));

    match selected {
        Some((folder_id, TreeNodeKind::Folder(folder))) => {
            let index = folder.children.len();
            if history.execute(
                WorkspaceCommand::CreateLayer {
                    node_id: new_node_id,
                    parent: Some(folder_id),
                    index,
                    layer,
                },
                workspace,
            ) {
                if let Some(rm_core::TreeNode {
                    kind: TreeNodeKind::Folder(folder_mut),
                    ..
                }) = workspace.nodes.get_mut(&folder_id)
                {
                    folder_mut.expanded = true;
                }
                places.selected_node = Some(folder_id);
                places.selected_features = vec![(layer_id, fid)];
                return Some((layer_id, fid));
            }
        }
        Some((target_layer_node_id, TreeNodeKind::Layer(_))) => {
            let folder_id = NodeId::new();
            if let Some(cmd) = WorkspaceCommand::group_new_layer_in_folder(
                workspace,
                target_layer_node_id,
                folder_id,
                strings::PLACES_DEFAULT_FOLDER,
                new_node_id,
                layer,
            ) && history.execute(cmd, workspace)
            {
                places.selected_node = Some(folder_id);
                places.start_rename(folder_id, workspace);
                places.selected_features = vec![(layer_id, fid)];
                return Some((layer_id, fid));
            }
        }
        None => {
            let index = workspace.root_children.len();
            if history.execute(
                WorkspaceCommand::CreateLayer {
                    node_id: new_node_id,
                    parent: None,
                    index,
                    layer,
                },
                workspace,
            ) {
                places.selected_node = Some(new_node_id);
                places.selected_features = vec![(layer_id, fid)];
                return Some((layer_id, fid));
            }
        }
    }
    None
}

fn create_point_feature(ll: LonLat, index: usize) -> Feature {
    let mut feat = Feature::new(
        format!("{} {index}", strings::DRAW_PLACEMARK_DEFAULT),
        Geometry::Point(Point::new(ll.lon, ll.lat)),
    );
    populate_placemark_attributes(&mut feat, ll, None);
    feat
}

fn create_path_feature(pts: &[LonLat], index: usize) -> Feature {
    let coords: Vec<Coord<f64>> = pts.iter().map(|p| Coord { x: p.lon, y: p.lat }).collect();
    Feature::new(
        format!("{} {index}", strings::DRAW_PATH_DEFAULT),
        Geometry::LineString(LineString::new(coords)),
    )
}

fn create_polygon_feature(pts: &[LonLat], index: usize) -> Feature {
    let mut coords: Vec<Coord<f64>> = pts.iter().map(|p| Coord { x: p.lon, y: p.lat }).collect();
    if let (Some(first), Some(last)) = (coords.first().copied(), coords.last().copied())
        && first != last
    {
        coords.push(first);
    }
    Feature::new(
        format!("{} {index}", strings::DRAW_POLYGON_DEFAULT),
        Geometry::Polygon(Polygon::new(LineString::new(coords), Vec::new())),
    )
}

fn create_circle_feature(center: LonLat, radius_m: f64, index: usize) -> Feature {
    let poly = geodesic_circle_polygon(center, radius_m, 72);
    let mut feat = Feature::new(
        format!("{} {index}", strings::DRAW_CIRCLE_DEFAULT),
        Geometry::Polygon(poly),
    );
    feat.attributes
        .insert("raio_m".to_owned(), AttrValue::Float(radius_m));
    feat
}

fn lonlats_to_coords(pts: &[LonLat]) -> Vec<Coord<f64>> {
    pts.iter().map(|p| Coord { x: p.lon, y: p.lat }).collect()
}

fn draw_poly_draft_overlay(
    painter: &egui::Painter,
    viewport: &MapViewport,
    rect: Rect,
    palette: &Palette,
    points: &[LonLat],
    hover_lonlat: Option<LonLat>,
    closed: bool,
) {
    if points.is_empty() {
        return;
    }
    let stroke_color = palette.accent;
    let mut pts_preview: Vec<LonLat> = points.to_vec();
    if let Some(h) = hover_lonlat {
        pts_preview.push(h);
    }
    let screen_pts: Vec<Pos2> = pts_preview
        .iter()
        .map(|ll| viewport.lonlat_to_screen(*ll, rect))
        .collect();

    if closed && screen_pts.len() >= 3 {
        painter.add(egui::Shape::convex_polygon(
            screen_pts.clone(),
            stroke_color.gamma_multiply(0.16),
            Stroke::NONE,
        ));
    }
    if screen_pts.len() >= 2 {
        if closed && screen_pts.len() >= 3 {
            let mut ring = screen_pts.clone();
            ring.push(screen_pts[0]);
            painter.line(ring, Stroke::new(2.0, stroke_color));
        } else {
            painter.line(screen_pts, Stroke::new(2.0, stroke_color));
        }
    }

    for pt in points {
        let p = viewport.lonlat_to_screen(*pt, rect);
        painter.circle_filled(p, 4.5, Color32::WHITE);
        painter.circle_stroke(p, 4.5, Stroke::new(1.5, stroke_color));
    }

    if let (Some(last), Some(hover)) = (points.last().copied(), hover_lonlat) {
        let (dist, _) = geodesic_distance_and_azimuth(last, hover);
        let h_pos = viewport.lonlat_to_screen(hover, rect);
        draw_badge_label(
            painter,
            h_pos + vec2(14.0, -14.0),
            &format_distance_pt(dist),
            stroke_color,
        );
    }
}

fn draw_circle_overlay(
    painter: &egui::Painter,
    viewport: &MapViewport,
    rect: Rect,
    color: Color32,
    center_opt: Option<LonLat>,
    hover_lonlat: Option<LonLat>,
    locked_radius_m: Option<f64>,
) {
    let Some(center) = center_opt else {
        return;
    };
    let c_pos = viewport.lonlat_to_screen(center, rect);
    painter.circle_filled(c_pos, 5.0, color);

    let radius_m = locked_radius_m
        .or_else(|| hover_lonlat.map(|h| geodesic_distance_and_azimuth(center, h).0));
    let Some(r) = radius_m.filter(|r| *r >= 0.5) else {
        return;
    };

    let poly = geodesic_circle_polygon(center, r, 72);
    let screen_ring: Vec<Pos2> = poly
        .exterior()
        .0
        .iter()
        .map(|c| viewport.lonlat_to_screen(LonLat::new(c.x, c.y), rect))
        .collect();
    if screen_ring.len() >= 3 {
        painter.line(screen_ring, Stroke::new(2.0, color));
    }

    let label_pos = hover_lonlat.map_or(c_pos + vec2(18.0, -14.0), |h| {
        let h_pos = viewport.lonlat_to_screen(h, rect);
        painter.line_segment([c_pos, h_pos], Stroke::new(1.5, color.gamma_multiply(0.8)));
        pos2(
            f32::midpoint(c_pos.x, h_pos.x),
            f32::midpoint(c_pos.y, h_pos.y),
        )
    });
    draw_badge_label(
        painter,
        label_pos,
        &format!("r = {}", format_distance_pt(r)),
        color,
    );
}

fn draw_snap_indicator(painter: &egui::Painter, pos: Pos2, accent: Color32) {
    painter.circle_stroke(
        pos,
        8.5,
        Stroke::new(3.0, Color32::from_rgba_unmultiplied(15, 18, 24, 220)),
    );
    painter.circle_stroke(pos, 7.5, Stroke::new(2.0, accent));
    painter.circle_filled(pos, 3.0, Color32::WHITE);
}

fn draw_badge_label(painter: &egui::Painter, pos: Pos2, text: &str, accent: Color32) {
    let font = FontId::monospace(11.0);
    let galley = painter.layout_no_wrap(text.to_owned(), font, Color32::WHITE);
    let pad = vec2(6.0, 3.0);
    let r = Rect::from_min_size(pos, galley.size() + pad * 2.0);
    painter.rect_filled(
        r,
        CornerRadius::same(4),
        Color32::from_rgba_unmultiplied(20, 24, 30, 215),
    );
    painter.rect_stroke(
        r,
        CornerRadius::same(4),
        Stroke::new(1.0, accent),
        StrokeKind::Inside,
    );
    painter.galley(r.min + pad, galley, Color32::WHITE);
}

fn draw_vertex_handles(
    painter: &egui::Painter,
    viewport: &MapViewport,
    rect: Rect,
    palette: &Palette,
    geom: &Geometry<f64>,
) {
    for (_, ll) in collect_vertices(geom) {
        let p = viewport.lonlat_to_screen(ll, rect);
        painter.circle_filled(p, 5.0, Color32::WHITE);
        painter.circle_stroke(p, 5.0, Stroke::new(2.0, palette.accent));
    }
    for (_, ll) in collect_midpoints(geom) {
        let p = viewport.lonlat_to_screen(ll, rect);
        painter.circle_filled(p, 3.5, palette.accent.gamma_multiply(0.75));
        painter.circle_stroke(p, 3.5, Stroke::new(1.0, Color32::WHITE));
    }
}

fn collect_vertices(geom: &Geometry<f64>) -> Vec<(VertexRef, LonLat)> {
    let mut out = Vec::new();
    match geom {
        Geometry::Point(p) => out.push((
            VertexRef {
                part: 0,
                ring: 0,
                vertex: 0,
            },
            LonLat::new(p.x(), p.y()),
        )),
        Geometry::LineString(ls) => push_linestring_vertices(ls, 0, 0, false, &mut out),
        Geometry::Polygon(poly) => push_polygon_vertices(poly, 0, &mut out),
        Geometry::MultiPoint(mp) => {
            for (idx, p) in mp.0.iter().enumerate() {
                out.push((
                    VertexRef {
                        part: idx,
                        ring: 0,
                        vertex: 0,
                    },
                    LonLat::new(p.x(), p.y()),
                ));
            }
        }
        Geometry::MultiLineString(mls) => {
            for (part, ls) in mls.0.iter().enumerate() {
                push_linestring_vertices(ls, part, 0, false, &mut out);
            }
        }
        Geometry::MultiPolygon(mpoly) => {
            for (part, poly) in mpoly.0.iter().enumerate() {
                push_polygon_vertices(poly, part, &mut out);
            }
        }
        _ => {}
    }
    out
}

fn push_linestring_vertices(
    ls: &LineString<f64>,
    part: usize,
    ring: usize,
    is_closed_ring: bool,
    out: &mut Vec<(VertexRef, LonLat)>,
) {
    let coords = &ls.0;
    let count = if is_closed_ring && coords.len() >= 2 && coords.first() == coords.last() {
        coords.len() - 1
    } else {
        coords.len()
    };
    for (idx, c) in coords.iter().take(count).enumerate() {
        out.push((
            VertexRef {
                part,
                ring,
                vertex: idx,
            },
            LonLat::new(c.x, c.y),
        ));
    }
}

fn push_polygon_vertices(poly: &Polygon<f64>, part: usize, out: &mut Vec<(VertexRef, LonLat)>) {
    push_linestring_vertices(poly.exterior(), part, 0, true, out);
    for (r_idx, hole) in poly.interiors().iter().enumerate() {
        push_linestring_vertices(hole, part, r_idx + 1, true, out);
    }
}

fn collect_midpoints(geom: &Geometry<f64>) -> Vec<(VertexRef, LonLat)> {
    let mut out = Vec::new();
    match geom {
        Geometry::LineString(ls) => push_linestring_midpoints(ls, 0, 0, false, &mut out),
        Geometry::Polygon(poly) => {
            push_linestring_midpoints(poly.exterior(), 0, 0, true, &mut out);
            for (r_idx, hole) in poly.interiors().iter().enumerate() {
                push_linestring_midpoints(hole, 0, r_idx + 1, true, &mut out);
            }
        }
        Geometry::MultiLineString(mls) => {
            for (part, ls) in mls.0.iter().enumerate() {
                push_linestring_midpoints(ls, part, 0, false, &mut out);
            }
        }
        Geometry::MultiPolygon(mpoly) => {
            for (part, poly) in mpoly.0.iter().enumerate() {
                push_linestring_midpoints(poly.exterior(), part, 0, true, &mut out);
                for (r_idx, hole) in poly.interiors().iter().enumerate() {
                    push_linestring_midpoints(hole, part, r_idx + 1, true, &mut out);
                }
            }
        }
        _ => {}
    }
    out
}

fn push_linestring_midpoints(
    ls: &LineString<f64>,
    part: usize,
    ring: usize,
    is_closed_ring: bool,
    out: &mut Vec<(VertexRef, LonLat)>,
) {
    let coords = &ls.0;
    let unique_len = if is_closed_ring && coords.len() >= 2 && coords.first() == coords.last() {
        coords.len() - 1
    } else {
        coords.len()
    };
    if unique_len < 2 {
        return;
    }
    let edges = if is_closed_ring {
        unique_len
    } else {
        unique_len - 1
    };
    for i in 0..edges {
        let a = coords[i];
        let b = coords[(i + 1) % unique_len];
        out.push((
            VertexRef {
                part,
                ring,
                vertex: i,
            },
            LonLat::new(f64::midpoint(a.x, b.x), f64::midpoint(a.y, b.y)),
        ));
    }
}

fn find_nearest_vertex(
    geom: &Geometry<f64>,
    ll: LonLat,
    viewport: &MapViewport,
    rect: Rect,
) -> Option<VertexRef> {
    let target = viewport.lonlat_to_screen(ll, rect);
    collect_vertices(geom)
        .into_iter()
        .filter_map(|(vref, v_ll)| {
            let d = viewport.lonlat_to_screen(v_ll, rect).distance(target);
            (d <= VERTEX_HIT_PX).then_some((vref, d))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(vref, _)| vref)
}

fn find_nearest_midpoint(
    geom: &Geometry<f64>,
    ll: LonLat,
    viewport: &MapViewport,
    rect: Rect,
) -> Option<VertexRef> {
    let target = viewport.lonlat_to_screen(ll, rect);
    collect_midpoints(geom)
        .into_iter()
        .filter_map(|(vref, m_ll)| {
            let d = viewport.lonlat_to_screen(m_ll, rect).distance(target);
            (d <= MIDPOINT_HIT_PX).then_some((vref, d))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(vref, _)| vref)
}

fn set_vertex(geom: &mut Geometry<f64>, vref: VertexRef, ll: LonLat) {
    let c = Coord {
        x: ll.lon,
        y: ll.lat,
    };
    match geom {
        Geometry::Point(p) => *p = Point::new(ll.lon, ll.lat),
        Geometry::LineString(ls) => set_linestring_coord(ls, vref.vertex, c, false),
        Geometry::Polygon(poly) => set_polygon_coord(poly, vref, c),
        Geometry::MultiPoint(mp) => {
            if let Some(p) = mp.0.get_mut(vref.part) {
                *p = Point::new(ll.lon, ll.lat);
            }
        }
        Geometry::MultiLineString(mls) => {
            if let Some(ls) = mls.0.get_mut(vref.part) {
                set_linestring_coord(ls, vref.vertex, c, false);
            }
        }
        Geometry::MultiPolygon(mpoly) => {
            if let Some(poly) = mpoly.0.get_mut(vref.part) {
                set_polygon_coord(poly, vref, c);
            }
        }
        _ => {}
    }
}

fn set_linestring_coord(ls: &mut LineString<f64>, idx: usize, coord: Coord<f64>, closed: bool) {
    if let Some(slot) = ls.0.get_mut(idx) {
        *slot = coord;
    }
    if closed && idx == 0 && ls.0.len() >= 2 {
        let last_idx = ls.0.len() - 1;
        ls.0[last_idx] = coord;
    }
}

fn set_polygon_coord(poly: &mut Polygon<f64>, vref: VertexRef, coord: Coord<f64>) {
    poly.exterior_mut(|ext| {
        if vref.ring == 0 {
            set_linestring_coord(ext, vref.vertex, coord, true);
        }
    });
    if vref.ring > 0 {
        poly.interiors_mut(|rings| {
            if let Some(hole) = rings.get_mut(vref.ring - 1) {
                set_linestring_coord(hole, vref.vertex, coord, true);
            }
        });
    }
}

fn insert_vertex(geom: &mut Geometry<f64>, edge: VertexRef, ll: LonLat) -> Option<VertexRef> {
    let coord = Coord {
        x: ll.lon,
        y: ll.lat,
    };
    let insert_at = edge.vertex + 1;
    let new_ref = VertexRef {
        part: edge.part,
        ring: edge.ring,
        vertex: insert_at,
    };
    match geom {
        Geometry::LineString(ls) => {
            ls.0.insert(insert_at.min(ls.0.len()), coord);
            Some(new_ref)
        }
        Geometry::Polygon(poly) => {
            insert_polygon_coord(poly, edge.ring, insert_at, coord).then_some(new_ref)
        }
        Geometry::MultiLineString(mls) => {
            let ls = mls.0.get_mut(edge.part)?;
            ls.0.insert(insert_at.min(ls.0.len()), coord);
            Some(new_ref)
        }
        Geometry::MultiPolygon(mpoly) => {
            let poly = mpoly.0.get_mut(edge.part)?;
            insert_polygon_coord(poly, edge.ring, insert_at, coord).then_some(new_ref)
        }
        _ => None,
    }
}

fn insert_polygon_coord(
    poly: &mut Polygon<f64>,
    ring: usize,
    insert_at: usize,
    coord: Coord<f64>,
) -> bool {
    let mut ok = false;
    if ring == 0 {
        poly.exterior_mut(|ext| {
            let limit = ext.0.len().saturating_sub(1);
            ext.0.insert(insert_at.min(limit), coord);
            ensure_closed_ring(&mut ext.0);
            ok = true;
        });
    } else {
        poly.interiors_mut(|rings| {
            if let Some(hole) = rings.get_mut(ring - 1) {
                let limit = hole.0.len().saturating_sub(1);
                hole.0.insert(insert_at.min(limit), coord);
                ensure_closed_ring(&mut hole.0);
                ok = true;
            }
        });
    }
    ok
}

fn remove_vertex(geom: &mut Geometry<f64>, vref: VertexRef) -> bool {
    match geom {
        Geometry::LineString(ls) => remove_from_linestring(ls, vref.vertex, false),
        Geometry::Polygon(poly) => remove_from_polygon(poly, vref),
        Geometry::MultiLineString(mls) => mls
            .0
            .get_mut(vref.part)
            .is_some_and(|ls| remove_from_linestring(ls, vref.vertex, false)),
        Geometry::MultiPolygon(mpoly) => mpoly
            .0
            .get_mut(vref.part)
            .is_some_and(|poly| remove_from_polygon(poly, vref)),
        _ => false,
    }
}

fn remove_from_linestring(ls: &mut LineString<f64>, idx: usize, closed: bool) -> bool {
    if closed {
        let unique = if ls.0.len() >= 2 && ls.0.first() == ls.0.last() {
            ls.0.len() - 1
        } else {
            ls.0.len()
        };
        if unique <= 3 || idx >= unique {
            return false;
        }
        ls.0.remove(idx);
        if idx == 0 && !ls.0.is_empty() {
            let first = ls.0[0];
            if let Some(last) = ls.0.last_mut() {
                *last = first;
            }
        }
        ensure_closed_ring(&mut ls.0);
        true
    } else {
        if ls.0.len() <= 2 || idx >= ls.0.len() {
            return false;
        }
        ls.0.remove(idx);
        true
    }
}

fn remove_from_polygon(poly: &mut Polygon<f64>, vref: VertexRef) -> bool {
    let mut ok = false;
    if vref.ring == 0 {
        poly.exterior_mut(|ext| ok = remove_from_linestring(ext, vref.vertex, true));
    } else {
        poly.interiors_mut(|rings| {
            if let Some(hole) = rings.get_mut(vref.ring - 1) {
                ok = remove_from_linestring(hole, vref.vertex, true);
            }
        });
    }
    ok
}

fn ensure_closed_ring(coords: &mut Vec<Coord<f64>>) {
    if let (Some(&first), Some(&last)) = (coords.first(), coords.last())
        && first != last
    {
        coords.push(first);
    }
}

fn shift_coord(c: Coord<f64>, dlon: f64, dlat: f64) -> Coord<f64> {
    Coord {
        x: (c.x + dlon).clamp(-180.0, 180.0),
        y: (c.y + dlat).clamp(-85.051_128_78, 85.051_128_78),
    }
}

fn translate_linestring(ls: &LineString<f64>, dlon: f64, dlat: f64) -> LineString<f64> {
    LineString::new(ls.0.iter().map(|&c| shift_coord(c, dlon, dlat)).collect())
}

fn translate_polygon(poly: &Polygon<f64>, dlon: f64, dlat: f64) -> Polygon<f64> {
    Polygon::new(
        translate_linestring(poly.exterior(), dlon, dlat),
        poly.interiors()
            .iter()
            .map(|r| translate_linestring(r, dlon, dlat))
            .collect(),
    )
}

fn translate_geometry(geom: &Geometry<f64>, dlon: f64, dlat: f64) -> Geometry<f64> {
    match geom {
        Geometry::Point(p) => {
            let c = shift_coord(Coord { x: p.x(), y: p.y() }, dlon, dlat);
            Geometry::Point(Point::new(c.x, c.y))
        }
        Geometry::LineString(ls) => Geometry::LineString(translate_linestring(ls, dlon, dlat)),
        Geometry::Polygon(poly) => Geometry::Polygon(translate_polygon(poly, dlon, dlat)),
        Geometry::MultiPoint(mp) => Geometry::MultiPoint(MultiPoint::new(
            mp.0.iter()
                .map(|p| {
                    let c = shift_coord(Coord { x: p.x(), y: p.y() }, dlon, dlat);
                    Point::new(c.x, c.y)
                })
                .collect(),
        )),
        Geometry::MultiLineString(mls) => Geometry::MultiLineString(MultiLineString::new(
            mls.0
                .iter()
                .map(|ls| translate_linestring(ls, dlon, dlat))
                .collect(),
        )),
        Geometry::MultiPolygon(mpoly) => Geometry::MultiPolygon(MultiPolygon::new(
            mpoly
                .0
                .iter()
                .map(|poly| translate_polygon(poly, dlon, dlat))
                .collect(),
        )),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use geo_types::coord;
    use rm_core::{CategoryRule, LayerStyle, Symbology};
    use rm_crs::{LonLat, mercator};

    fn test_rect() -> Rect {
        Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 1000.0))
    }

    fn test_viewport(center: LonLat, zoom: f64) -> MapViewport {
        let mut viewport = MapViewport::default();
        viewport.camera.set_viewport_size(1000.0, 1000.0);
        viewport.camera.fly_to(center, zoom);
        viewport.camera.zoom = zoom;
        viewport
    }

    fn offset_px(ll: LonLat, zoom: f64, east_px: f64, south_px: f64) -> LonLat {
        let world_px = mercator::world_size_px(zoom, 256.0);
        let (u, v) = mercator::lonlat_to_unit(ll);
        mercator::unit_to_lonlat(u + east_px / world_px, v + south_px / world_px)
    }

    fn square_poly(x0: f64, y0: f64, size: f64) -> Geometry<f64> {
        Geometry::Polygon(Polygon::new(
            LineString::from(vec![
                coord! { x: x0, y: y0 },
                coord! { x: x0 + size, y: y0 },
                coord! { x: x0 + size, y: y0 - size },
                coord! { x: x0, y: y0 - size },
                coord! { x: x0, y: y0 },
            ]),
            vec![],
        ))
    }

    fn add_test_layer(
        workspace: &mut WorkspaceState,
        mut layer: VectorLayer,
        features: Vec<Feature>,
    ) {
        let mut history = CommandHistory::default();
        layer.features = features;
        let node_id = NodeId::new();
        let index = workspace.root_children.len();
        history.execute(
            WorkspaceCommand::CreateLayer {
                node_id,
                parent: None,
                index,
                layer,
            },
            workspace,
        );
    }

    fn build_snap_workspace() -> WorkspaceState {
        let mut workspace = WorkspaceState::default();

        let mut visible_layer =
            VectorLayer::new_empty("Polígonos Visíveis", LayerStyle::preset_for_index(0));
        visible_layer.symbology = Symbology::Categorized {
            field: "cat".to_owned(),
            categories: vec![CategoryRule {
                value: "Oculta".to_owned(),
                label: "Oculta".to_owned(),
                style: visible_layer.style,
                visible: false,
            }],
            default_style: visible_layer.style,
        };

        let mut visible_poly = Feature::new("Talhão A", square_poly(-47.900, -15.800, 0.005));
        visible_poly
            .attributes
            .insert("cat".to_owned(), AttrValue::Text("Visível".to_owned()));

        let mut hidden_cat_poly =
            Feature::new("Talhão Oculto", square_poly(-47.860, -15.800, 0.005));
        hidden_cat_poly
            .attributes
            .insert("cat".to_owned(), AttrValue::Text("Oculta".to_owned()));

        let pt_feat = Feature::new(
            "Ponto Ignorado",
            Geometry::Point(Point::new(-47.840, -15.800)),
        );
        let line_feat = Feature::new(
            "Linha Ignorada",
            Geometry::LineString(LineString::from(vec![
                coord! { x: -47.820, y: -15.800 },
                coord! { x: -47.815, y: -15.800 },
            ])),
        );
        add_test_layer(
            &mut workspace,
            visible_layer,
            vec![visible_poly, hidden_cat_poly, pt_feat, line_feat],
        );

        let mut hidden_layer =
            VectorLayer::new_empty("Camada Oculta", LayerStyle::preset_for_index(1));
        hidden_layer.visible = false;
        add_test_layer(
            &mut workspace,
            hidden_layer,
            vec![Feature::new(
                "Polígono Oculto",
                square_poly(-47.880, -15.800, 0.005),
            )],
        );

        workspace
    }

    #[test]
    fn regua_clique_direito_encerra_esclimpa_novo_clique() {
        let mut tools = ToolsState {
            ruler_mode: RulerMode::Line,
            ..Default::default()
        };
        let mut viewport = MapViewport::default();
        viewport.camera.zoom = 15.0;
        let mut workspace = WorkspaceState::default();
        let mut spatial_cache = SpatialIndexCache::default();

        // Primeiro clique esquerdo inicia a medição.
        let out = MapOutput {
            map_rect: test_rect(),
            clicked_lonlat: Some(LonLat::new(-46.0, -23.0)),
            ..Default::default()
        };
        tools.handle_ruler_input(
            &out,
            &viewport,
            false,
            false,
            &workspace,
            &mut spatial_cache,
        );
        assert_eq!(tools.ruler_points.len(), 1);
        assert!(tools.ruler_plotting);

        // Segundo clique esquerdo adiciona ponto.
        let out = MapOutput {
            map_rect: test_rect(),
            clicked_lonlat: Some(LonLat::new(-46.1, -23.1)),
            ..Default::default()
        };
        tools.handle_ruler_input(
            &out,
            &viewport,
            false,
            false,
            &workspace,
            &mut spatial_cache,
        );
        assert_eq!(tools.ruler_points.len(), 2);
        assert!(tools.ruler_plotting);

        // Clique direito encerra a plotagem mantendo os pontos.
        let out = MapOutput {
            map_rect: test_rect(),
            secondary_clicked_at: Some(LonLat::new(-46.2, -23.2)),
            ..Default::default()
        };
        tools.handle_ruler_input(
            &out,
            &viewport,
            false,
            false,
            &workspace,
            &mut spatial_cache,
        );
        assert!(!tools.ruler_plotting);
        assert_eq!(tools.ruler_points.len(), 2);

        // Novo clique esquerdo inicia uma nova medição (limpa os pontos anteriores).
        let out = MapOutput {
            map_rect: test_rect(),
            clicked_lonlat: Some(LonLat::new(-47.0, -24.0)),
            ..Default::default()
        };
        tools.handle_ruler_input(
            &out,
            &viewport,
            false,
            false,
            &workspace,
            &mut spatial_cache,
        );
        assert!(tools.ruler_plotting);
        assert_eq!(tools.ruler_points.len(), 1);
        assert_eq!(tools.ruler_points[0], LonLat::new(-47.0, -24.0));

        // ESC enquanto está plotando: encerra a plotagem mantendo o ponto.
        let mut active_tool = ActiveTool::Ruler;
        let places = PlacesPanelState::default();
        tools.handle_escape(&mut active_tool, &mut workspace, &places);
        assert!(!tools.ruler_plotting);
        assert_eq!(tools.ruler_points.len(), 1);

        // Segunda ESC (não está plotando e há pontos): limpa a medição.
        tools.handle_escape(&mut active_tool, &mut workspace, &places);
        assert_eq!(tools.ruler_points, [] as [rm_crs::LonLat; 0]);
        assert!(!tools.ruler_plotting);

        // ESC sem medição: muda para Navegar.
        tools.handle_escape(&mut active_tool, &mut workspace, &places);
        assert_eq!(active_tool, ActiveTool::Navigate);
    }

    #[test]
    fn regua_esc_encerra_plotagem_mantendo_pontos() {
        let mut tools = ToolsState {
            ruler_mode: RulerMode::Polygon,
            ..Default::default()
        };
        let mut viewport = MapViewport::default();
        viewport.camera.zoom = 15.0;
        let mut workspace = WorkspaceState::default();
        let mut spatial_cache = SpatialIndexCache::default();

        let out = MapOutput {
            map_rect: test_rect(),
            clicked_lonlat: Some(LonLat::new(-46.0, -23.0)),
            ..Default::default()
        };
        tools.handle_ruler_input(
            &out,
            &viewport,
            false,
            false,
            &workspace,
            &mut spatial_cache,
        );
        let out = MapOutput {
            map_rect: test_rect(),
            clicked_lonlat: Some(LonLat::new(-46.1, -23.1)),
            ..Default::default()
        };
        tools.handle_ruler_input(
            &out,
            &viewport,
            false,
            false,
            &workspace,
            &mut spatial_cache,
        );
        let out = MapOutput {
            map_rect: test_rect(),
            clicked_lonlat: Some(LonLat::new(-46.1, -23.0)),
            ..Default::default()
        };
        tools.handle_ruler_input(
            &out,
            &viewport,
            false,
            false,
            &workspace,
            &mut spatial_cache,
        );
        assert_eq!(tools.ruler_points.len(), 3);
        assert!(tools.ruler_plotting);

        // ESC encerra a plotagem mantendo os pontos.
        let mut active_tool = ActiveTool::Ruler;
        let places = PlacesPanelState::default();
        tools.handle_escape(&mut active_tool, &mut workspace, &places);
        assert!(!tools.ruler_plotting);
        assert_eq!(tools.ruler_points.len(), 3);

        // Segunda ESC limpa.
        tools.handle_escape(&mut active_tool, &mut workspace, &places);
        assert_eq!(tools.ruler_points, [] as [rm_crs::LonLat; 0]);
        assert!(!tools.ruler_plotting);
    }

    fn click_ruler_at(
        tools: &mut ToolsState,
        pt: LonLat,
        viewport: &MapViewport,
        workspace: &WorkspaceState,
        spatial_cache: &mut SpatialIndexCache,
    ) {
        tools.handle_ruler_input(
            &MapOutput {
                map_rect: test_rect(),
                hover_lonlat: Some(pt),
                clicked_lonlat: Some(pt),
                ..Default::default()
            },
            viewport,
            false,
            false,
            workspace,
            spatial_cache,
        );
    }

    #[test]
    fn regua_snap_linha_e_poligono() {
        let workspace = build_snap_workspace();
        let mut spatial_cache = SpatialIndexCache::default();
        let zoom = 14.0;
        let v0 = LonLat::new(-47.900, -15.800);
        let v1 = LonLat::new(-47.900 + 0.005, -15.800);
        let v2 = LonLat::new(-47.900 + 0.005, -15.800 - 0.005);
        let viewport = test_viewport(v0, zoom);

        let near_v0 = offset_px(v0, zoom, 6.0, -4.0);
        let near_v1 = offset_px(v1, zoom, -5.0, 5.0);
        let near_v2 = offset_px(v2, zoom, 4.0, 6.0);

        // Modo Linha: hover acusa snap antes mesmo do primeiro clique e clique grava v0/v1 exatos.
        let mut tools = ToolsState {
            ruler_mode: RulerMode::Line,
            ..Default::default()
        };
        tools.handle_ruler_input(
            &MapOutput {
                map_rect: test_rect(),
                hover_lonlat: Some(near_v0),
                ..Default::default()
            },
            &viewport,
            false,
            false,
            &workspace,
            &mut spatial_cache,
        );
        assert_eq!(tools.ruler_snap_vertex, Some(v0));

        click_ruler_at(
            &mut tools,
            near_v0,
            &viewport,
            &workspace,
            &mut spatial_cache,
        );
        click_ruler_at(
            &mut tools,
            near_v1,
            &viewport,
            &workspace,
            &mut spatial_cache,
        );
        assert_eq!(tools.ruler_points, vec![v0, v1]);

        // Modo Polígono: grava os vértices exatos capturados dentro de 14 px.
        tools.ruler_mode = RulerMode::Polygon;
        tools.clear_ruler();
        assert_eq!(tools.ruler_snap_vertex, None);
        for pt in [near_v0, near_v1, near_v2] {
            click_ruler_at(&mut tools, pt, &viewport, &workspace, &mut spatial_cache);
        }
        assert_eq!(tools.ruler_points, vec![v0, v1, v2]);
    }

    #[test]
    fn regua_snap_circulo_centro_preview_e_raio() {
        let workspace = build_snap_workspace();
        let mut spatial_cache = SpatialIndexCache::default();
        let zoom = 14.0;
        let v0 = LonLat::new(-47.900, -15.800);
        let v1 = LonLat::new(-47.900 + 0.005, -15.800);
        let viewport = test_viewport(v0, zoom);

        let near_v0 = offset_px(v0, zoom, 6.0, -4.0);
        let near_v1 = offset_px(v1, zoom, -5.0, 5.0);

        let mut tools = ToolsState {
            ruler_mode: RulerMode::Circle,
            ..Default::default()
        };
        click_ruler_at(
            &mut tools,
            near_v0,
            &viewport,
            &workspace,
            &mut spatial_cache,
        );
        assert_eq!(tools.ruler_circle_center, Some(v0));

        let expected_radius = geodesic_distance_and_azimuth(v0, v1).0;
        tools.handle_ruler_input(
            &MapOutput {
                map_rect: test_rect(),
                hover_lonlat: Some(near_v1),
                ..Default::default()
            },
            &viewport,
            false,
            false,
            &workspace,
            &mut spatial_cache,
        );
        assert!((tools.ruler_circle_radius_m - expected_radius).abs() < 1e-9);
        assert_eq!(tools.ruler_snap_vertex, Some(v1));

        click_ruler_at(
            &mut tools,
            near_v1,
            &viewport,
            &workspace,
            &mut spatial_cache,
        );
        assert!((tools.ruler_circle_radius_m - expected_radius).abs() < 1e-9);
        assert!(!tools.ruler_plotting);
    }

    struct RulerTestEnv {
        ctx: egui::Context,
        tools: ToolsState,
        active_tool: ActiveTool,
        workspace: WorkspaceState,
        history: CommandHistory,
        places: PlacesPanelState,
        spatial_cache: SpatialIndexCache,
        viewport: MapViewport,
    }

    impl RulerTestEnv {
        fn step(&mut self, events: Vec<egui::Event>, hover: LonLat, click: Option<LonLat>) {
            let output = MapOutput {
                map_rect: test_rect(),
                hover_lonlat: Some(hover),
                clicked_lonlat: click,
                ..Default::default()
            };
            let mut out = self.ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(test_rect()),
                    events,
                    ..Default::default()
                },
                |_ui| {
                    self.tools.handle_input(
                        &self.ctx,
                        &mut self.active_tool,
                        &output,
                        &self.viewport,
                        &mut self.workspace,
                        &mut self.history,
                        &mut self.places,
                        &mut self.spatial_cache,
                    );
                },
            );
            out.textures_delta.clear();
        }
    }

    #[test]
    fn regua_snap_suprimido_com_alt_e_limpo_ao_trocar_ferramenta() {
        let zoom = 14.0;
        let v0 = LonLat::new(-47.900, -15.800);
        let near_v0 = offset_px(v0, zoom, 6.0, 0.0);
        let mut env = RulerTestEnv {
            ctx: egui::Context::default(),
            tools: ToolsState::default(),
            active_tool: ActiveTool::Ruler,
            workspace: build_snap_workspace(),
            history: CommandHistory::default(),
            places: PlacesPanelState::default(),
            spatial_cache: SpatialIndexCache::default(),
            viewport: test_viewport(v0, zoom),
        };

        // Com Alt pressionado via handle_input: snap é suprimido e grava coordenada crua.
        env.step(
            vec![egui::Event::ModifiersChanged(egui::Modifiers::ALT)],
            near_v0,
            Some(near_v0),
        );
        assert_eq!(env.tools.ruler_snap_vertex, None);
        assert_eq!(env.tools.ruler_points, vec![near_v0]);

        // Sem Alt: snap é ativado novamente no hover.
        env.step(
            vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)],
            near_v0,
            None,
        );
        assert_eq!(env.tools.ruler_snap_vertex, Some(v0));

        // Trocar de ferramenta limpa ruler_snap_vertex em handle_input e em cancel_active.
        env.active_tool = ActiveTool::Navigate;
        env.step(Vec::new(), near_v0, None);
        assert_eq!(env.tools.ruler_snap_vertex, None);

        env.tools.ruler_snap_vertex = Some(v0);
        env.tools.cancel_active(&mut env.workspace, &env.places);
        assert_eq!(env.tools.ruler_snap_vertex, None);
    }

    #[test]
    fn regua_snap_ignora_camada_oculta_simbologia_oculta_ponto_linha_e_fora_do_raio() {
        let workspace = build_snap_workspace();
        let mut spatial_cache = SpatialIndexCache::default();
        let zoom = 14.0;
        let v0 = LonLat::new(-47.900, -15.800);
        let viewport = test_viewport(v0, zoom);

        let candidates = [
            // Camada oculta
            offset_px(LonLat::new(-47.880, -15.800), zoom, 4.0, 0.0),
            // Categoria de simbologia com visible: false
            offset_px(LonLat::new(-47.860, -15.800), zoom, 4.0, 0.0),
            // Geometria Point
            offset_px(LonLat::new(-47.840, -15.800), zoom, 4.0, 0.0),
            // Geometria LineString
            offset_px(LonLat::new(-47.820, -15.800), zoom, 4.0, 0.0),
            // Polígono visível, porém fora do raio de 14 px
            offset_px(v0, zoom, 18.0, 0.0),
        ];

        for pt in candidates {
            let mut tools = ToolsState::default();
            tools.handle_ruler_input(
                &MapOutput {
                    map_rect: test_rect(),
                    hover_lonlat: Some(pt),
                    clicked_lonlat: Some(pt),
                    ..Default::default()
                },
                &viewport,
                false,
                false,
                &workspace,
                &mut spatial_cache,
            );
            assert_eq!(tools.ruler_snap_vertex, None);
            assert_eq!(tools.ruler_points, vec![pt]);
        }
    }

    #[test]
    fn regua_overlay_desenha_marcador_de_snap_antes_do_primeiro_clique() {
        let workspace = build_snap_workspace();
        let mut spatial_cache = SpatialIndexCache::default();
        let places = PlacesPanelState::default();
        let zoom = 14.0;
        let v0 = LonLat::new(-47.900, -15.800);
        let near_v0 = offset_px(v0, zoom, 6.0, 0.0);
        let viewport = test_viewport(v0, zoom);

        let mut tools = ToolsState::default();
        tools.handle_ruler_input(
            &MapOutput {
                map_rect: test_rect(),
                hover_lonlat: Some(near_v0),
                ..Default::default()
            },
            &viewport,
            false,
            false,
            &workspace,
            &mut spatial_cache,
        );
        assert_eq!(tools.ruler_points, [] as [LonLat; 0]);
        assert_eq!(tools.ruler_snap_vertex, Some(v0));

        let ctx = egui::Context::default();
        let palette = Palette::new(crate::theme::ThemeMode::Dark, crate::theme::Accent::Blue);
        let rect = test_rect();
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(rect),
                ..Default::default()
            },
            |ui| {
                let painter = ui.painter_at(rect);
                tools.draw_overlays(
                    &painter,
                    &viewport,
                    rect,
                    &palette,
                    ActiveTool::Ruler,
                    Some(near_v0),
                    &workspace,
                    &places,
                );
            },
        );
        out.textures_delta.clear();

        let expected_pos = viewport.lonlat_to_screen(v0, rect);
        let snap_circles = out
            .shapes
            .iter()
            .filter(|clipped| matches!(&clipped.shape, egui::epaint::Shape::Circle(c) if c.center.distance(expected_pos) < 0.5))
            .count();
        assert!(
            snap_circles >= 3,
            "esperava indicador visual com 3 círculos sobre o vértice aderido, encontrou {snap_circles}"
        );
    }

    #[test]
    fn salvar_com_pasta_selecionada_cria_nova_camada_na_pasta_e_mantem_selecao() {
        let mut workspace = WorkspaceState::default();
        let mut history = CommandHistory::default();
        let mut places = PlacesPanelState::default();

        let folder_id = NodeId::new();
        assert!(history.execute(
            WorkspaceCommand::CreateFolder {
                node_id: folder_id,
                parent: None,
                index: 0,
                name: "Minha Fazenda".to_owned(),
            },
            &mut workspace,
        ));
        if let Some(rm_core::TreeNode {
            kind: TreeNodeKind::Folder(folder),
            ..
        }) = workspace.nodes.get_mut(&folder_id)
        {
            folder.expanded = false;
        }
        places.selected_node = Some(folder_id);

        let p0 = LonLat::new(-47.90, -15.80);
        let p1 = LonLat::new(-47.89, -15.80);
        let p2 = LonLat::new(-47.89, -15.81);
        let mut tools = ToolsState {
            ruler_mode: RulerMode::Line,
            ruler_points: vec![p0, p1],
            ..Default::default()
        };
        tools.save_ruler_to_places(
            AlqueireKind::Paulista,
            &mut workspace,
            &mut history,
            &mut places,
        );

        tools.ruler_mode = RulerMode::Polygon;
        tools.ruler_points = vec![p0, p1, p2];
        tools.save_ruler_to_places(
            AlqueireKind::Paulista,
            &mut workspace,
            &mut history,
            &mut places,
        );

        tools.ruler_mode = RulerMode::Circle;
        tools.ruler_circle_center = Some(p0);
        tools.ruler_circle_radius_m = 500.0;
        tools.save_ruler_to_places(
            AlqueireKind::Paulista,
            &mut workspace,
            &mut history,
            &mut places,
        );

        tools.draft_points = vec![p0, p1, p2];
        tools.commit_poly_draft(true, &mut workspace, &mut history, &mut places);
        tools.draft_points = vec![p0, p2];
        tools.commit_poly_draft(false, &mut workspace, &mut history, &mut places);

        commit_new_feature(
            create_circle_feature(p0, 250.0, 6),
            &mut workspace,
            &mut history,
            &mut places,
        );
        commit_new_feature(
            create_point_feature(p1, 7),
            &mut workspace,
            &mut history,
            &mut places,
        );

        assert_eq!(places.selected_node, Some(folder_id));
        assert_eq!(workspace.root_children, vec![folder_id]);
        let children = workspace.children_of(Some(folder_id)).to_vec();
        assert_eq!(children.len(), 7);
        match &workspace.nodes[&folder_id].kind {
            TreeNodeKind::Folder(folder) => assert!(folder.expanded),
            TreeNodeKind::Layer(_) => panic!("esperava pasta"),
        }

        let expected_names = [
            "Medição Linha 1",
            "Medição Área 2",
            "Medição Círculo 3",
            "Polígono 4",
            "Caminho 5",
            "Círculo 6",
            "Marcador 7",
        ];
        for (child_id, expected_name) in children.iter().zip(expected_names.iter()) {
            let lid = workspace.nodes[child_id].kind.as_layer().expect("camada");
            let layer = &workspace.layers[&lid];
            assert_eq!(layer.name, *expected_name);
            assert_eq!(layer.features.len(), 1);
            assert_eq!(layer.features[0].name, *expected_name);
        }

        assert!(history.undo(&mut workspace));
        assert_eq!(workspace.children_of(Some(folder_id)).len(), 6);
        assert!(history.redo(&mut workspace));
        assert_eq!(workspace.children_of(Some(folder_id)).len(), 7);
    }

    #[test]
    fn salvar_com_camada_selecionada_agrupa_em_nova_pasta_e_inicia_renomeacao() {
        let mut workspace = WorkspaceState::default();
        let mut history = CommandHistory::default();
        let mut places = PlacesPanelState::default();

        let l1_node = NodeId::new();
        let l1 = VectorLayer::new_empty("Camada Base", LayerStyle::preset_for_index(0));
        assert!(history.execute(
            WorkspaceCommand::CreateLayer {
                node_id: l1_node,
                parent: None,
                index: 0,
                layer: l1,
            },
            &mut workspace,
        ));
        places.selected_node = Some(l1_node);

        let tools = ToolsState {
            ruler_mode: RulerMode::Polygon,
            ruler_points: vec![
                LonLat::new(-47.90, -15.80),
                LonLat::new(-47.89, -15.80),
                LonLat::new(-47.89, -15.81),
            ],
            ..Default::default()
        };
        tools.save_ruler_to_places(
            AlqueireKind::Paulista,
            &mut workspace,
            &mut history,
            &mut places,
        );

        assert_eq!(workspace.root_children.len(), 1);
        let folder_id = workspace.root_children[0];
        assert_ne!(folder_id, l1_node);
        assert_eq!(places.selected_node, Some(folder_id));
        assert_eq!(places.renaming_node, Some(folder_id));
        assert_eq!(places.rename_buffer, strings::PLACES_DEFAULT_FOLDER);

        match &workspace.nodes[&folder_id].kind {
            TreeNodeKind::Folder(folder) => {
                assert!(folder.expanded);
                assert_eq!(folder.name, strings::PLACES_DEFAULT_FOLDER);
                assert_eq!(folder.children.len(), 2);
                assert_eq!(folder.children[0], l1_node);
                let new_lid = workspace.nodes[&folder.children[1]]
                    .kind
                    .as_layer()
                    .expect("nova camada");
                let new_layer = &workspace.layers[&new_lid];
                assert_eq!(new_layer.name, "Medição Área 1");
                assert_eq!(new_layer.features.len(), 1);
                assert_eq!(
                    places.selected_features,
                    vec![(new_lid, new_layer.features[0].id)]
                );
            }
            TreeNodeKind::Layer(_) => panic!("esperava pasta agrupadora"),
        }

        assert!(history.undo(&mut workspace));
        assert_eq!(workspace.root_children, vec![l1_node]);
        assert_eq!(workspace.nodes[&l1_node].parent, None);
        assert_eq!(workspace.layers.len(), 1);

        assert!(history.redo(&mut workspace));
        assert_eq!(workspace.root_children, vec![folder_id]);
        assert_eq!(workspace.children_of(Some(folder_id)).len(), 2);
    }

    #[test]
    fn salvar_com_camada_aninhada_selecionada_agrupa_na_pasta_pai() {
        let mut ws2 = WorkspaceState::default();
        let mut hist2 = CommandHistory::default();
        let mut places2 = PlacesPanelState::default();
        let parent_folder = NodeId::new();
        assert!(hist2.execute(
            WorkspaceCommand::CreateFolder {
                node_id: parent_folder,
                parent: None,
                index: 0,
                name: "Pasta Pai".to_owned(),
            },
            &mut ws2,
        ));
        let l2_node = NodeId::new();
        let l2 = VectorLayer::new_empty("Camada Filha", LayerStyle::preset_for_index(0));
        assert!(hist2.execute(
            WorkspaceCommand::CreateLayer {
                node_id: l2_node,
                parent: Some(parent_folder),
                index: 0,
                layer: l2,
            },
            &mut ws2,
        ));
        places2.selected_node = Some(l2_node);

        let mut tools2 = ToolsState {
            draft_points: vec![
                LonLat::new(-47.90, -15.80),
                LonLat::new(-47.89, -15.80),
                LonLat::new(-47.89, -15.81),
            ],
            ..Default::default()
        };
        tools2.commit_poly_draft(true, &mut ws2, &mut hist2, &mut places2);

        let parent_children = ws2.children_of(Some(parent_folder)).to_vec();
        assert_eq!(parent_children.len(), 1);
        let sub_folder_id = parent_children[0];
        let sub_children = ws2.children_of(Some(sub_folder_id)).to_vec();
        assert_eq!(sub_children.len(), 2);
        assert_eq!(sub_children[0], l2_node);

        assert!(hist2.undo(&mut ws2));
        assert_eq!(ws2.children_of(Some(parent_folder)), &[l2_node]);
        assert!(hist2.redo(&mut ws2));
        assert_eq!(ws2.children_of(Some(parent_folder)), &[sub_folder_id]);
    }

    #[test]
    fn salvar_sem_selecao_cria_nova_camada_na_raiz() {
        let mut workspace = WorkspaceState::default();
        let mut history = CommandHistory::default();
        let mut places = PlacesPanelState::default();

        let mut tools = ToolsState {
            draft_points: vec![
                LonLat::new(-47.90, -15.80),
                LonLat::new(-47.89, -15.80),
                LonLat::new(-47.89, -15.81),
            ],
            ..Default::default()
        };
        tools.commit_poly_draft(true, &mut workspace, &mut history, &mut places);

        assert_eq!(workspace.root_children.len(), 1);
        let new_node_id = workspace.root_children[0];
        assert_eq!(places.selected_node, Some(new_node_id));
        let lid = workspace.nodes[&new_node_id]
            .kind
            .as_layer()
            .expect("camada na raiz");
        assert_eq!(workspace.layers[&lid].name, "Polígono 1");
        assert_eq!(workspace.layers[&lid].features.len(), 1);

        assert!(history.undo(&mut workspace));
        assert_eq!(workspace.root_children, [] as [NodeId; 0]);
        assert!(workspace.layers.is_empty());
    }

    #[test]
    fn placemark_attributes_e_arredondamento_altitude() {
        assert_eq!(round_altitude_m(760.44), Some(760.4));
        assert_eq!(round_altitude_m(-12.36), Some(-12.4));
        assert_eq!(round_altitude_m(-0.02), Some(0.0));
        assert_eq!(round_altitude_m(f64::NAN), None);
        assert_eq!(round_altitude_m(f64::INFINITY), None);

        let ll = LonLat::new(-46.633_308, -23.550_520);
        let mut pt = Feature::new("Ponto Teste", Geometry::Point(Point::new(ll.lon, ll.lat)));
        populate_placemark_attributes(&mut pt, ll, Some(760.44));
        assert_eq!(
            pt.attributes.get(ATTR_LATITUDE),
            Some(&AttrValue::Float(ll.lat))
        );
        assert_eq!(
            pt.attributes.get(ATTR_LONGITUDE),
            Some(&AttrValue::Float(ll.lon))
        );
        assert_eq!(
            pt.attributes.get(ATTR_UTM),
            Some(&AttrValue::Text(rm_crs::format_lonlat(
                ll,
                rm_crs::CoordFormat::Utm
            )))
        );
        assert_eq!(
            pt.attributes.get(ATTR_ALTITUDE_M),
            Some(&AttrValue::Float(760.4))
        );

        let mut pt_null =
            Feature::new("Ponto Sem Alt", Geometry::Point(Point::new(ll.lon, ll.lat)));
        populate_placemark_attributes(&mut pt_null, ll, None);
        assert_eq!(
            pt_null.attributes.get(ATTR_ALTITUDE_M),
            Some(&AttrValue::Null)
        );

        let moved_ll = LonLat::new(-46.64, -23.56);
        pt.geometry = Geometry::Point(Point::new(moved_ll.lon, moved_ll.lat));
        assert_eq!(
            sync_placemark_attributes_if_point(&mut pt, None),
            Some(moved_ll)
        );
        assert_eq!(
            pt.attributes.get(ATTR_LATITUDE),
            Some(&AttrValue::Float(moved_ll.lat))
        );
        assert_eq!(
            pt.attributes.get(ATTR_LONGITUDE),
            Some(&AttrValue::Float(moved_ll.lon))
        );
        assert_eq!(pt.attributes.get(ATTR_ALTITUDE_M), Some(&AttrValue::Null));

        let mut line = Feature::new(
            "Linha",
            Geometry::LineString(LineString::from(vec![
                Coord { x: 0.0, y: 0.0 },
                Coord { x: 1.0, y: 1.0 },
            ])),
        );
        assert_eq!(
            sync_placemark_attributes_if_point(&mut line, Some(100.0)),
            None
        );
        assert!(line.attributes.is_empty());
    }
}
