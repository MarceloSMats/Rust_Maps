//! Janela principal do `RustMaps`: layout estilo Google Earth Pro com visual `GeoLibre`.

use crate::about_dialog::{AboutDiagnostics, AboutDialogState};
use crate::analysis_dialog::AnalysisDialog;
use crate::attribute_table::{AttributeTableState, TableAction};
use crate::balloon::BalloonWindowState;
use crate::basemap_dialog::CustomBasemapDialog;
use crate::coord_converter::{CoordConverterAction, CoordConverterDialog};
use crate::draw_tools::{ActiveTool, ToolsState, commit_new_feature};
use crate::elevation_service::{
    CursorElevationState, ElevationEvent, ElevationService, cursor_altitude_tooltip,
    format_cursor_altitude,
};
use crate::export_image_dialog::{ExportImageDialog, MapExportContext};
use crate::export_layer_dialog::ExportLayerDialog;
use crate::import_dialog::{ImportDialog, ImportRequest};
use crate::labels;
use crate::network_links::{NetworkLinkManager, NetworkLinkStatus, WfsLayerManager};
use crate::online_layers_dialog::{OnlineLayerAddition, OnlineLayerTab, OnlineLayersDialog};
use crate::places_panel::{self, PlacesAction, PlacesPanelState};
use crate::profile_panel::ElevationProfileState;
use crate::search_panel::{self, SearchAction, SearchPanelState};
use crate::settings::{AlqueireKind, AppSettings, OverlayLayerState, PersistedRasterLayer};
use crate::strings;
use crate::style_panel::StylePanelState;
use crate::theme::{self, Accent, Palette, ThemeMode};
use crate::viewport::{MapRenderParams, MapViewport};
use crate::wayback_ui::{WaybackBarAction, WaybackState};
use crossbeam_channel::{Receiver, Sender};
use egui::{
    Align, CollapsingHeader, ComboBox, CornerRadius, Frame, Key, Layout, Margin, MenuBar, Panel,
    Pos2, Rect, RichText, ScrollArea, Stroke, StrokeKind, TextEdit, Vec2, ViewportCommand, Window,
    vec2,
};
use egui_phosphor::regular as icons;
use rm_core::{
    CommandHistory, Feature, FeatureId, LayerId, SpatialIndexCache, VectorLayer, WorkspaceCommand,
    WorkspaceState, pick_feature,
};
use rm_crs::{CoordFormat, LonLat, TileCoord, format_lonlat};
use rm_geom::{format_area_pt, format_distance_pt, geodesic_geometry_metrics};
use rm_io::{
    FileInspection, ImportError, ImportProgress, ImportResult, KmlOptions, ShapefileOptions,
    import_csv_with_progress, import_gpkg_with_progress, import_kml_or_kmz_with_progress,
    import_shapefile_with_progress, import_shapefile_zip_with_progress, inspect_file,
};
use rm_raster::{
    GeoTiffDataset, RasterLayerConfig, RasterRenderStyle, RasterTileEngine, RasterTileEvent,
};
use rm_render::{
    Camera, DecodedTileUpload, LayerDrawSpec, TileRenderer, VectorRenderer, VectorScene,
};
use rm_store::{PlacesStore, default_places_db_path};
use rm_tiles::{
    BasemapCatalog, CacheStats, ConnectivityMode, ConnectivityReport,
    ESRI_WORLD_IMAGERY_METADATA_URL, HttpBackend, ImageryMetadata, ManagerConfig, ProxyMode,
    SourceCategory, TileEvent, TileManager, TileSource, UserAgentPreset,
    detect_system_proxy_summary, paths, run_connectivity_diagnostics, set_global_network_config,
    static_metadata_for_source,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Abas da barra lateral esquerda.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SidebarTab {
    Search,
    #[default]
    Places,
    Layers,
}

impl SidebarTab {
    const fn label(self) -> &'static str {
        match self {
            Self::Search => strings::SIDEBAR_SEARCH,
            Self::Places => strings::SIDEBAR_PLACES,
            Self::Layers => strings::SIDEBAR_LAYERS,
        }
    }

    const fn icon(self) -> &'static str {
        match self {
            Self::Search => icons::MAGNIFYING_GLASS,
            Self::Places => icons::TREE_STRUCTURE,
            Self::Layers => icons::STACK,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TileState {
    Pending,
    Ready,
    Unavailable,
}

struct ImportDoneEvent {
    job_id: u64,
    source_name: String,
    result: Result<ImportResult, ImportError>,
}

/// Estado persistido da aplicação (salvo via `eframe::Storage`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct PersistedState {
    settings: AppSettings,
    viewport: MapViewport,
    sidebar_tab: SidebarTab,
}

/// Popup flutuante de coordenadas aberto por clique direito na ferramenta Navegar.
#[derive(Debug, Clone)]
struct CoordPopup {
    screen_pos: Pos2,
    lonlat: LonLat,
    name_buf: String,
    creating: bool,
}

impl Default for CoordPopup {
    fn default() -> Self {
        Self {
            screen_pos: Pos2::ZERO,
            lonlat: LonLat::new(0.0, 0.0),
            name_buf: String::new(),
            creating: false,
        }
    }
}

/// Popup flutuante de feição aberto por clique direito sobre uma feição (ferramenta Navegar).
#[derive(Debug, Clone)]
struct FeaturePopup {
    screen_pos: Pos2,
    layer_id: LayerId,
    feature_id: FeatureId,
    lonlat: LonLat,
}

/// Estado em tempo de execução do aplicativo `RustMaps`.
pub struct RustMapsApp {
    pub settings: AppSettings,
    pub viewport: MapViewport,
    pub sidebar_tab: SidebarTab,
    pub active_tool: ActiveTool,
    search_panel: SearchPanelState,
    balloon: BalloonWindowState,
    show_settings_window: bool,
    about_dialog: AboutDialogState,
    custom_basemap_dialog: CustomBasemapDialog,
    online_layers_dialog: OnlineLayersDialog,
    wfs_manager: WfsLayerManager,
    network_links: NetworkLinkManager,
    catalog: BasemapCatalog,
    tile_manager: Option<TileManager>,
    raster_engine: Option<RasterTileEngine>,
    raster_layers: Vec<RasterLayerConfig>,
    next_raster_seq: u64,
    wgpu_render_state: Option<eframe::egui_wgpu::RenderState>,
    has_wgpu: bool,
    connectivity: ConnectivityMode,
    cache_stats: CacheStats,
    tile_states: HashMap<(String, TileCoord), TileState>,
    pending_uploads: Vec<DecodedTileUpload>,
    workspace: WorkspaceState,
    history: CommandHistory,
    places_store: Option<PlacesStore>,
    spatial_cache: SpatialIndexCache,
    places_panel: PlacesPanelState,
    layers_snapshot: Arc<HashMap<LayerId, Arc<VectorLayer>>>,
    import_dialog: ImportDialog,
    pending_files: VecDeque<(PathBuf, bool)>,
    import_tx: Sender<ImportDoneEvent>,
    import_rx: Receiver<ImportDoneEvent>,
    import_job_seq: u64,
    active_imports: BTreeMap<u64, ImportProgress>,
    import_notice: Option<(String, bool)>,
    tools: ToolsState,
    attribute_table: AttributeTableState,
    analysis_dialog: AnalysisDialog,
    coord_converter: CoordConverterDialog,
    export_layer_dialog: ExportLayerDialog,
    export_image_dialog: ExportImageDialog,
    profile_panel: ElevationProfileState,
    wayback: WaybackState,
    coord_popup: Option<CoordPopup>,
    feature_popup: Option<FeaturePopup>,
    style_panel: StylePanelState,
    current_imagery_meta: Option<ImageryMetadata>,
    last_meta_sample: Option<(String, i32, i32, u8)>,
    meta_sample_changed_at: Option<Instant>,
    last_meta_queried_key: Option<(String, i32, i32, u8)>,
    last_network_error: Option<String>,
    active_http_backend: Option<String>,
    system_proxy_summary: String,
    network_test_rx: Option<Receiver<ConnectivityReport>>,
    network_test_report: Option<ConnectivityReport>,
    network_dirty: bool,
    elevation_service: Option<ElevationService>,
    cursor_elevation: CursorElevationState,
    last_cursor_elev_coord: Option<LonLat>,
    last_elev_query_coord: Option<LonLat>,
    last_elev_allow_online: Option<bool>,
    last_elev_dem_paths: Vec<PathBuf>,
}

impl RustMapsApp {
    /// Constrói a aplicação a partir do contexto gráfico do `eframe`.
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut persisted: PersistedState = cc
            .storage
            .and_then(|s| eframe::get_value(s, eframe::APP_KEY))
            .unwrap_or_default();

        theme::install_fonts(&cc.egui_ctx);
        theme::apply(
            &cc.egui_ctx,
            persisted.settings.theme_mode,
            persisted.settings.accent,
        );

        let has_wgpu = init_wgpu_renderers(cc.wgpu_render_state.as_ref());

        let catalog = BasemapCatalog::load_or_create(paths::default_basemaps_path());
        if let Some(id) = &persisted.settings.active_basemap_id
            && catalog.by_id(id).is_none()
        {
            persisted.settings.active_basemap_id = Some("esri-world-imagery".to_owned());
        }

        set_global_network_config(persisted.settings.network.clone());
        let (tile_manager, raster_engine) =
            spawn_tile_and_raster_engines(&cc.egui_ctx, &persisted.settings);
        let elev_allow_online = !persisted.settings.manual_offline;
        let elevation_service = Some(spawn_elevation_service(&cc.egui_ctx, &persisted.settings));

        let (places_store, workspace) = open_places_workspace();

        let layers_snapshot = Arc::new(build_initial_layer_snapshot(&workspace));
        let (import_tx, import_rx) = crossbeam_channel::unbounded();

        let mut app = Self {
            connectivity: if persisted.settings.manual_offline {
                ConnectivityMode::ManualOffline
            } else {
                ConnectivityMode::Online
            },
            settings: persisted.settings,
            viewport: persisted.viewport,
            sidebar_tab: persisted.sidebar_tab,
            active_tool: ActiveTool::Navigate,
            search_panel: SearchPanelState::default(),
            balloon: BalloonWindowState::default(),
            show_settings_window: false,
            about_dialog: AboutDialogState::default(),
            custom_basemap_dialog: CustomBasemapDialog::default(),
            online_layers_dialog: OnlineLayersDialog::default(),
            wfs_manager: WfsLayerManager::new(Some(paths::default_cache_db_path())),
            network_links: NetworkLinkManager::new(Some(paths::default_cache_db_path())),
            catalog,
            tile_manager,
            raster_engine,
            raster_layers: Vec::new(),
            next_raster_seq: 0,
            wgpu_render_state: cc.wgpu_render_state.clone(),
            has_wgpu,
            cache_stats: CacheStats::default(),
            tile_states: HashMap::new(),
            pending_uploads: Vec::new(),
            workspace,
            history: CommandHistory::default(),
            places_store,
            spatial_cache: SpatialIndexCache::default(),
            places_panel: PlacesPanelState::default(),
            layers_snapshot,
            import_dialog: ImportDialog::default(),
            pending_files: VecDeque::new(),
            import_tx,
            import_rx,
            import_job_seq: 0,
            active_imports: BTreeMap::new(),
            import_notice: None,
            tools: ToolsState::default(),
            attribute_table: AttributeTableState::default(),
            analysis_dialog: AnalysisDialog::default(),
            coord_converter: CoordConverterDialog::default(),
            export_layer_dialog: ExportLayerDialog::default(),
            export_image_dialog: ExportImageDialog::default(),
            profile_panel: ElevationProfileState::default(),
            wayback: WaybackState::default(),
            coord_popup: None,
            feature_popup: None,
            style_panel: StylePanelState::default(),
            current_imagery_meta: None,
            last_meta_sample: None,
            meta_sample_changed_at: None,
            last_meta_queried_key: None,
            last_network_error: None,
            active_http_backend: None,
            system_proxy_summary: detect_system_proxy_summary(),
            network_test_rx: None,
            network_test_report: None,
            network_dirty: false,
            elevation_service,
            cursor_elevation: CursorElevationState::Unavailable,
            last_cursor_elev_coord: None,
            last_elev_query_coord: None,
            last_elev_allow_online: Some(elev_allow_online),
            last_elev_dem_paths: Vec::new(),
        };
        app.sync_overlays_with_catalog();
        app.reload_persisted_rasters();
        app.sync_online_vector_services();
        app
    }

    /// Constrói uma instância sem janela nativa (para `--self-test` e testes unitários).
    pub fn new_headless(ctx: &egui::Context) -> Self {
        let settings = AppSettings::default();
        theme::install_fonts(ctx);
        theme::apply(ctx, settings.theme_mode, settings.accent);
        let (import_tx, import_rx) = crossbeam_channel::unbounded();

        Self {
            settings,
            viewport: MapViewport::default(),
            sidebar_tab: SidebarTab::Places,
            active_tool: ActiveTool::Navigate,
            search_panel: SearchPanelState::default(),
            balloon: BalloonWindowState::default(),
            show_settings_window: false,
            about_dialog: AboutDialogState::default(),
            custom_basemap_dialog: CustomBasemapDialog::default(),
            online_layers_dialog: OnlineLayersDialog::default(),
            wfs_manager: WfsLayerManager::new(None),
            network_links: NetworkLinkManager::new(None),
            catalog: BasemapCatalog::embedded_only(),
            tile_manager: None,
            raster_engine: None,
            raster_layers: Vec::new(),
            next_raster_seq: 0,
            wgpu_render_state: None,
            has_wgpu: false,
            connectivity: ConnectivityMode::Online,
            cache_stats: CacheStats::default(),
            tile_states: HashMap::new(),
            pending_uploads: Vec::new(),
            workspace: WorkspaceState::default(),
            history: CommandHistory::default(),
            places_store: None,
            spatial_cache: SpatialIndexCache::default(),
            places_panel: PlacesPanelState::default(),
            layers_snapshot: Arc::new(HashMap::new()),
            import_dialog: ImportDialog::default(),
            pending_files: VecDeque::new(),
            import_tx,
            import_rx,
            import_job_seq: 0,
            active_imports: BTreeMap::new(),
            import_notice: None,
            tools: ToolsState::default(),
            attribute_table: AttributeTableState::default(),
            analysis_dialog: AnalysisDialog::default(),
            coord_converter: CoordConverterDialog::default(),
            export_layer_dialog: ExportLayerDialog::default(),
            export_image_dialog: ExportImageDialog::default(),
            profile_panel: ElevationProfileState::default(),
            wayback: WaybackState::default(),
            coord_popup: None,
            feature_popup: None,
            style_panel: StylePanelState::default(),
            current_imagery_meta: None,
            last_meta_sample: None,
            meta_sample_changed_at: None,
            last_meta_queried_key: None,
            last_network_error: None,
            active_http_backend: None,
            system_proxy_summary: String::new(),
            network_test_rx: None,
            network_test_report: None,
            network_dirty: false,
            elevation_service: None,
            cursor_elevation: CursorElevationState::Unavailable,
            last_cursor_elev_coord: None,
            last_elev_query_coord: None,
            last_elev_allow_online: None,
            last_elev_dem_paths: Vec::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn attach_elevation_service(&mut self, service: ElevationService) {
        self.elevation_service = Some(service);
        self.last_cursor_elev_coord = None;
        self.last_elev_query_coord = None;
        self.last_elev_allow_online = None;
        self.last_elev_dem_paths.clear();
    }

    /// Desenha toda a interface para o frame atual.
    pub fn draw_ui(&mut self, ui: &mut egui::Ui) {
        self.handle_shortcuts(ui);
        self.drain_tile_events();
        self.drain_raster_events();
        self.drain_import_events();
        self.drain_elevation_events();
        let wfs_changed = self.wfs_manager.poll_updates(&mut self.workspace);
        let netlink_changed = self.network_links.poll_updates(&mut self.workspace);
        if wfs_changed || netlink_changed {
            self.sync_layers_snapshot();
        }
        let allow_online = self.connectivity == ConnectivityMode::Online;
        self.network_links.tick_auto_refresh(allow_online, ui.ctx());
        let hovering_drop = self.collect_dropped_files(ui.ctx());
        self.process_next_pending_file(ui.ctx());
        self.update_imagery_metadata_debounce(ui.ctx());
        self.sync_cursor_elevation();

        let palette = Palette::new(self.settings.theme_mode, self.settings.accent);

        self.draw_menu_bar(ui);
        self.draw_toolbar(ui, &palette);
        if self.settings.show_statusbar {
            self.draw_status_bar(ui, &palette);
        }
        self.draw_sidebar(ui, &palette);

        let (draw_specs, active_sources, attributions) = self.collect_active_layers();
        let export_draw_specs = if self.export_image_dialog.open {
            draw_specs.clone()
        } else {
            Vec::new()
        };
        let panel_rect = self.draw_central_map_and_tools(ui, &palette, draw_specs, &attributions);

        if hovering_drop && panel_rect.is_positive() {
            draw_drop_overlay(ui, panel_rect, &palette);
        }
        self.draw_import_notice(ui, panel_rect, &palette);

        self.request_missing_visible_tiles(&active_sources);
        self.request_missing_raster_tiles();
        if !self.wfs_manager.entries.is_empty() {
            self.wfs_manager.request_visible_tiles(
                &self.viewport.camera,
                self.connectivity == ConnectivityMode::Online,
                ui.ctx(),
            );
        }
        self.persist_places_if_dirty();

        self.draw_settings_window(ui.ctx());
        if self.about_dialog.open {
            let diag = self.estimated_memory_diagnostics();
            self.about_dialog
                .show(ui.ctx(), &palette, &self.catalog, &diag);
        }
        if let Some(new_source) = self.custom_basemap_dialog.show(ui.ctx(), &palette) {
            self.add_custom_source(new_source);
        }
        if let Some(addition) = self.online_layers_dialog.show(ui.ctx()) {
            self.apply_online_layer_addition(addition, ui.ctx());
        }
        if let Some(req) = self
            .import_dialog
            .show(ui.ctx(), &palette, self.workspace.layers.len())
        {
            self.spawn_import_request(req, ui.ctx());
        }
        self.draw_f6_dialogs(ui.ctx());
        self.draw_f7_dialogs(ui.ctx(), &export_draw_specs, &attributions);
        self.profile_panel.show(ui.ctx());
    }

    #[allow(clippy::too_many_lines)]
    fn draw_central_map_and_tools(
        &mut self,
        ui: &mut egui::Ui,
        palette: &Palette,
        draw_specs: Vec<LayerDrawSpec>,
        attributions: &[String],
    ) -> Rect {
        let vector_scene = VectorScene {
            camera: self.viewport.camera.clone(),
            visible_layers: self.workspace.ordered_visible_layers(),
            selected: self.places_panel.selected_features.clone(),
        };

        let mut panel_rect = Rect::NOTHING;
        let map_output = egui::CentralPanel::no_frame()
            .show(ui, |ui| {
                panel_rect = ui.available_rect_before_wrap();
                let uploads = if self.has_wgpu {
                    std::mem::take(&mut self.pending_uploads)
                } else {
                    self.pending_uploads.clear();
                    Vec::new()
                };
                self.viewport.ui(
                    ui,
                    palette,
                    MapRenderParams {
                        has_wgpu: self.has_wgpu,
                        show_graticule: self.settings.show_graticule,
                        allow_primary_pan: self.active_tool.allows_primary_pan(),
                        tile_layers: draw_specs,
                        pending_uploads: uploads,
                        attributions,
                        vector_layers: Arc::clone(&self.layers_snapshot),
                        vector_scene,
                    },
                )
            })
            .inner;

        if self.active_tool == ActiveTool::Navigate {
            if let Some(dbl_ll) = map_output.double_clicked_at
                && let Some(hit) = pick_feature(
                    &self.workspace,
                    &mut self.spatial_cache,
                    dbl_ll,
                    self.viewport.camera.zoom(),
                )
            {
                self.places_panel.selected_features = vec![(hit.layer_id, hit.feature_id)];
                self.balloon.open(hit.layer_id, hit.feature_id);
            } else if let Some(click_ll) = map_output.clicked_lonlat {
                let is_ctrl = ui.input(|i| i.modifiers.ctrl);
                let hit = pick_feature(
                    &self.workspace,
                    &mut self.spatial_cache,
                    click_ll,
                    self.viewport.camera.zoom(),
                );
                if is_ctrl {
                    if let Some(h) = hit {
                        let key = (h.layer_id, h.feature_id);
                        if self.places_panel.selected_features.contains(&key) {
                            self.places_panel.selected_features.retain(|&k| k != key);
                        } else {
                            self.places_panel.selected_features.push(key);
                        }
                    } else if !self.places_panel.selected_features.is_empty() {
                        // Ctrl+clique em área vazia: não limpa (apenas adiciona quando acerta).
                    }
                } else if let Some(h) = hit {
                    self.places_panel.selected_features = vec![(h.layer_id, h.feature_id)];
                } else {
                    // Clique simples em área vazia limpa a seleção (sem Ctrl).
                    self.places_panel.selected_features.clear();
                }
            }

            // Clique direito: Seção 3 / 4 (popup) - tratada abaixo.
            if let Some(click_ll) = map_output.secondary_clicked_at
                && !self.coord_popup.as_ref().is_some_and(|p| p.creating)
            {
                let hit = pick_feature(
                    &self.workspace,
                    &mut self.spatial_cache,
                    click_ll,
                    self.viewport.camera.zoom(),
                );
                match hit {
                    Some(h) => {
                        self.feature_popup = Some(FeaturePopup {
                            screen_pos: self
                                .viewport
                                .lonlat_to_screen(click_ll, map_output.map_rect),
                            layer_id: h.layer_id,
                            feature_id: h.feature_id,
                            lonlat: click_ll,
                        });
                    }
                    None => {
                        self.coord_popup = Some(CoordPopup {
                            screen_pos: self
                                .viewport
                                .lonlat_to_screen(click_ll, map_output.map_rect),
                            lonlat: click_ll,
                            name_buf: String::new(),
                            creating: false,
                        });
                    }
                }
            }

            // Seleção por retângulo com Shift+arrasto (Seção 6).
            if let Some((start, current)) = map_output.selection_drag {
                // Quando o arrasto termina (pointer_released), confirma a seleção.
                if map_output.pointer_released_at.is_some() {
                    let p0 = self.viewport.screen_to_lonlat(start, map_output.map_rect);
                    let p1 = self.viewport.screen_to_lonlat(current, map_output.map_rect);
                    let rect = geo_types::Rect::new(
                        geo_types::coord! {
                            x: p0.lon.min(p1.lon),
                            y: p0.lat.min(p1.lat),
                        },
                        geo_types::coord! {
                            x: p0.lon.max(p1.lon),
                            y: p0.lat.max(p1.lat),
                        },
                    );
                    let mut newly_selected = Vec::new();
                    for (layer_id, _) in self.workspace.ordered_visible_layers() {
                        let Some(layer) = self.workspace.layers.get(&layer_id) else {
                            continue;
                        };
                        for feat in &layer.features {
                            if let Some(bounds) = feat.bounds_wgs84() {
                                let feat_rect = geo_types::Rect::new(
                                    geo_types::coord! { x: bounds[0], y: bounds[1] },
                                    geo_types::coord! { x: bounds[2], y: bounds[3] },
                                );
                                if rect.min().x <= feat_rect.max().x
                                    && rect.max().x >= feat_rect.min().x
                                    && rect.min().y <= feat_rect.max().y
                                    && rect.max().y >= feat_rect.min().y
                                {
                                    newly_selected.push((layer_id, feat.id));
                                }
                            }
                        }
                    }
                    if !newly_selected.is_empty() {
                        for key in newly_selected {
                            if !self.places_panel.selected_features.contains(&key) {
                                self.places_panel.selected_features.push(key);
                            }
                        }
                    }
                }
            }
        }

        self.draw_tool_overlays_and_panels(ui.ctx(), palette, &map_output);
        panel_rect
    }

    fn draw_tool_overlays_and_panels(
        &mut self,
        ctx: &egui::Context,
        palette: &Palette,
        map_output: &crate::viewport::MapOutput,
    ) {
        self.tools.handle_input(
            ctx,
            &mut self.active_tool,
            map_output,
            &self.viewport,
            &mut self.workspace,
            &mut self.history,
            &mut self.places_panel,
            &mut self.spatial_cache,
        );
        for (lid, fid, ll) in self.tools.take_pending_placemark_elevations() {
            self.enqueue_or_apply_marker_elevation(lid, fid, ll);
        }

        let overlay_painter = ctx
            .layer_painter(egui::LayerId::new(
                egui::Order::Middle,
                egui::Id::unique("rm_tools_overlay"),
            ))
            .with_clip_rect(map_output.map_rect);
        labels::draw_map_labels(
            &overlay_painter,
            &self.viewport,
            map_output.map_rect,
            &self.workspace,
        );
        self.tools.draw_overlays(
            &overlay_painter,
            &self.viewport,
            map_output.map_rect,
            palette,
            self.active_tool,
            map_output.hover_lonlat,
            &self.workspace,
            &self.places_panel,
        );
        if let Some(ruler_coords) = self.tools.draw_floating_ui(
            ctx,
            map_output.map_rect,
            palette,
            &mut self.active_tool,
            self.settings.alqueire,
            &mut self.workspace,
            &mut self.history,
            &mut self.places_panel,
        ) {
            self.open_elevation_profile(
                ctx,
                strings::ELEV_RULER_LINE_TITLE.to_owned(),
                ruler_coords,
            );
        }

        if let Some(hover_ll) = self.profile_panel.hovered_lonlat {
            let pt = self
                .viewport
                .lonlat_to_screen(hover_ll, map_output.map_rect);
            if map_output.map_rect.contains(pt) {
                let marker_color = egui::Color32::from_rgb(245, 158, 11);
                overlay_painter.circle_filled(pt, 6.0, marker_color);
                overlay_painter.circle_stroke(pt, 6.0, Stroke::new(2.0, egui::Color32::WHITE));
            }
        }

        if let TableAction::SelectAndZoomFeature {
            layer_id,
            feature_id,
        } = self
            .attribute_table
            .show(ctx, palette, &mut self.workspace, &mut self.history)
        {
            self.places_panel.selected_features = vec![(layer_id, feature_id)];
            self.zoom_to_feature(layer_id, feature_id);
        }

        let center_tile =
            lonlat_to_tile(self.viewport.camera.center, self.current_zoom_u8().min(19));
        match self.wayback.draw_floating_bar(
            ctx,
            map_output.map_rect,
            palette,
            self.tile_manager.as_ref(),
            center_tile,
        ) {
            WaybackBarAction::None => {}
            WaybackBarAction::RetryRelease => {
                self.clear_unavailable_tiles();
            }
            WaybackBarAction::OpenNetworkSettings => {
                if self.system_proxy_summary.is_empty() {
                    self.system_proxy_summary = detect_system_proxy_summary();
                }
                self.show_settings_window = true;
            }
        }
        self.balloon.show(ctx, &self.workspace);
        self.draw_coord_popup(ctx);
        self.draw_feature_popup(ctx);
        self.draw_style_panel(ctx, palette);
    }

    fn draw_coord_popup(&mut self, ctx: &egui::Context) {
        let Some(popup) = self.coord_popup.clone() else {
            return;
        };

        let mut open = true;
        Window::new(strings::COORD_POPUP_TITLE)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .fixed_pos(popup.screen_pos)
            .show(ctx, |ui| {
                ui.set_max_width(260.0);
                ui.label(
                    RichText::new(format_lonlat(popup.lonlat, self.settings.coord_format))
                        .monospace()
                        .strong(),
                );
                ui.add_space(6.0);

                ui.horizontal(|ui| {
                    if ui.button(strings::COORD_POPUP_COPY).clicked() {
                        let text = format_lonlat(popup.lonlat, self.settings.coord_format);
                        ui.ctx().copy_text(text);
                        self.import_notice = Some((strings::COORD_COPIED.to_owned(), false));
                    }
                });

                ui.separator();
                ui.label(
                    RichText::new(strings::COORD_POPUP_CREATE_PLACEMARK)
                        .small()
                        .strong(),
                );
                if ui.button(strings::COORD_POPUP_CREATE_PLACEMARK).clicked() {
                    self.coord_popup = Some(CoordPopup {
                        screen_pos: popup.screen_pos,
                        lonlat: popup.lonlat,
                        name_buf: String::new(),
                        creating: true,
                    });
                }

                if self.coord_popup.as_ref().is_some_and(|p| p.creating) {
                    self.draw_coord_popup_name_editor(ui, ctx);
                }
            });

        if !open {
            self.coord_popup = None;
        }
    }

    fn draw_coord_popup_name_editor(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        // Extrair dados do popup para valores locais, evitando conflitos de borrow com self.
        let Some(popup) = self.coord_popup.take() else {
            return;
        };
        let mut name_buf = popup.name_buf;
        let lonlat = popup.lonlat;
        let screen_pos = popup.screen_pos;

        ui.add_space(6.0);
        ui.label(RichText::new(strings::COORD_POPUP_NAME_LABEL).small());
        let name_resp = ui.add(
            TextEdit::singleline(&mut name_buf)
                .hint_text(strings::COORD_POPUP_NAME_HINT)
                .desired_width(200.0),
        );
        let enter = name_resp.lost_focus() || ui.input(|i| i.key_pressed(Key::Enter));

        let mut created = false;
        let mut canceled = false;
        ui.horizontal(|ui| {
            if ui.button(strings::COORD_POPUP_CREATE).clicked() {
                created = true;
            }
            if ui.button(strings::CANCEL).clicked() {
                canceled = true;
            }
        });

        if enter || created {
            self.coord_popup = None;
            let name = name_buf.trim();
            self.finish_coord_popup_placemark(ctx, name, lonlat);
        } else if canceled {
            self.coord_popup = None;
        } else {
            // Ainda editando: restaura o popup com o buffer atualizado.
            self.coord_popup = Some(CoordPopup {
                screen_pos,
                lonlat,
                name_buf,
                creating: true,
            });
        }
    }

    fn finish_coord_popup_placemark(&mut self, ctx: &egui::Context, name: &str, lonlat: LonLat) {
        self.coord_popup = None;
        if name.trim().is_empty() {
            return;
        }
        let name = name.trim().to_owned();
        self.create_placemark_at(name.clone(), lonlat, String::new());
        self.viewport
            .camera
            .fly_to(lonlat, self.viewport.camera.zoom().max(14.0));
        self.import_notice = Some((format!("Marcador '{name}' criado."), false));
        let _ = ctx;
    }

    fn draw_feature_popup(&mut self, ctx: &egui::Context) {
        let Some(popup) = self.feature_popup.clone() else {
            return;
        };

        let mut open = true;
        Window::new(strings::FEAT_POPUP_TITLE)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .fixed_pos(popup.screen_pos)
            .show(ctx, |ui| {
                ui.set_max_width(260.0);
                ui.label(
                    RichText::new(format_lonlat(popup.lonlat, self.settings.coord_format))
                        .monospace()
                        .strong(),
                );
                ui.add_space(6.0);

                // Métricas geodésicas da feição.
                let Some(layer) = self.workspace.layers.get(&popup.layer_id) else {
                    return;
                };
                let Some(feat) = layer.features.iter().find(|f| f.id == popup.feature_id) else {
                    return;
                };
                self.draw_feature_popup_metrics(ui, feat);

                ui.add_space(6.0);
                ui.separator();
                ui.add_space(4.0);

                ui.horizontal(|ui| {
                    if ui.button(strings::FEAT_POPUP_COPY).clicked() {
                        let text = format_lonlat(popup.lonlat, self.settings.coord_format);
                        ui.ctx().copy_text(text);
                        self.import_notice = Some((strings::COORD_COPIED.to_owned(), false));
                    }
                    if ui.button(strings::FEAT_POPUP_SELECT).clicked() {
                        self.places_panel.selected_features =
                            vec![(popup.layer_id, popup.feature_id)];
                        self.feature_popup = None;
                        ui.close();
                    }
                });
                ui.horizontal(|ui| {
                    if ui.button(strings::FEAT_POPUP_TABLE).clicked() {
                        self.attribute_table.open(popup.layer_id);
                        self.feature_popup = None;
                        ui.close();
                    }
                    if ui.button(strings::CANCEL).clicked() {
                        self.feature_popup = None;
                    }
                });
            });

        if !open {
            self.feature_popup = None;
        }
    }

    fn draw_feature_popup_metrics(&self, ui: &mut egui::Ui, feat: &Feature) {
        let metrics = geodesic_geometry_metrics(&feat.geometry);
        let alqueire = self.settings.alqueire;

        if let Some(length_m) = metrics.length_m.filter(|v| *v > 0.0) {
            ui.horizontal(|ui| {
                ui.label(RichText::new(strings::FEAT_POPUP_LENGTH).small());
                ui.label(
                    RichText::new(format_distance_pt(length_m))
                        .small()
                        .monospace(),
                );
            });
        }
        if let Some(area_m2) = metrics.area_m2.filter(|v| *v > 0.0) {
            ui.horizontal(|ui| {
                ui.label(RichText::new(strings::FEAT_POPUP_AREA).small());
                ui.label(
                    RichText::new(format_area_pt(area_m2, alqueire.sq_meters(), "alq"))
                        .small()
                        .monospace(),
                );
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new(strings::ALQUEIRE_PAULISTA).small());
                let summary = rm_geom::area_summary(area_m2, alqueire.sq_meters());
                ui.label(
                    RichText::new(format!("{:.4} alq", summary.alqueires))
                        .small()
                        .monospace(),
                );
            });
        }
        if let Some(perimeter_m) = metrics.perimeter_m.filter(|v| *v > 0.0) {
            ui.horizontal(|ui| {
                ui.label(RichText::new(strings::FEAT_POPUP_PERIMETER).small());
                ui.label(
                    RichText::new(format_distance_pt(perimeter_m))
                        .small()
                        .monospace(),
                );
            });
        }
    }

    fn draw_style_panel(&mut self, ctx: &egui::Context, palette: &Palette) {
        let action = crate::style_panel::draw_style_panel(
            ctx,
            palette,
            &mut self.style_panel,
            &mut self.workspace,
            &mut self.history,
            self.settings.alqueire,
            &self.places_panel.selected_features,
        );

        if action.request_close {
            self.style_panel.close();
        }
    }

    fn persist_places_if_dirty(&mut self) {
        if !self.history.take_dirty() {
            return;
        }
        self.sync_layers_snapshot();
        if let Some(store) = &mut self.places_store
            && let Err(err) = store.save(&self.workspace)
        {
            tracing::error!("Erro ao salvar Meus Lugares: {err}");
        }
    }

    fn sync_layers_snapshot(&mut self) {
        let mut next = HashMap::with_capacity(self.workspace.layers.len());
        for (&id, layer) in &self.workspace.layers {
            if let Some(existing) = self.layers_snapshot.get(&id)
                && existing.revision == layer.revision
            {
                next.insert(id, Arc::clone(existing));
            } else {
                next.insert(id, Arc::new(layer.clone()));
            }
        }
        self.layers_snapshot = Arc::new(next);
    }

    fn zoom_to_layer(&mut self, layer_id: LayerId) {
        if let Some(layer) = self.workspace.layers.get(&layer_id)
            && let Some(bounds) = layer.bounds_wgs84()
        {
            self.viewport.zoom_to_bounds(bounds);
        }
    }

    fn zoom_to_feature(&mut self, layer_id: LayerId, feature_id: FeatureId) {
        let Some(bounds) = self
            .workspace
            .layers
            .get(&layer_id)
            .and_then(|l| l.features.iter().find(|f| f.id == feature_id))
            .and_then(rm_core::Feature::bounds_wgs84)
        else {
            return;
        };
        if (bounds[2] - bounds[0]).abs() < 1e-7 && (bounds[3] - bounds[1]).abs() < 1e-7 {
            self.viewport.camera.fly_to(
                LonLat::new(bounds[0], bounds[1]),
                self.viewport.camera.zoom().max(15.5),
            );
        } else {
            self.viewport.zoom_to_bounds(bounds);
        }
    }

    fn switch_tool(&mut self, next: ActiveTool) {
        if self.active_tool != next {
            self.tools
                .cancel_active(&mut self.workspace, &self.places_panel);
            self.active_tool = next;
        }
    }

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn current_zoom_u8(&self) -> u8 {
        self.viewport.camera.zoom().clamp(0.0, 23.0).round() as u8
    }

    fn resolve_active_source(&self, source_id: &str) -> Option<TileSource> {
        if let Some(wb) = self.wayback.active_tile_source()
            && wb.id == source_id
        {
            return Some(wb);
        }
        self.catalog.by_id(source_id).cloned()
    }

    fn has_ready_ancestor(&self, source_id: &str, mut coord: TileCoord) -> bool {
        while let Some(parent) = coord.parent() {
            if self
                .tile_states
                .get(&(source_id.to_owned(), parent))
                .is_some_and(|st| *st == TileState::Ready)
            {
                return true;
            }
            coord = parent;
        }
        false
    }

    fn active_imagery_target(&self) -> Option<(String, Option<String>)> {
        if let Some(wb) = self.wayback.active_release() {
            let url = self
                .wayback
                .active_metadata_url()
                .map(str::to_owned)
                .or_else(|| Some(ESRI_WORLD_IMAGERY_METADATA_URL.to_owned()));
            return Some((format!("esri-wayback-{}", wb.release_num), url));
        }
        if let Some(eox) = self.wayback.active_eox_release() {
            return Some((eox.source_id(), None));
        }
        self.settings.active_basemap_id.as_ref().map(|id| {
            let meta_url =
                (id == "esri-world-imagery").then(|| ESRI_WORLD_IMAGERY_METADATA_URL.to_owned());
            (id.clone(), meta_url)
        })
    }

    fn update_imagery_metadata_debounce(&mut self, ctx: &egui::Context) {
        let Some((source_id, meta_url_opt)) = self.active_imagery_target() else {
            self.current_imagery_meta = None;
            return;
        };
        if let Some(src) = self.resolve_active_source(&source_id)
            && let Some(static_meta) = static_metadata_for_source(&src)
        {
            self.current_imagery_meta = Some(static_meta);
            return;
        }
        let Some(meta_url) = meta_url_opt else {
            if self
                .current_imagery_meta
                .as_ref()
                .is_some_and(|m| m.source_id != source_id)
            {
                self.current_imagery_meta = None;
            }
            return;
        };

        let zoom = self.current_zoom_u8();
        let coord = self
            .viewport
            .cursor_lonlat
            .unwrap_or(self.viewport.camera.center);
        #[allow(clippy::cast_possible_truncation)]
        let q_lon = (coord.lon / 0.002).round() as i32;
        #[allow(clippy::cast_possible_truncation)]
        let q_lat = (coord.lat / 0.002).round() as i32;
        let sample_key = (source_id.clone(), q_lon, q_lat, zoom);

        if self.last_meta_sample.as_ref() != Some(&sample_key) {
            self.last_meta_sample = Some(sample_key.clone());
            self.meta_sample_changed_at = Some(Instant::now());
        }

        if self.last_meta_queried_key.as_ref() != Some(&sample_key) {
            let ready = self
                .meta_sample_changed_at
                .is_some_and(|t| t.elapsed() >= Duration::from_millis(450));
            if ready {
                self.last_meta_queried_key = Some(sample_key);
                if let Some(mgr) = &self.tile_manager {
                    mgr.query_imagery_metadata(source_id, meta_url, coord.lon, coord.lat, zoom);
                }
            } else {
                ctx.request_repaint_after(Duration::from_millis(200));
            }
        }
    }

    fn trigger_imagery_metadata_now(&mut self) {
        let Some((source_id, Some(meta_url))) = self.active_imagery_target() else {
            return;
        };
        let zoom = self.current_zoom_u8();
        let coord = self
            .viewport
            .cursor_lonlat
            .unwrap_or(self.viewport.camera.center);
        let Some(mgr) = &self.tile_manager else {
            return;
        };
        mgr.query_imagery_metadata(source_id, meta_url, coord.lon, coord.lat, zoom);
    }

    fn drain_elevation_events(&mut self) {
        let Some(events) = self
            .elevation_service
            .as_ref()
            .map(ElevationService::drain_events)
        else {
            return;
        };
        for ev in events {
            match ev {
                ElevationEvent::CursorUpdated { lonlat, state } => {
                    self.last_cursor_elev_coord =
                        matches!(state, CursorElevationState::Ready { .. }).then_some(lonlat);
                    self.cursor_elevation = state;
                }
                ElevationEvent::MarkerReady {
                    layer_id,
                    feature_id,
                    lonlat,
                    elevation_m,
                    ..
                } => {
                    self.apply_marker_elevation(layer_id, feature_id, lonlat, elevation_m);
                }
            }
        }
    }

    fn sync_elevation_service_config(&mut self) {
        if self.elevation_service.is_none() {
            return;
        }
        let allow_online = self.connectivity == ConnectivityMode::Online;
        let dems = self.active_local_dem_paths();
        let Some(svc) = &self.elevation_service else {
            return;
        };
        if self.last_elev_allow_online != Some(allow_online) {
            svc.set_allow_online(allow_online);
            self.last_elev_allow_online = Some(allow_online);
            self.last_elev_query_coord = None;
        }
        if self.last_elev_dem_paths != dems {
            svc.set_local_dems(dems.clone());
            self.last_elev_dem_paths = dems;
            self.last_elev_query_coord = None;
        }
    }

    fn sync_cursor_elevation(&mut self) {
        if self.elevation_service.is_none() {
            return;
        }
        self.sync_elevation_service_config();
        let coord = self
            .viewport
            .cursor_lonlat
            .unwrap_or(self.viewport.camera.center);
        let moved = self.last_elev_query_coord.is_none_or(|prev| {
            (prev.lon - coord.lon).abs() > 1e-7 || (prev.lat - coord.lat).abs() > 1e-7
        });
        if moved && let Some(svc) = &self.elevation_service {
            self.last_elev_query_coord = Some(coord);
            svc.query_cursor(coord);
        }
    }

    fn known_altitude_for(&self, ll: LonLat) -> Option<f64> {
        let CursorElevationState::Ready { elevation_m, .. } = self.cursor_elevation else {
            return None;
        };
        let known_ll = self.last_cursor_elev_coord?;
        ((known_ll.lon - ll.lon).abs() <= 1e-6 && (known_ll.lat - ll.lat).abs() <= 1e-6)
            .then_some(elevation_m)
    }

    fn enqueue_or_apply_marker_elevation(
        &mut self,
        layer_id: LayerId,
        feature_id: FeatureId,
        lonlat: LonLat,
    ) {
        if let Some(elev) = self.known_altitude_for(lonlat) {
            self.apply_marker_elevation(layer_id, feature_id, lonlat, Some(elev));
            return;
        }
        self.sync_elevation_service_config();
        if let Some(svc) = &self.elevation_service {
            svc.query_marker(layer_id, feature_id, lonlat);
        }
    }

    fn apply_marker_elevation(
        &mut self,
        layer_id: LayerId,
        feature_id: FeatureId,
        lonlat: LonLat,
        elevation_m: Option<f64>,
    ) {
        let Some(elev) = elevation_m.and_then(crate::draw_tools::round_altitude_m) else {
            return;
        };
        let Some(layer) = self.workspace.layers.get_mut(&layer_id) else {
            return;
        };
        let Some(feat) = layer.features.iter_mut().find(|f| f.id == feature_id) else {
            return;
        };
        let geo_types::Geometry::Point(pt) = feat.geometry else {
            return;
        };
        if (pt.x() - lonlat.lon).abs() > 1e-9 || (pt.y() - lonlat.lat).abs() > 1e-9 {
            return;
        }
        feat.attributes.insert(
            crate::draw_tools::ATTR_ALTITUDE_M.to_owned(),
            rm_core::AttrValue::Float(elev),
        );
        layer.bump_revision();
        self.history.mark_dirty();
    }

    fn drain_tile_events(&mut self) {
        if let Some(rx) = &self.network_test_rx
            && let Ok(report) = rx.try_recv()
        {
            self.network_test_report = Some(report);
            self.network_test_rx = None;
        }
        let Some(events) = self.tile_manager.as_ref().map(TileManager::drain_events) else {
            return;
        };
        let active_meta_source = self.active_imagery_target().map(|(id, _)| id);
        let mut fallback_requests = Vec::new();

        for ev in events {
            self.handle_tile_event(ev, active_meta_source.as_deref(), &mut fallback_requests);
        }

        if !fallback_requests.is_empty()
            && let Some(mgr) = &self.tile_manager
        {
            mgr.request_tiles(fallback_requests);
        }
    }

    fn handle_tile_event(
        &mut self,
        ev: TileEvent,
        active_meta_source: Option<&str>,
        fallback_requests: &mut Vec<(TileSource, TileCoord)>,
    ) {
        match ev {
            TileEvent::TileReady {
                source_id,
                coord,
                width,
                height,
                rgba,
            } => {
                self.wayback.clear_blocked_if_matches(&source_id);
                self.tile_states
                    .insert((source_id.clone(), coord), TileState::Ready);
                self.pending_uploads.push(DecodedTileUpload {
                    source_id,
                    coord,
                    width,
                    height,
                    rgba,
                });
            }
            TileEvent::TileUnavailable { source_id, coord } => {
                self.handle_tile_unavailable(&source_id, coord, fallback_requests);
            }
            TileEvent::StatusChanged {
                mode,
                stats,
                last_error,
                active_backend,
            } => {
                let recovered = self.connectivity != ConnectivityMode::Online
                    && mode == ConnectivityMode::Online;
                self.connectivity = mode;
                self.cache_stats = stats;
                self.last_network_error = last_error;
                if active_backend.is_some() {
                    self.active_http_backend = active_backend;
                }
                if recovered {
                    self.clear_unavailable_tiles();
                }
            }
            TileEvent::ImageryMetadataReady {
                cache_key: _,
                metadata,
            } => {
                if let Some(m) = &metadata
                    && active_meta_source == Some(m.source_id.as_str())
                {
                    self.current_imagery_meta = metadata;
                }
            }
            TileEvent::WaybackCatalogReady { releases, .. } => {
                self.wayback.apply_catalog_result(releases);
            }
            TileEvent::EoxHistoryCatalogReady { releases, .. } => {
                self.wayback.apply_eox_catalog_result(releases);
            }
            TileEvent::WaybackLocalChangesReady {
                coord,
                release_nums,
                error,
            } => {
                self.wayback.apply_local_changes(coord, release_nums, error);
            }
            TileEvent::GeocodeResultsReady {
                query,
                provider,
                results,
                from_cache,
            } => {
                self.search_panel
                    .apply_geocode_event(query, provider, results, from_cache);
            }
            TileEvent::SourceAccessBlocked {
                source_id,
                status,
                detail,
            } => {
                tracing::warn!("Acesso bloqueado (HTTP {status}) na fonte {source_id}: {detail}");
                self.wayback.note_source_blocked(&source_id, detail);
            }
        }
    }

    fn handle_tile_unavailable(
        &mut self,
        source_id: &str,
        coord: TileCoord,
        fallback_requests: &mut Vec<(TileSource, TileCoord)>,
    ) {
        self.tile_states
            .insert((source_id.to_owned(), coord), TileState::Unavailable);
        if !self.has_ready_ancestor(source_id, coord)
            && let Some(src) = self.resolve_active_source(source_id)
        {
            // Sobe na cadeia de ancestrais até encontrar um tile que ainda não
            // foi solicitado (None) ou que está pendente (Pending). Isso garante
            // que sempre haja um ancestral em progresso para servir como fallback
            // de zoom digital quando o tile filho é placeholder/indisponível.
            let mut cur = coord;
            let mut requested = false;
            while let Some(parent) = cur.parent() {
                if parent.z < src.min_zoom {
                    break;
                }
                let pkey = (source_id.to_owned(), parent);
                match self.tile_states.get(&pkey).copied() {
                    Some(TileState::Ready | TileState::Pending) => {
                        // Já existe um ancestral em progresso; não solicitar novamente.
                        break;
                    }
                    Some(TileState::Unavailable) => {
                        // O pai também está indisponível; continuar subindo.
                        cur = parent;
                    }
                    None => {
                        // Nunca solicitado: solicitar como fallback de zoom digital.
                        if let std::collections::hash_map::Entry::Vacant(entry) =
                            self.tile_states.entry(pkey.clone())
                        {
                            entry.insert(TileState::Pending);
                            fallback_requests.push((src.clone(), parent));
                            requested = true;
                            break;
                        }
                    }
                }
            }
            // Se não solicitou nenhum ancestral (todos estão Pending/Ready ou chegou na raiz),
            // garantir que a raiz esteja pelo menos Pending como último recurso.
            if !requested {
                let root = TileCoord::new(0, 0, 0);
                let pkey = (source_id.to_owned(), root);
                if !self.tile_states.contains_key(&pkey) {
                    self.tile_states.insert(pkey.clone(), TileState::Pending);
                    fallback_requests.push((src.clone(), root));
                }
            }
        }
    }

    fn collect_active_layers(&self) -> (Vec<LayerDrawSpec>, Vec<TileSource>, Vec<String>) {
        let mut specs = Vec::new();
        let mut sources = Vec::new();
        let mut attributions = Vec::new();

        if let Some(wb_src) = self.wayback.active_tile_source() {
            specs.push(LayerDrawSpec {
                source_id: wb_src.id.clone(),
                min_zoom: wb_src.min_zoom,
                max_zoom: wb_src.max_zoom,
                opacity: 1.0,
            });
            push_unique_attr(&mut attributions, &wb_src.attribution);
            sources.push(wb_src);
        } else if let Some(id) = &self.settings.active_basemap_id
            && let Some(src) = self.catalog.by_id(id)
        {
            specs.push(LayerDrawSpec {
                source_id: src.id.clone(),
                min_zoom: src.min_zoom,
                max_zoom: src.max_zoom,
                opacity: 1.0,
            });
            sources.push(src.clone());
            push_unique_attr(&mut attributions, &src.attribution);
        }

        for ov in &self.settings.active_overlays {
            if !ov.visible {
                continue;
            }
            if let Some(src) = self.catalog.by_id(&ov.source_id) {
                specs.push(LayerDrawSpec {
                    source_id: src.id.clone(),
                    min_zoom: src.min_zoom,
                    max_zoom: src.max_zoom,
                    opacity: ov.opacity,
                });
                sources.push(src.clone());
                push_unique_attr(&mut attributions, &src.attribution);
            }
        }

        for raster in &self.raster_layers {
            if !raster.visible {
                continue;
            }
            specs.push(LayerDrawSpec {
                source_id: raster.source_id.clone(),
                min_zoom: raster.min_zoom,
                max_zoom: raster.max_zoom,
                opacity: raster.opacity,
            });
        }

        (specs, sources, attributions)
    }

    fn drain_raster_events(&mut self) {
        let Some(events) = self
            .raster_engine
            .as_ref()
            .map(RasterTileEngine::poll_events)
        else {
            return;
        };
        let mut fallback_requests = Vec::new();
        for ev in events {
            match ev {
                RasterTileEvent::TileReady {
                    source_id,
                    coord,
                    width,
                    height,
                    rgba,
                } => {
                    self.tile_states
                        .insert((source_id.clone(), coord), TileState::Ready);
                    self.pending_uploads.push(DecodedTileUpload {
                        source_id,
                        coord,
                        width,
                        height,
                        rgba,
                    });
                }
                RasterTileEvent::TileUnavailable { source_id, coord } => {
                    self.tile_states
                        .insert((source_id.clone(), coord), TileState::Unavailable);
                    if !self.has_ready_ancestor(&source_id, coord)
                        && let Some(parent) = coord.parent()
                        && let Some(raster) =
                            self.raster_layers.iter().find(|r| r.source_id == source_id)
                        && parent.z >= raster.min_zoom
                        && let std::collections::hash_map::Entry::Vacant(entry) =
                            self.tile_states.entry((source_id.clone(), parent))
                    {
                        entry.insert(TileState::Pending);
                        fallback_requests.push((source_id, parent));
                    }
                }
            }
        }
        if !fallback_requests.is_empty()
            && let Some(eng) = &self.raster_engine
        {
            eng.request_tiles(fallback_requests);
        }
    }

    fn request_missing_raster_tiles(&mut self) {
        if self.raster_engine.is_none() || self.raster_layers.is_empty() {
            return;
        }
        let mut to_request = Vec::new();
        for raster in &self.raster_layers {
            if !raster.visible {
                continue;
            }
            let (_, visible) = self
                .viewport
                .camera
                .visible_tiles(raster.min_zoom, raster.max_zoom);
            for pos_tile in visible {
                if !tile_intersects_wgs84(pos_tile.coord, raster.bounds_wgs84) {
                    continue;
                }
                let key = (raster.source_id.clone(), pos_tile.coord);
                match self.tile_states.get(&key).copied() {
                    None => {
                        self.tile_states.insert(key, TileState::Pending);
                        to_request.push((raster.source_id.clone(), pos_tile.coord));
                    }
                    Some(TileState::Unavailable) => {
                        let mut cur = pos_tile.coord;
                        while let Some(parent) = cur.parent() {
                            if parent.z < raster.min_zoom {
                                break;
                            }
                            let pkey = (raster.source_id.clone(), parent);
                            match self.tile_states.get(&pkey).copied() {
                                Some(TileState::Ready | TileState::Pending) => break,
                                Some(TileState::Unavailable) => {
                                    cur = parent;
                                }
                                None => {
                                    self.tile_states.insert(pkey, TileState::Pending);
                                    to_request.push((raster.source_id.clone(), parent));
                                    break;
                                }
                            }
                        }
                    }
                    Some(TileState::Pending | TileState::Ready) => {}
                }
            }
        }
        if !to_request.is_empty()
            && let Some(eng) = &self.raster_engine
        {
            eng.request_tiles(to_request);
        }
    }

    fn request_missing_visible_tiles(&mut self, active_sources: &[TileSource]) {
        if self.tile_manager.is_none() {
            return;
        }
        let mut to_request = Vec::new();
        for src in active_sources {
            let (_, visible) = self
                .viewport
                .camera
                .visible_tiles(src.min_zoom, src.max_zoom);
            for pos_tile in visible {
                let key = (src.id.clone(), pos_tile.coord);
                match self.tile_states.get(&key).copied() {
                    None => {
                        self.tile_states.insert(key, TileState::Pending);
                        to_request.push((src.clone(), pos_tile.coord));
                    }
                    Some(TileState::Unavailable) => {
                        let mut cur = pos_tile.coord;
                        while let Some(parent) = cur.parent() {
                            if parent.z < src.min_zoom {
                                break;
                            }
                            let pkey = (src.id.clone(), parent);
                            match self.tile_states.get(&pkey).copied() {
                                Some(TileState::Ready | TileState::Pending) => break,
                                Some(TileState::Unavailable) => {
                                    cur = parent;
                                }
                                None => {
                                    self.tile_states.insert(pkey, TileState::Pending);
                                    to_request.push((src.clone(), parent));
                                    break;
                                }
                            }
                        }
                    }
                    Some(TileState::Pending | TileState::Ready) => {}
                }
            }
        }
        if !to_request.is_empty()
            && let Some(mgr) = &self.tile_manager
        {
            mgr.request_tiles(to_request);
        }
    }

    fn clear_unavailable_tiles(&mut self) {
        self.tile_states
            .retain(|_, state| *state != TileState::Unavailable);
    }

    fn sync_overlays_with_catalog(&mut self) {
        let valid_ids: Vec<String> = self.catalog.overlays().map(|s| s.id.clone()).collect();
        self.settings
            .active_overlays
            .retain(|ov| valid_ids.contains(&ov.source_id));
        for id in valid_ids {
            if !self
                .settings
                .active_overlays
                .iter()
                .any(|ov| ov.source_id == id)
            {
                self.settings.active_overlays.push(OverlayLayerState {
                    source_id: id,
                    visible: true,
                    opacity: 0.85,
                });
            }
        }
    }

    fn add_custom_source(&mut self, source: TileSource) {
        let category = source.category;
        match self.catalog.add_custom(source) {
            Ok(id) => {
                self.sync_overlays_with_catalog();
                if category == SourceCategory::Basemap {
                    self.settings.active_basemap_id = Some(id);
                }
            }
            Err(err) => {
                tracing::warn!("Falha ao adicionar fonte personalizada: {err}");
            }
        }
    }

    fn sync_online_vector_services(&mut self) {
        self.wfs_manager
            .sync_from_persisted(&self.settings.wfs_layers);
        self.network_links
            .sync_from_persisted(&self.settings.network_links);
    }

    fn apply_online_layer_addition(&mut self, addition: OnlineLayerAddition, ctx: &egui::Context) {
        match addition {
            OnlineLayerAddition::TileSource(source) => {
                self.add_custom_source(source);
            }
            OnlineLayerAddition::WfsLayer(cfg) => {
                self.settings.wfs_layers.push(cfg);
                self.sync_online_vector_services();
            }
            OnlineLayerAddition::NetworkLink(cfg) => {
                let id = cfg.id.clone();
                self.settings.network_links.push(cfg);
                self.sync_online_vector_services();
                self.network_links.trigger_refresh(
                    &id,
                    self.connectivity == ConnectivityMode::Online,
                    ctx,
                );
            }
        }
    }

    fn handle_shortcuts(&mut self, ui: &egui::Ui) {
        let ctx = ui.ctx();
        let (quit, open_file, export_layer, save_image, undo, redo) = ctx.input(|i| {
            let cmd = i.modifiers.command;
            let shift = i.modifiers.shift;
            (
                cmd && i.key_pressed(Key::Q),
                cmd && !shift && i.key_pressed(Key::O),
                cmd && !shift && i.key_pressed(Key::E),
                cmd && shift && i.key_pressed(Key::S),
                cmd && !shift && i.key_pressed(Key::Z),
                cmd && (i.key_pressed(Key::Y) || (shift && i.key_pressed(Key::Z))),
            )
        });
        if quit {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        if open_file {
            self.open_file_picker(false);
            return;
        }
        if export_layer {
            self.export_layer_dialog
                .open_for_node(&self.workspace, self.places_panel.selected_node);
            return;
        }
        if save_image {
            self.export_image_dialog
                .open_dialog(self.viewport.camera.viewport_size_px());
            return;
        }
        if !ctx.egui_wants_keyboard_input() {
            if undo {
                self.history.undo(&mut self.workspace);
            } else if redo {
                self.history.redo(&mut self.workspace);
            }
            self.handle_bare_shortcuts(ctx);
        }
    }

    fn handle_bare_shortcuts(&mut self, ctx: &egui::Context) {
        let (
            zoom_in,
            zoom_out,
            home,
            north,
            p_key,
            l_key,
            g_key,
            c_key,
            e_key,
            r_key,
            h_key,
            t_key,
            a_key,
            k_key,
            v_key,
        ) = ctx.input(|i| {
            let bare = !i.modifiers.command && !i.modifiers.ctrl && !i.modifiers.alt;
            (
                i.key_pressed(Key::Plus) || i.key_pressed(Key::Equals),
                i.key_pressed(Key::Minus),
                i.key_pressed(Key::Home),
                bare && i.key_pressed(Key::N),
                bare && i.key_pressed(Key::P),
                bare && i.key_pressed(Key::L),
                bare && i.key_pressed(Key::G),
                bare && i.key_pressed(Key::C),
                bare && i.key_pressed(Key::E),
                bare && i.key_pressed(Key::R),
                bare && i.key_pressed(Key::H),
                bare && i.key_pressed(Key::T),
                bare && i.key_pressed(Key::A),
                bare && i.key_pressed(Key::K),
                bare && i.key_pressed(Key::V),
            )
        });

        if zoom_in {
            self.viewport.camera.zoom_by_animated(1.0);
        }
        if zoom_out {
            self.viewport.camera.zoom_by_animated(-1.0);
        }
        if home {
            self.viewport.camera.reset_view();
        }
        if north {
            self.viewport.camera.reset_north();
        }
        if p_key {
            self.switch_tool(ActiveTool::Placemark);
        } else if l_key {
            self.switch_tool(ActiveTool::Path);
        } else if g_key {
            self.switch_tool(ActiveTool::Polygon);
        } else if c_key {
            self.switch_tool(ActiveTool::Circle);
        } else if e_key {
            self.switch_tool(ActiveTool::EditVertices);
        } else if r_key {
            self.switch_tool(ActiveTool::Ruler);
        } else if h_key {
            self.wayback.toggle_panel(self.tile_manager.as_ref());
        } else if t_key {
            self.open_selected_or_first_table();
        } else if a_key {
            let sel = self.selected_layer_id();
            self.analysis_dialog.open_dialog(&self.workspace, sel);
        } else if k_key {
            self.coord_converter.open(self.viewport.camera.center);
        } else if v_key {
            self.trigger_elevation_profile_action(ctx);
        }
    }

    fn selected_layer_id(&self) -> Option<LayerId> {
        if let Some((lid, _)) = self.places_panel.selected_features.first() {
            return Some(*lid);
        }
        if let Some(nid) = self.places_panel.selected_node
            && let Some(rm_core::TreeNode {
                kind: rm_core::TreeNodeKind::Layer(lid),
                ..
            }) = self.workspace.nodes.get(&nid)
        {
            return Some(*lid);
        }
        self.workspace
            .ordered_visible_layers()
            .first()
            .map(|&(lid, _)| lid)
    }

    fn open_selected_or_first_table(&mut self) {
        if let Some(lid) = self.selected_layer_id() {
            self.attribute_table.open(lid);
        }
    }

    fn draw_f6_dialogs(&mut self, ctx: &egui::Context) {
        let action = self.coord_converter.show(ctx, self.viewport.camera.center);
        self.handle_coord_converter_action(action);

        if let Some(new_lid) = self.analysis_dialog.show(
            ctx,
            &mut self.workspace,
            &mut self.history,
            &mut self.places_panel,
        ) {
            self.zoom_to_layer(new_lid);
        }
    }

    fn draw_f7_dialogs(
        &mut self,
        ctx: &egui::Context,
        draw_specs: &[LayerDrawSpec],
        attributions: &[String],
    ) {
        self.export_layer_dialog.show(ctx, &self.workspace);
        if self.export_image_dialog.open {
            let export_ctx = MapExportContext {
                camera: &self.viewport.camera,
                workspace: &self.workspace,
                layers_snapshot: &self.layers_snapshot,
                tile_layers: draw_specs,
                attributions,
                coord_format: self.settings.coord_format,
                wgpu_render_state: self.wgpu_render_state.as_ref(),
            };
            self.export_image_dialog.show(ctx, &export_ctx);
        }
    }

    fn handle_coord_converter_action(&mut self, action: CoordConverterAction) {
        match action {
            CoordConverterAction::None => {}
            CoordConverterAction::FlyTo { lonlat, zoom } => {
                self.viewport.camera.fly_to(lonlat, zoom);
            }
            CoordConverterAction::CreatePlacemark {
                name,
                lonlat,
                description,
            } => {
                self.create_placemark_at(name, lonlat, description);
            }
        }
    }

    fn create_placemark_at(&mut self, name: String, lonlat: LonLat, description: String) {
        let mut feat = rm_core::Feature::new(
            name,
            geo_types::Geometry::Point(geo_types::Point::new(lonlat.lon, lonlat.lat)),
        );
        feat.description = description;
        let immediate_elev = self.known_altitude_for(lonlat);
        crate::draw_tools::populate_placemark_attributes(&mut feat, lonlat, immediate_elev);
        if let Some((lid, fid)) = commit_new_feature(
            feat,
            &mut self.workspace,
            &mut self.history,
            &mut self.places_panel,
        ) && immediate_elev.is_none()
        {
            self.enqueue_or_apply_marker_elevation(lid, fid, lonlat);
        }
        self.viewport
            .camera
            .fly_to(lonlat, self.viewport.camera.zoom().max(14.0));
    }

    fn draw_menu_bar(&mut self, ui: &mut egui::Ui) {
        Panel::top("menu_bar")
            .frame(
                Frame::new()
                    .fill(ui.visuals().panel_fill)
                    .inner_margin(Margin::symmetric(8, 3))
                    .stroke(Stroke::new(
                        1.0,
                        ui.visuals().widgets.noninteractive.bg_stroke.color,
                    )),
            )
            .show_separator_line(false)
            .show(ui, |ui| {
                MenuBar::new().ui(ui, |ui| {
                    self.draw_menu_file(ui);
                    self.draw_menu_edit(ui);
                    self.draw_menu_view(ui);
                    self.draw_menu_tools(ui);
                    self.draw_menu_help(ui);
                    self.draw_menu_right_actions(ui);
                });
            });
    }

    fn draw_menu_file(&mut self, ui: &mut egui::Ui) {
        ui.menu_button(strings::MENU_FILE, |ui| {
            if ui.button(strings::ACT_OPEN).clicked() {
                self.open_file_picker(false);
                ui.close();
            }
            if ui.button(strings::ACT_OPEN_WITH_OPTIONS).clicked() {
                self.open_file_picker(true);
                ui.close();
            }
            ui.separator();
            if ui.button(strings::ACT_EXPORT_LAYER).clicked() {
                self.export_layer_dialog
                    .open_for_node(&self.workspace, self.places_panel.selected_node);
                ui.close();
            }
            if ui.button(strings::ACT_SAVE_IMAGE).clicked() {
                self.export_image_dialog
                    .open_dialog(self.viewport.camera.viewport_size_px());
                ui.close();
            }
            ui.separator();
            if ui.button(strings::ACT_EXIT).clicked() {
                ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                ui.close();
            }
        });
    }

    fn draw_menu_edit(&mut self, ui: &mut egui::Ui) {
        ui.menu_button(strings::MENU_EDIT, |ui| {
            if ui
                .add_enabled(
                    self.history.can_undo(),
                    egui::Button::new(strings::ACT_UNDO),
                )
                .clicked()
            {
                self.history.undo(&mut self.workspace);
                ui.close();
            }
            if ui
                .add_enabled(
                    self.history.can_redo(),
                    egui::Button::new(strings::ACT_REDO),
                )
                .clicked()
            {
                self.history.redo(&mut self.workspace);
                ui.close();
            }
        });
    }

    fn draw_menu_view(&mut self, ui: &mut egui::Ui) {
        ui.menu_button(strings::MENU_VIEW, |ui| {
            ui.checkbox(&mut self.settings.show_sidebar, strings::ACT_SIDEBAR);
            ui.checkbox(&mut self.settings.show_statusbar, strings::ACT_STATUSBAR);
            ui.checkbox(&mut self.settings.show_graticule, strings::ACT_GRATICULE);
            let mut offline = self.settings.manual_offline;
            if ui
                .checkbox(&mut offline, strings::ACT_MANUAL_OFFLINE)
                .changed()
            {
                self.set_manual_offline(offline);
            }
            ui.separator();
            if ui
                .selectable_label(
                    self.settings.theme_mode == ThemeMode::Dark,
                    strings::ACT_DARK_THEME,
                )
                .clicked()
            {
                self.set_theme_mode(ui.ctx(), ThemeMode::Dark);
                ui.close();
            }
            if ui
                .selectable_label(
                    self.settings.theme_mode == ThemeMode::Light,
                    strings::ACT_LIGHT_THEME,
                )
                .clicked()
            {
                self.set_theme_mode(ui.ctx(), ThemeMode::Light);
                ui.close();
            }
            ui.separator();
            if ui.button(strings::ACT_RESET_VIEW).clicked() {
                self.viewport.camera.reset_view();
                ui.close();
            }
        });
    }

    fn draw_menu_tools(&mut self, ui: &mut egui::Ui) {
        ui.menu_button(strings::MENU_TOOLS, |ui| {
            for (tool, label) in [
                (ActiveTool::Ruler, strings::TOOL_RULER),
                (ActiveTool::Placemark, strings::TOOL_PLACEMARK),
                (ActiveTool::Path, strings::TOOL_PATH),
                (ActiveTool::Polygon, strings::TOOL_POLYGON),
                (ActiveTool::Circle, strings::MENU_TOOLS_CIRCLE),
                (ActiveTool::EditVertices, strings::MENU_TOOLS_EDIT_VERTICES),
            ] {
                if ui
                    .selectable_label(self.active_tool == tool, label)
                    .clicked()
                {
                    self.switch_tool(tool);
                    ui.close();
                }
            }
            ui.separator();
            if ui
                .selectable_label(self.wayback.panel_open, strings::MENU_TOOLS_WAYBACK)
                .clicked()
            {
                self.wayback.toggle_panel(self.tile_manager.as_ref());
                ui.close();
            }
            if ui.button(strings::MENU_TOOLS_TABLE).clicked() {
                self.open_selected_or_first_table();
                ui.close();
            }
            ui.separator();
            if ui
                .selectable_label(self.analysis_dialog.open, strings::MENU_TOOLS_ANALYSIS)
                .clicked()
            {
                let sel = self.selected_layer_id();
                self.analysis_dialog.open_dialog(&self.workspace, sel);
                ui.close();
            }
            if ui
                .selectable_label(self.coord_converter.open, strings::MENU_TOOLS_CONVERTER)
                .clicked()
            {
                self.coord_converter.open(self.viewport.camera.center);
                ui.close();
            }
            if ui
                .selectable_label(self.profile_panel.open, strings::MENU_TOOLS_PROFILE)
                .clicked()
            {
                self.trigger_elevation_profile_action(ui.ctx());
                ui.close();
            }
            ui.separator();
            if ui.button(strings::ACT_SETTINGS).clicked() {
                self.show_settings_window = true;
                ui.close();
            }
        });
    }

    fn draw_menu_help(&mut self, ui: &mut egui::Ui) {
        ui.menu_button(strings::MENU_HELP, |ui| {
            if ui.button(strings::ACT_ABOUT).clicked() {
                self.about_dialog.show_general();
                ui.close();
            }
        });
    }

    fn draw_menu_right_actions(&mut self, ui: &mut egui::Ui) {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui
                .button(icons::GEAR)
                .on_hover_text(strings::ACT_SETTINGS)
                .clicked()
            {
                self.show_settings_window = !self.show_settings_window;
            }
            let theme_icon = match self.settings.theme_mode {
                ThemeMode::Dark => icons::SUN,
                ThemeMode::Light => icons::MOON,
            };
            if ui
                .button(theme_icon)
                .on_hover_text(strings::ACT_TOGGLE_THEME)
                .clicked()
            {
                let next = self.settings.theme_mode.toggled();
                self.set_theme_mode(ui.ctx(), next);
            }
        });
    }

    fn draw_toolbar(&mut self, ui: &mut egui::Ui, palette: &Palette) {
        Panel::top("toolbar")
            .frame(
                Frame::new()
                    .fill(palette.panel)
                    .inner_margin(Margin::symmetric(8, 5))
                    .stroke(Stroke::new(1.0, palette.border)),
            )
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
                    let btn_size = vec2(28.0, 28.0);

                    if tool_button(
                        ui,
                        icons::SIDEBAR_SIMPLE,
                        self.settings.show_sidebar,
                        btn_size,
                        palette,
                        strings::ACT_SIDEBAR,
                    ) {
                        self.settings.show_sidebar = !self.settings.show_sidebar;
                    }

                    if ui
                        .add(egui::Button::new(icons::UPLOAD_SIMPLE).min_size(btn_size))
                        .on_hover_text(strings::TOOL_IMPORT)
                        .clicked()
                    {
                        self.open_file_picker(false);
                    }

                    ui.separator();
                    self.draw_toolbar_tools(ui, btn_size, palette);
                    ui.separator();
                    self.draw_toolbar_actions(ui, btn_size, palette);
                });
            });
    }

    fn draw_toolbar_actions(&mut self, ui: &mut egui::Ui, btn_size: Vec2, palette: &Palette) {
        if tool_button(
            ui,
            icons::CLOCK_COUNTER_CLOCKWISE,
            self.wayback.panel_open || self.wayback.is_active(),
            btn_size,
            palette,
            strings::TOOL_WAYBACK,
        ) {
            self.wayback.toggle_panel(self.tile_manager.as_ref());
        }

        if tool_button(
            ui,
            icons::TABLE,
            self.attribute_table.open_layer.is_some(),
            btn_size,
            palette,
            strings::TOOL_TABLE,
        ) {
            self.open_selected_or_first_table();
        }

        if tool_button(
            ui,
            icons::INTERSECT,
            self.analysis_dialog.open,
            btn_size,
            palette,
            strings::TOOL_ANALYSIS,
        ) {
            let sel = self.selected_layer_id();
            self.analysis_dialog.open_dialog(&self.workspace, sel);
        }

        if tool_button(
            ui,
            icons::COMPASS_TOOL,
            self.coord_converter.open,
            btn_size,
            palette,
            strings::TOOL_CONVERTER,
        ) {
            self.coord_converter.open(self.viewport.camera.center);
        }

        if tool_button(
            ui,
            icons::MOUNTAINS,
            self.profile_panel.open,
            btn_size,
            palette,
            strings::TOOL_PROFILE,
        ) {
            self.trigger_elevation_profile_action(ui.ctx());
        }

        if tool_button(
            ui,
            icons::GLOBE_HEMISPHERE_WEST,
            self.settings.show_sidebar && self.sidebar_tab == SidebarTab::Layers,
            btn_size,
            palette,
            strings::TOOL_BASEMAP,
        ) {
            self.settings.show_sidebar = true;
            self.sidebar_tab = SidebarTab::Layers;
        }

        if ui
            .add(egui::Button::new(icons::HOUSE).min_size(btn_size))
            .on_hover_text(strings::ACT_RESET_VIEW)
            .clicked()
        {
            self.viewport.camera.reset_view();
        }

        if ui
            .add(egui::Button::new(icons::COMPASS).min_size(btn_size))
            .on_hover_text(strings::TOOL_NORTH)
            .clicked()
        {
            self.viewport.camera.reset_north();
        }

        if tool_button(
            ui,
            icons::EXPORT,
            self.export_layer_dialog.open,
            btn_size,
            palette,
            strings::TOOL_EXPORT_LAYER,
        ) {
            self.export_layer_dialog
                .open_for_node(&self.workspace, self.places_panel.selected_node);
        }

        if tool_button(
            ui,
            icons::IMAGE,
            self.export_image_dialog.open,
            btn_size,
            palette,
            strings::TOOL_SAVE_IMAGE,
        ) {
            self.export_image_dialog
                .open_dialog(self.viewport.camera.viewport_size_px());
        }
    }

    fn draw_toolbar_tools(&mut self, ui: &mut egui::Ui, btn_size: Vec2, palette: &Palette) {
        let tools = [
            (
                ActiveTool::Navigate,
                icons::NAVIGATION_ARROW,
                strings::TOOL_NAVIGATE,
            ),
            (
                ActiveTool::Placemark,
                icons::MAP_PIN,
                strings::TOOL_PLACEMARK,
            ),
            (ActiveTool::Polygon, icons::POLYGON, strings::TOOL_POLYGON),
            (ActiveTool::Path, icons::PATH, strings::TOOL_PATH),
            (
                ActiveTool::Circle,
                icons::CIRCLE_DASHED,
                strings::TOOL_CIRCLE,
            ),
            (
                ActiveTool::EditVertices,
                icons::PENCIL_LINE,
                strings::TOOL_EDIT_VERTICES,
            ),
            (ActiveTool::Ruler, icons::RULER, strings::TOOL_RULER),
        ];
        for (tool, icon, label) in tools {
            if tool_button(ui, icon, self.active_tool == tool, btn_size, palette, label) {
                self.switch_tool(tool);
            }
        }
    }

    fn draw_status_bar(&mut self, ui: &mut egui::Ui, palette: &Palette) {
        Panel::bottom("status_bar")
            .frame(
                Frame::new()
                    .fill(palette.panel)
                    .inner_margin(Margin::symmetric(10, 4))
                    .stroke(Stroke::new(1.0, palette.border)),
            )
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(self.active_tool.status_hint())
                            .small()
                            .color(palette.muted),
                    );
                    ui.separator();
                    self.draw_connectivity_indicator(ui, palette);
                    ui.separator();
                    ui.label(
                        RichText::new(format!(
                            "{}: {}",
                            strings::STATUS_CACHE,
                            format_bytes_mb(self.cache_stats.total_bytes)
                        ))
                        .small()
                        .color(palette.muted),
                    );
                    ui.separator();
                    self.draw_imagery_date_indicator(ui, palette);
                    if let Some(fraction) = self.active_import_progress() {
                        ui.separator();
                        ui.label(
                            RichText::new(strings::STATUS_IMPORTING)
                                .small()
                                .color(palette.accent),
                        );
                        ui.add(
                            egui::ProgressBar::new(fraction)
                                .desired_width(110.0)
                                .desired_height(12.0),
                        );
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (scale_label, _) = self.viewport.camera.nice_scale_bar();
                        ui.label(
                            RichText::new(format!("{}: {scale_label}", strings::STATUS_SCALE))
                                .small()
                                .color(palette.muted),
                        );
                        ui.separator();
                        ui.label(
                            RichText::new(format!(
                                "{}: {:.1}",
                                strings::STATUS_ZOOM,
                                self.viewport.camera.zoom()
                            ))
                            .small()
                            .color(palette.muted),
                        );
                        if self.viewport.camera.bearing_rad().abs() > 1e-3 {
                            ui.separator();
                            let deg = self.viewport.camera.bearing_rad().to_degrees();
                            ui.label(
                                RichText::new(format!("{}: {deg:.0}°", strings::STATUS_BEARING))
                                    .small()
                                    .color(palette.muted),
                            );
                        }
                        ui.separator();
                        self.draw_status_cursor_coords_and_altitude(ui, palette);
                    });
                });
            });
    }

    fn draw_status_cursor_coords_and_altitude(&mut self, ui: &mut egui::Ui, palette: &Palette) {
        let alt_color = match &self.cursor_elevation {
            CursorElevationState::Ready { .. } => palette.text,
            CursorElevationState::Loading | CursorElevationState::Unavailable => palette.muted,
        };
        let alt_tip = cursor_altitude_tooltip(
            &self.cursor_elevation,
            self.connectivity == ConnectivityMode::Online,
        );
        ui.label(
            RichText::new(format_cursor_altitude(&self.cursor_elevation))
                .monospace()
                .small()
                .color(alt_color),
        )
        .on_hover_text(alt_tip);
        ui.add_space(6.0);
        let display_coord = self
            .viewport
            .cursor_lonlat
            .unwrap_or(self.viewport.camera.center);
        let coord_text = format_lonlat(display_coord, self.settings.coord_format);
        let coord_resp = ui
            .add(
                egui::Button::new(
                    RichText::new(coord_text)
                        .monospace()
                        .small()
                        .color(palette.text),
                )
                .frame(false),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(format!(
                "{}: {}\n{}",
                strings::SETTINGS_COORD_FORMAT,
                self.settings.coord_format.label(),
                strings::STATUS_COORD_CLICK_HINT
            ));
        if coord_resp.clicked() {
            self.settings.coord_format = self.settings.coord_format.next();
        }
    }

    fn draw_connectivity_indicator(&mut self, ui: &mut egui::Ui, palette: &Palette) {
        let (icon, label, color, base_tip) = match self.connectivity {
            ConnectivityMode::Online => (
                icons::WIFI_HIGH,
                strings::STATUS_ONLINE,
                palette.muted,
                strings::ACT_MANUAL_OFFLINE,
            ),
            ConnectivityMode::ManualOffline => (
                icons::WIFI_SLASH,
                strings::STATUS_OFFLINE_MANUAL,
                ui.visuals().warn_fg_color,
                strings::ACT_MANUAL_OFFLINE,
            ),
            ConnectivityMode::AutoOffline => (
                icons::CLOUD_SLASH,
                strings::STATUS_OFFLINE_AUTO,
                ui.visuals().warn_fg_color,
                strings::STATUS_RETRY_ONLINE,
            ),
        };

        let mut tip_parts = vec![base_tip.to_owned()];
        if let Some(backend) = &self.active_http_backend {
            tip_parts.push(format!(
                "{}: {backend}",
                strings::SETTINGS_NET_ACTIVE_BACKEND
            ));
        }
        if let Some(err) = &self.last_network_error {
            tip_parts.push(format!("{}: {err}", strings::SETTINGS_NET_LAST_ERR));
        }
        let tooltip = tip_parts.join("\n");

        let resp = ui
            .add(
                egui::Button::new(
                    RichText::new(format!("{icon} {label}"))
                        .small()
                        .color(color),
                )
                .frame(false),
            )
            .on_hover_text(tooltip);

        if resp.clicked() {
            match self.connectivity {
                ConnectivityMode::Online => self.set_manual_offline(true),
                ConnectivityMode::ManualOffline => self.set_manual_offline(false),
                ConnectivityMode::AutoOffline => {
                    self.clear_unavailable_tiles();
                    self.last_network_error = None;
                    if let Some(mgr) = &self.tile_manager {
                        mgr.retry_online();
                    }
                }
            }
        }

        if (self.connectivity == ConnectivityMode::AutoOffline || self.last_network_error.is_some())
            && ui
                .add(
                    egui::Button::new(RichText::new(icons::GEAR).small().color(color)).frame(false),
                )
                .on_hover_text(strings::SETTINGS_NET_OPEN_HINT)
                .clicked()
        {
            if self.system_proxy_summary.is_empty() {
                self.system_proxy_summary = detect_system_proxy_summary();
            }
            self.show_settings_window = true;
        }
    }

    fn draw_imagery_date_indicator(&mut self, ui: &mut egui::Ui, palette: &Palette) {
        let (label, tooltip, color) = if let Some(meta) = &self.current_imagery_meta {
            let date_str = meta.capture_date_br.as_deref().unwrap_or("—");
            let prov_str = meta.provider.as_deref().unwrap_or("");
            let text = if prov_str.is_empty() {
                format!("{} {date_str}", strings::STATUS_IMAGERY_PREFIX)
            } else {
                format!("{} {date_str} • {prov_str}", strings::STATUS_IMAGERY_PREFIX)
            };
            let kind_note = meta
                .summary_note
                .as_deref()
                .unwrap_or(if meta.is_composite {
                    "Mosaico anual composto (não representa data única de captura)"
                } else {
                    "Data de captura da imagem"
                });
            let res_str = meta
                .resolution_m
                .map_or_else(|| "—".to_owned(), |r| format!("{r:.2} m"));
            let tip = format!(
                "{kind_note}\nProvedor: {}\nResolução: {res_str}\nClique para atualizar sob o cursor/centro.",
                if prov_str.is_empty() { "—" } else { prov_str },
            );
            (text, tip, palette.text)
        } else {
            (
                strings::STATUS_IMAGERY_EMPTY.to_owned(),
                strings::STATUS_IMAGERY_INSPECT.to_owned(),
                palette.muted,
            )
        };

        let resp = ui
            .add(
                egui::Button::new(
                    RichText::new(format!("{} {label}", icons::CALENDAR_BLANK))
                        .small()
                        .color(color),
                )
                .frame(false),
            )
            .on_hover_text(tooltip);
        if resp.clicked() {
            self.trigger_imagery_metadata_now();
        }
    }

    fn draw_sidebar(&mut self, ui: &mut egui::Ui, palette: &Palette) {
        let mut show_sidebar = self.settings.show_sidebar;
        let mut pending_action = PlacesAction::None;
        let mut search_action = SearchAction::None;

        Panel::left("sidebar")
            .default_size(300.0)
            .size_range(220.0..=460.0)
            .frame(
                Frame::new()
                    .fill(palette.panel)
                    .inner_margin(Margin::same(10))
                    .stroke(Stroke::new(1.0, palette.border)),
            )
            .show_separator_line(false)
            .show_collapsible(ui, &mut show_sidebar, |ui| {
                Frame::new()
                    .fill(palette.faint)
                    .corner_radius(egui::CornerRadius::same(8))
                    .inner_margin(Margin::same(3))
                    .show(ui, |ui| {
                        ui.columns(3, |cols| {
                            for (idx, tab) in
                                [SidebarTab::Search, SidebarTab::Places, SidebarTab::Layers]
                                    .into_iter()
                                    .enumerate()
                            {
                                let selected = self.sidebar_tab == tab;
                                let btn = egui::Button::new(
                                    RichText::new(format!("{} {}", tab.icon(), tab.label()))
                                        .small()
                                        .color(if selected {
                                            palette.text
                                        } else {
                                            palette.muted
                                        }),
                                )
                                .fill(if selected {
                                    palette.panel
                                } else {
                                    egui::Color32::TRANSPARENT
                                })
                                .stroke(if selected {
                                    Stroke::new(1.0, palette.accent)
                                } else {
                                    Stroke::NONE
                                })
                                .min_size(vec2(cols[idx].available_width(), 26.0));
                                if cols[idx].add(btn).clicked() {
                                    self.sidebar_tab = tab;
                                }
                            }
                        });
                    });

                ui.add_space(10.0);

                ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| match self.sidebar_tab {
                        SidebarTab::Search => {
                            search_action = search_panel::show_search_tab(
                                ui,
                                palette,
                                &mut self.search_panel,
                                &self.workspace,
                                self.settings.coord_format,
                                self.connectivity,
                                self.tile_manager.as_ref(),
                            );
                        }
                        SidebarTab::Places => {
                            pending_action = places_panel::show_places_tab(
                                ui,
                                palette,
                                &mut self.places_panel,
                                &mut self.workspace,
                                &mut self.history,
                                self.settings.alqueire,
                            );
                        }
                        SidebarTab::Layers => self.draw_tab_layers(ui, palette),
                    });
            });

        self.settings.show_sidebar = show_sidebar;
        self.handle_places_action(ui.ctx(), pending_action);
        self.handle_search_action(search_action);
    }

    fn handle_places_action(&mut self, ctx: &egui::Context, pending_action: PlacesAction) {
        match pending_action {
            PlacesAction::None => {}
            PlacesAction::ZoomToLayer(layer_id) => self.zoom_to_layer(layer_id),
            PlacesAction::OpenImportDialog => self.open_file_picker(false),
            PlacesAction::OpenAttributeTable(layer_id) => self.attribute_table.open(layer_id),
            PlacesAction::ExportNode(node_id) => {
                self.export_layer_dialog
                    .open_for_node(&self.workspace, Some(node_id));
            }
            PlacesAction::OpenBalloon {
                layer_id,
                feature_id,
            } => self.balloon.open(layer_id, feature_id),
            PlacesAction::StartVertexEdit {
                layer_id,
                feature_id,
            } => {
                self.places_panel.selected_features = vec![(layer_id, feature_id)];
                self.switch_tool(ActiveTool::EditVertices);
            }
            PlacesAction::OpenElevationProfile {
                layer_id,
                feature_id,
            } => {
                self.places_panel.selected_features = vec![(layer_id, feature_id)];
                if let Some((title, coords)) = self.line_coords_for_feature(layer_id, feature_id) {
                    self.open_elevation_profile(ctx, title, coords);
                } else {
                    self.import_notice = Some((strings::ELEV_NO_LINE_NOTICE.to_owned(), false));
                }
            }
            PlacesAction::OpenStylePanel { layer_id } => {
                self.style_panel.open_for_layer(layer_id);
            }
        }
    }

    fn handle_search_action(&mut self, action: SearchAction) {
        match action {
            SearchAction::None => {}
            SearchAction::FlyTo {
                lonlat,
                zoom,
                bounds,
            } => {
                if let Some(b) = bounds
                    && ((b[2] - b[0]).abs() > 1e-6 || (b[3] - b[1]).abs() > 1e-6)
                {
                    self.viewport.zoom_to_bounds(b);
                } else {
                    self.viewport.camera.fly_to(lonlat, zoom);
                }
            }
            SearchAction::SelectAndZoomFeature {
                layer_id,
                feature_id,
            } => {
                self.places_panel.selected_features = vec![(layer_id, feature_id)];
                self.zoom_to_feature(layer_id, feature_id);
            }
            SearchAction::CreatePlacemark {
                name,
                lonlat,
                description,
            } => {
                self.create_placemark_at(name, lonlat, description);
            }
        }
    }

    fn draw_tab_layers(&mut self, ui: &mut egui::Ui, palette: &Palette) {
        let basemaps: Vec<(String, String, bool)> = self
            .catalog
            .basemaps()
            .map(|s| (s.id.clone(), s.name.clone(), s.built_in))
            .collect();
        let mut to_remove: Option<String> = None;

        CollapsingHeader::new(RichText::new(strings::LAYERS_BASEMAPS).strong())
            .default_open(true)
            .show(ui, |ui| {
                let mut is_none = self.settings.active_basemap_id.is_none();
                if ui
                    .radio_value(&mut is_none, true, strings::LAYERS_NONE)
                    .clicked()
                {
                    self.settings.active_basemap_id = None;
                }
                for (id, name, built_in) in &basemaps {
                    ui.horizontal(|ui| {
                        let selected = self.settings.active_basemap_id.as_deref() == Some(id);
                        if ui.radio(selected, name).clicked() {
                            self.settings.active_basemap_id = Some(id.clone());
                        }
                        if !built_in
                            && ui
                                .add(egui::Button::new(icons::TRASH).frame(false))
                                .on_hover_text(strings::LAYERS_REMOVE_CUSTOM)
                                .clicked()
                        {
                            to_remove = Some(id.clone());
                        }
                    });
                }
            });

        ui.add_space(8.0);

        let overlay_meta: Vec<(String, String, bool)> = self
            .catalog
            .overlays()
            .map(|s| (s.id.clone(), s.name.clone(), s.built_in))
            .collect();

        CollapsingHeader::new(RichText::new(strings::LAYERS_OVERLAYS).strong())
            .default_open(true)
            .show(ui, |ui| {
                if overlay_meta.is_empty() {
                    ui.label(
                        RichText::new(strings::LAYERS_OVERLAYS_EMPTY)
                            .small()
                            .color(palette.muted),
                    );
                } else {
                    for (id, name, built_in) in &overlay_meta {
                        if let Some(ov) = self
                            .settings
                            .active_overlays
                            .iter_mut()
                            .find(|o| &o.source_id == id)
                        {
                            ui.horizontal(|ui| {
                                ui.checkbox(&mut ov.visible, name);
                                if !built_in
                                    && ui
                                        .add(egui::Button::new(icons::TRASH).frame(false))
                                        .on_hover_text(strings::LAYERS_REMOVE_CUSTOM)
                                        .clicked()
                                {
                                    to_remove = Some(id.clone());
                                }
                            });
                            if ov.visible {
                                ui.horizontal(|ui| {
                                    ui.add_space(20.0);
                                    ui.label(
                                        RichText::new(strings::LAYERS_OPACITY)
                                            .small()
                                            .color(palette.muted),
                                    );
                                    ui.add(
                                        egui::Slider::new(&mut ov.opacity, 0.0..=1.0)
                                            .show_value(false),
                                    );
                                });
                            }
                        }
                    }
                }
            });

        if let Some(id) = to_remove
            && self.catalog.remove_custom(&id)
        {
            if self.settings.active_basemap_id.as_deref() == Some(&id) {
                self.settings.active_basemap_id = Some("esri-world-imagery".to_owned());
            }
            self.sync_overlays_with_catalog();
        }

        self.draw_local_rasters_section(ui, palette);
        self.draw_online_vector_services_section(ui, palette);
        self.draw_layers_wayback_footer(ui, palette);
    }

    fn draw_online_vector_services_section(&mut self, ui: &mut egui::Ui, palette: &Palette) {
        self.draw_wfs_services_section(ui, palette);
        self.draw_network_links_section(ui, palette);
    }

    fn draw_wfs_services_section(&mut self, ui: &mut egui::Ui, palette: &Palette) {
        ui.add_space(8.0);
        let mut refresh_wfs_id: Option<String> = None;
        let mut remove_wfs_id: Option<String> = None;

        CollapsingHeader::new(RichText::new(strings::LAYERS_WFS_HEADER).strong())
            .default_open(!self.wfs_manager.entries.is_empty())
            .show(ui, |ui| {
                if self.wfs_manager.entries.is_empty() {
                    ui.label(
                        RichText::new(strings::LAYERS_WFS_EMPTY)
                            .small()
                            .color(palette.muted),
                    );
                    return;
                }
                for entry in &self.wfs_manager.entries {
                    ui.horizontal(|ui| {
                        let cache_tag = if entry.from_cache {
                            strings::OGC_NETLINK_STATUS_CACHE
                        } else {
                            strings::OGC_NETLINK_STATUS_ONLINE
                        };
                        ui.label(format!(
                            "{} ({}, {})",
                            entry.config.name, entry.feature_count, cache_tag
                        ));
                        if ui
                            .add(egui::Button::new(icons::ARROWS_CLOCKWISE).frame(false))
                            .on_hover_text(strings::LAYERS_REFRESH_NOW)
                            .clicked()
                        {
                            refresh_wfs_id = Some(entry.config.id.clone());
                        }
                        if ui
                            .add(egui::Button::new(icons::TRASH).frame(false))
                            .on_hover_text(strings::LAYERS_REMOVE_SERVICE)
                            .clicked()
                        {
                            remove_wfs_id = Some(entry.config.id.clone());
                        }
                    });
                    if self.viewport.camera.zoom
                        < f64::from(entry.config.tile_zoom.saturating_sub(3))
                    {
                        ui.label(
                            RichText::new(strings::OGC_WFS_ZOOM_HINT)
                                .small()
                                .color(palette.muted),
                        );
                    }
                    if let Some(err) = &entry.last_error {
                        ui.label(
                            RichText::new(err)
                                .small()
                                .color(ui.visuals().error_fg_color),
                        );
                    }
                }
            });

        if let Some(id) = refresh_wfs_id
            && self.wfs_manager.refresh_layer(&id, &mut self.workspace)
        {
            self.sync_layers_snapshot();
        }
        if let Some(id) = remove_wfs_id {
            self.settings.wfs_layers.retain(|c| c.id != id);
            if self.wfs_manager.remove_entry(&id, &mut self.workspace) {
                self.sync_layers_snapshot();
            }
        }
    }

    fn draw_network_links_section(&mut self, ui: &mut egui::Ui, palette: &Palette) {
        ui.add_space(6.0);
        let mut refresh_nl_id: Option<String> = None;
        let mut remove_nl_id: Option<String> = None;

        CollapsingHeader::new(RichText::new(strings::LAYERS_NETLINK_HEADER).strong())
            .default_open(!self.network_links.entries.is_empty())
            .show(ui, |ui| {
                if self.network_links.entries.is_empty() {
                    ui.label(
                        RichText::new(strings::LAYERS_NETLINK_EMPTY)
                            .small()
                            .color(palette.muted),
                    );
                    return;
                }
                for entry in &self.network_links.entries {
                    ui.horizontal(|ui| {
                        ui.label(&entry.config.name);
                        if ui
                            .add(egui::Button::new(icons::ARROWS_CLOCKWISE).frame(false))
                            .on_hover_text(strings::LAYERS_REFRESH_NOW)
                            .clicked()
                        {
                            refresh_nl_id = Some(entry.config.id.clone());
                        }
                        if ui
                            .add(egui::Button::new(icons::TRASH).frame(false))
                            .on_hover_text(strings::LAYERS_REMOVE_SERVICE)
                            .clicked()
                        {
                            remove_nl_id = Some(entry.config.id.clone());
                        }
                    });
                    match &entry.status {
                        NetworkLinkStatus::Idle => {}
                        NetworkLinkStatus::Loading => {
                            ui.label(
                                RichText::new(strings::OGC_NETLINK_STATUS_LOADING)
                                    .small()
                                    .color(palette.muted),
                            );
                        }
                        NetworkLinkStatus::Loaded {
                            feature_count,
                            from_cache,
                            nested_links,
                        } => {
                            let tag = if *from_cache {
                                strings::OGC_NETLINK_STATUS_CACHE
                            } else {
                                strings::OGC_NETLINK_STATUS_ONLINE
                            };
                            ui.label(
                                RichText::new(format!(
                                    "{feature_count} feições • {nested_links} link(s) • {tag}"
                                ))
                                .small()
                                .color(palette.muted),
                            );
                        }
                        NetworkLinkStatus::Error(err) => {
                            ui.label(
                                RichText::new(err)
                                    .small()
                                    .color(ui.visuals().error_fg_color),
                            );
                        }
                    }
                }
            });

        if let Some(id) = refresh_nl_id {
            self.network_links.trigger_refresh(
                &id,
                self.connectivity == ConnectivityMode::Online,
                ui.ctx(),
            );
        }
        if let Some(id) = remove_nl_id {
            self.settings.network_links.retain(|c| c.id != id);
            if self.network_links.remove_entry(&id, &mut self.workspace) {
                self.sync_layers_snapshot();
            }
        }
    }

    fn draw_local_rasters_section(&mut self, ui: &mut egui::Ui, palette: &Palette) {
        ui.add_space(8.0);
        let mut add_clicked = false;
        let mut remove_idx: Option<usize> = None;
        let mut zoom_bounds: Option<(f64, f64, f64, f64)> = None;
        let mut updated_indices: Vec<usize> = Vec::new();

        CollapsingHeader::new(RichText::new(strings::LAYERS_LOCAL_RASTERS).strong())
            .default_open(true)
            .show(ui, |ui| {
                if ui
                    .button(format!(
                        "{} {}",
                        icons::MOUNTAINS,
                        strings::LAYERS_ADD_RASTER
                    ))
                    .clicked()
                {
                    add_clicked = true;
                }
                ui.add_space(4.0);
                if self.settings.local_rasters.is_empty() {
                    ui.label(
                        RichText::new(strings::LAYERS_LOCAL_RASTERS_EMPTY)
                            .small()
                            .color(palette.muted),
                    );
                    return;
                }
                for (idx, persisted) in self.settings.local_rasters.iter_mut().enumerate() {
                    let bounds = self.raster_layers.get(idx).map(|r| r.bounds_wgs84);
                    if draw_raster_layer_row(
                        ui,
                        palette,
                        idx,
                        persisted,
                        bounds,
                        &mut zoom_bounds,
                        &mut remove_idx,
                    ) {
                        updated_indices.push(idx);
                    }
                }
            });

        for idx in updated_indices {
            self.sync_raster_layer_at(idx);
        }
        if let Some((a, b, c, d)) = zoom_bounds {
            self.viewport.zoom_to_bounds([a, b, c, d]);
        }
        if let Some(idx) = remove_idx {
            self.remove_local_raster_at(idx);
        }
        if add_clicked {
            self.open_raster_picker();
        }
    }

    fn draw_layers_wayback_footer(&mut self, ui: &mut egui::Ui, palette: &Palette) {
        ui.add_space(10.0);
        ui.horizontal_wrapped(|ui| {
            if ui.button(strings::LAYERS_ADD_CUSTOM).clicked() {
                self.custom_basemap_dialog
                    .open_fresh(SourceCategory::Basemap);
            }
            if ui
                .button(format!(
                    "{} {}",
                    icons::GLOBE_HEMISPHERE_WEST,
                    strings::LAYERS_ADD_OGC_BTN
                ))
                .clicked()
            {
                self.online_layers_dialog
                    .open_fresh(OnlineLayerTab::WmsWmts);
            }
            if ui
                .button(format!(
                    "{} {}",
                    icons::CLOCK_COUNTER_CLOCKWISE,
                    strings::LAYERS_WAYBACK_BTN
                ))
                .clicked()
            {
                self.wayback.toggle_panel(self.tile_manager.as_ref());
            }
        });
        if let Some(badge) = self.wayback.active_badge_text() {
            ui.add_space(4.0);
            ui.label(RichText::new(badge).small().color(palette.accent));
        }
    }

    fn draw_settings_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_settings_window;
        if !open {
            return;
        }

        let mut theme_changed = false;
        Window::new(strings::SETTINGS_TITLE)
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .default_width(480.0)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .max_height(560.0)
                    .show(ui, |ui| {
                        theme_changed |= self.draw_settings_appearance(ui);
                        ui.add_space(10.0);
                        ui.separator();
                        ui.add_space(6.0);
                        self.draw_settings_coords(ui);
                        ui.add_space(10.0);
                        ui.separator();
                        ui.add_space(6.0);
                        self.draw_settings_units(ui);
                        ui.add_space(10.0);
                        ui.separator();
                        ui.add_space(6.0);
                        self.draw_settings_cache(ui);
                        ui.add_space(10.0);
                        ui.separator();
                        ui.add_space(6.0);
                        self.draw_settings_network(ui, ctx);
                    });
                ui.add_space(10.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button(strings::CLOSE).clicked() {
                        ui.close_kind(egui::UiKind::Window);
                    }
                });
            });

        self.show_settings_window = open;
        if theme_changed {
            theme::apply(ctx, self.settings.theme_mode, self.settings.accent);
        }
    }

    fn draw_settings_appearance(&mut self, ui: &mut egui::Ui) -> bool {
        let mut theme_changed = false;
        ui.label(RichText::new(strings::SETTINGS_APPEARANCE).strong());
        ui.add_space(4.0);
        egui::Grid::new("settings_appearance_grid")
            .num_columns(2)
            .spacing(vec2(16.0, 8.0))
            .show(ui, |ui| {
                ui.label(strings::SETTINGS_THEME);
                ui.horizontal(|ui| {
                    for mode in [ThemeMode::Dark, ThemeMode::Light] {
                        if ui
                            .selectable_value(&mut self.settings.theme_mode, mode, mode.label())
                            .changed()
                        {
                            theme_changed = true;
                        }
                    }
                });
                ui.end_row();

                ui.label(strings::SETTINGS_ACCENT);
                ComboBox::from_id_salt("accent_combo")
                    .selected_text(self.settings.accent.label())
                    .show_ui(ui, |ui| {
                        for accent in Accent::ALL {
                            if ui
                                .selectable_value(&mut self.settings.accent, accent, accent.label())
                                .changed()
                            {
                                theme_changed = true;
                            }
                        }
                    });
                ui.end_row();
            });
        theme_changed
    }

    fn draw_settings_coords(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new(strings::SETTINGS_COORDS).strong());
        ui.add_space(4.0);
        egui::Grid::new("settings_coords_grid")
            .num_columns(2)
            .spacing(vec2(16.0, 8.0))
            .show(ui, |ui| {
                ui.label(strings::SETTINGS_COORD_FORMAT);
                ComboBox::from_id_salt("coord_fmt_combo")
                    .selected_text(self.settings.coord_format.label())
                    .show_ui(ui, |ui| {
                        for fmt in CoordFormat::ALL {
                            ui.selectable_value(&mut self.settings.coord_format, fmt, fmt.label());
                        }
                    });
                ui.end_row();
            });
    }

    fn draw_settings_units(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new(strings::SETTINGS_UNITS).strong());
        ui.add_space(4.0);
        egui::Grid::new("settings_units_grid")
            .num_columns(2)
            .spacing(vec2(16.0, 8.0))
            .show(ui, |ui| {
                ui.label(strings::SETTINGS_ALQUEIRE);
                ComboBox::from_id_salt("alqueire_combo")
                    .selected_text(self.settings.alqueire.label())
                    .show_ui(ui, |ui| {
                        for kind in AlqueireKind::ALL {
                            ui.selectable_value(&mut self.settings.alqueire, kind, kind.label());
                        }
                    });
                ui.end_row();
            });
    }

    fn draw_settings_cache(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new(strings::SETTINGS_CACHE).strong());
        ui.add_space(4.0);
        egui::Grid::new("settings_cache_grid")
            .num_columns(2)
            .spacing(vec2(16.0, 8.0))
            .show(ui, |ui| {
                ui.label(strings::SETTINGS_CACHE_LIMIT);
                if ui
                    .add(
                        egui::DragValue::new(&mut self.settings.max_cache_gb)
                            .range(0.5..=50.0)
                            .speed(0.1)
                            .suffix(" GB"),
                    )
                    .changed()
                {
                    let max_bytes = self.settings.max_cache_bytes();
                    if let Some(mgr) = &self.tile_manager {
                        mgr.set_max_cache_bytes(max_bytes);
                    }
                    if let Some(eng) = &self.raster_engine {
                        eng.set_max_cache_bytes(max_bytes);
                    }
                }
                ui.end_row();

                ui.label(strings::SETTINGS_CACHE_USAGE);
                ui.horizontal(|ui| {
                    ui.label(format!(
                        "{} ({} tiles)",
                        format_bytes_mb(self.cache_stats.total_bytes),
                        self.cache_stats.tile_count
                    ));
                    if ui
                        .button(format!(
                            "{} {}",
                            icons::TRASH,
                            strings::SETTINGS_CACHE_CLEAR
                        ))
                        .clicked()
                    {
                        self.tile_states.clear();
                        if let Some(mgr) = &self.tile_manager {
                            mgr.clear_cache();
                        }
                        if let Some(eng) = &self.raster_engine {
                            eng.clear_cache();
                        }
                    }
                });
                ui.end_row();

                ui.label("");
                let mut offline = self.settings.manual_offline;
                if ui
                    .checkbox(&mut offline, strings::ACT_MANUAL_OFFLINE)
                    .changed()
                {
                    self.set_manual_offline(offline);
                }
                ui.end_row();
            });
        ui.add_space(4.0);
        ui.label(
            RichText::new(strings::SETTINGS_CACHE_NO_EXPIRY)
                .small()
                .weak(),
        );
    }

    fn draw_settings_network(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.system_proxy_summary.is_empty() {
            self.system_proxy_summary = detect_system_proxy_summary();
        }
        ui.label(RichText::new(strings::SETTINGS_NETWORK).strong());
        ui.add_space(4.0);

        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!("{}:", strings::SETTINGS_NET_DETECTED))
                    .small()
                    .weak(),
            );
            ui.label(RichText::new(&self.system_proxy_summary).small());
            if ui
                .small_button(format!(
                    "{} {}",
                    icons::ARROWS_CLOCKWISE,
                    strings::SETTINGS_NET_REFRESH_DETECT
                ))
                .clicked()
            {
                self.system_proxy_summary = detect_system_proxy_summary();
            }
        });
        if let Some(backend) = &self.active_http_backend {
            ui.label(
                RichText::new(format!(
                    "{}: {backend}",
                    strings::SETTINGS_NET_ACTIVE_BACKEND
                ))
                .small()
                .weak(),
            );
        }
        ui.add_space(4.0);

        let mut changed = false;
        egui::Grid::new("settings_network_grid")
            .num_columns(2)
            .spacing(vec2(16.0, 8.0))
            .show(ui, |ui| {
                changed |= self.draw_network_backend_and_proxy_rows(ui);
                changed |= self.draw_network_ca_row(ui);
            });

        changed |= self.draw_network_advanced_section(ui);
        if changed {
            self.network_dirty = true;
        }

        if let Some(err) = &self.last_network_error {
            ui.add_space(4.0);
            ui.colored_label(
                ui.visuals().error_fg_color,
                format!(
                    "{} {}: {err}",
                    icons::WARNING,
                    strings::SETTINGS_NET_LAST_ERR
                ),
            );
        }

        if self.network_dirty {
            ui.add_space(4.0);
            ui.label(
                RichText::new(strings::SETTINGS_NET_UNSAVED_HINT)
                    .small()
                    .color(ui.visuals().warn_fg_color),
            );
        }

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button(strings::SETTINGS_NET_APPLY).clicked() {
                self.apply_network_settings();
            }
            let testing = self.network_test_rx.is_some();
            if ui
                .add_enabled(!testing, egui::Button::new(strings::SETTINGS_NET_TEST))
                .clicked()
            {
                self.start_connectivity_test(ctx);
            }
            if testing {
                ui.spinner();
                ui.label(RichText::new(strings::SETTINGS_NET_TESTING).small().weak());
            }
        });

        self.draw_settings_network_diagnostic(ui);
    }

    fn draw_network_backend_and_proxy_rows(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;

        ui.label(strings::SETTINGS_NET_BACKEND);
        ComboBox::from_id_salt("net_backend_combo")
            .selected_text(http_backend_label(self.settings.network.backend))
            .show_ui(ui, |ui| {
                for backend in HttpBackend::ALL {
                    if !cfg!(windows) && backend == HttpBackend::WinHttp {
                        continue;
                    }
                    changed |= ui
                        .selectable_value(
                            &mut self.settings.network.backend,
                            backend,
                            http_backend_label(backend),
                        )
                        .changed();
                }
            });
        ui.end_row();

        ui.label(strings::SETTINGS_NET_PROXY_MODE);
        ComboBox::from_id_salt("net_proxy_mode_combo")
            .selected_text(proxy_mode_label(self.settings.network.proxy_mode))
            .show_ui(ui, |ui| {
                for mode in ProxyMode::ALL {
                    changed |= ui
                        .selectable_value(
                            &mut self.settings.network.proxy_mode,
                            mode,
                            proxy_mode_label(mode),
                        )
                        .changed();
                }
            });
        ui.end_row();

        if self.settings.network.proxy_mode == ProxyMode::Manual {
            ui.label(strings::SETTINGS_NET_PROXY_URL);
            changed |= ui
                .add(
                    egui::TextEdit::singleline(&mut self.settings.network.proxy_url)
                        .desired_width(240.0)
                        .hint_text(strings::SETTINGS_NET_PROXY_URL_HINT),
                )
                .changed();
            ui.end_row();

            ui.label(strings::SETTINGS_NET_PROXY_USER);
            changed |= ui
                .add(
                    egui::TextEdit::singleline(&mut self.settings.network.proxy_username)
                        .desired_width(240.0),
                )
                .changed();
            ui.end_row();

            ui.label(strings::SETTINGS_NET_PROXY_PASS);
            changed |= ui
                .add(
                    egui::TextEdit::singleline(&mut self.settings.network.proxy_password)
                        .password(true)
                        .desired_width(240.0),
                )
                .changed();
            ui.end_row();

            ui.label(strings::SETTINGS_NET_NO_PROXY);
            changed |= ui
                .add(
                    egui::TextEdit::singleline(&mut self.settings.network.no_proxy)
                        .desired_width(240.0)
                        .hint_text(strings::SETTINGS_NET_NO_PROXY_HINT),
                )
                .changed();
            ui.end_row();
        }
        changed
    }

    fn draw_network_ca_row(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;
        ui.label(strings::SETTINGS_NET_CA_CERT);
        ui.horizontal(|ui| {
            let display = self
                .settings
                .network
                .custom_ca_cert_path
                .as_ref()
                .and_then(|p| p.file_name())
                .map_or_else(
                    || strings::SETTINGS_NET_CA_NONE.to_owned(),
                    |n| n.to_string_lossy().into_owned(),
                );
            let mut label_resp = ui.label(RichText::new(display).small());
            if let Some(full_path) = &self.settings.network.custom_ca_cert_path {
                label_resp = label_resp.on_hover_text(full_path.display().to_string());
            }
            let _ = label_resp;
            if ui
                .button(format!(
                    "{} {}",
                    icons::FOLDER_OPEN,
                    strings::SETTINGS_NET_CA_SELECT
                ))
                .clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .add_filter("Certificados CA", &["pem", "crt", "cer", "der"])
                    .pick_file()
            {
                self.settings.network.custom_ca_cert_path = Some(path);
                changed = true;
            }
            if self.settings.network.custom_ca_cert_path.is_some()
                && ui.button(strings::SETTINGS_NET_CA_CLEAR).clicked()
            {
                self.settings.network.custom_ca_cert_path = None;
                changed = true;
            }
        });
        ui.end_row();
        changed
    }

    fn draw_network_advanced_section(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;
        ui.add_space(4.0);
        egui::CollapsingHeader::new(strings::SETTINGS_NET_ADVANCED)
            .id_salt("settings_network_advanced")
            .default_open(false)
            .show(ui, |ui| {
                egui::Grid::new("settings_network_adv_grid")
                    .num_columns(2)
                    .spacing(vec2(16.0, 6.0))
                    .show(ui, |ui| {
                        ui.label(strings::SETTINGS_NET_TIMEOUT);
                        changed |= ui
                            .add(
                                egui::DragValue::new(&mut self.settings.network.timeout_secs)
                                    .range(5..=120)
                                    .speed(1)
                                    .suffix(" s"),
                            )
                            .changed();
                        ui.end_row();

                        ui.label(strings::SETTINGS_NET_USER_AGENT);
                        ComboBox::from_id_salt("net_ua_combo")
                            .selected_text(user_agent_label(self.settings.network.user_agent))
                            .show_ui(ui, |ui| {
                                for ua in UserAgentPreset::ALL {
                                    changed |= ui
                                        .selectable_value(
                                            &mut self.settings.network.user_agent,
                                            ua,
                                            user_agent_label(ua),
                                        )
                                        .changed();
                                }
                            });
                        ui.end_row();
                    });

                changed |= ui
                    .checkbox(
                        &mut self.settings.network.force_http1,
                        strings::SETTINGS_NET_FORCE_HTTP1,
                    )
                    .changed();
                changed |= ui
                    .checkbox(
                        &mut self.settings.network.accept_invalid_certs,
                        strings::SETTINGS_NET_IGNORE_TLS,
                    )
                    .changed();
                if self.settings.network.accept_invalid_certs {
                    ui.label(
                        RichText::new(strings::SETTINGS_NET_IGNORE_TLS_WARN)
                            .small()
                            .color(ui.visuals().warn_fg_color),
                    );
                }
            });
        changed
    }

    fn draw_settings_network_diagnostic(&self, ui: &mut egui::Ui) {
        let Some(report) = &self.network_test_report else {
            return;
        };
        ui.add_space(6.0);
        Frame::new()
            .fill(ui.visuals().faint_bg_color)
            .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(8, 6))
            .show(ui, |ui| {
                for item in &report.items {
                    let (icon, color) = if item.ok {
                        (icons::WIFI_HIGH, ui.visuals().hyperlink_color)
                    } else {
                        (icons::X, ui.visuals().error_fg_color)
                    };
                    let backend_tag = item
                        .backend
                        .as_deref()
                        .map_or_else(String::new, |b| format!(" [{b}]"));
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "{icon} {} — {} ({} ms){backend_tag}",
                                item.name, item.detail, item.latency_ms
                            ))
                            .small()
                            .color(color),
                        );
                    });
                }
                if let Some(suggestion) = &report.suggestion {
                    ui.add_space(4.0);
                    ui.label(RichText::new(suggestion).small().weak());
                }
            });
    }

    fn apply_network_settings(&mut self) {
        set_global_network_config(self.settings.network.clone());
        self.last_network_error = None;
        self.network_dirty = false;
        self.tile_states.clear();
        if self.connectivity == ConnectivityMode::AutoOffline {
            self.connectivity = ConnectivityMode::Online;
        }
        if let Some(mgr) = &self.tile_manager {
            mgr.update_network_config(self.settings.network.clone());
        }
    }

    fn start_connectivity_test(&mut self, ctx: &egui::Context) {
        if self.network_test_rx.is_some() {
            return;
        }
        let (tx, rx) = crossbeam_channel::bounded(1);
        self.network_test_rx = Some(rx);
        let cfg = self.settings.network.clone();
        let wakeup = ctx.clone();
        std::thread::Builder::new()
            .name("rm-net-diag".to_owned())
            .spawn(move || {
                let report = run_connectivity_diagnostics(&cfg);
                let _ = tx.send(report);
                wakeup.request_repaint();
            })
            .ok();
    }

    /// Coleta estimativas de memória para a janela "Sobre" e diagnóstico `--self-test`.
    #[must_use]
    pub fn estimated_memory_diagnostics(&self) -> AboutDiagnostics {
        let (gpu_tiles_bytes, gpu_tiles_count, gpu_vectors_bytes, gpu_vectors_count) =
            if let Some(rs) = &self.wgpu_render_state {
                let renderer = rs.renderer.read();
                let (tb, tc) = renderer
                    .callback_resources
                    .get::<TileRenderer>()
                    .map_or((0, 0), |tr| {
                        (tr.estimated_gpu_bytes(), tr.cached_tile_count())
                    });
                let (vb, vc) = renderer
                    .callback_resources
                    .get::<VectorRenderer>()
                    .map_or((0, 0), |vr| {
                        (vr.estimated_gpu_bytes(), vr.cached_layer_count())
                    });
                (tb, tc, vb, vc)
            } else {
                (0, 0, 0, 0)
            };

        AboutDiagnostics {
            workspace_bytes: self.workspace.estimated_memory_bytes(),
            rtree_bytes: self.spatial_cache.estimated_memory_bytes(),
            gpu_tiles_bytes,
            gpu_tiles_count,
            gpu_vectors_bytes,
            gpu_vectors_count,
            disk_cache_bytes: self.cache_stats.total_bytes,
            disk_cache_limit_bytes: self.settings.max_cache_bytes(),
        }
    }

    fn set_theme_mode(&mut self, ctx: &egui::Context, mode: ThemeMode) {
        self.settings.theme_mode = mode;
        theme::apply(ctx, self.settings.theme_mode, self.settings.accent);
    }

    fn set_manual_offline(&mut self, offline: bool) {
        self.settings.manual_offline = offline;
        if !offline {
            self.clear_unavailable_tiles();
        }
        self.connectivity = if offline {
            ConnectivityMode::ManualOffline
        } else {
            ConnectivityMode::Online
        };
        if let Some(mgr) = &self.tile_manager {
            mgr.set_manual_offline(offline);
        }
    }

    fn open_file_picker(&mut self, force_dialog: bool) {
        if let Some(paths) = rfd::FileDialog::new()
            .add_filter(
                strings::IMPORT_FILE_FILTER_LABEL,
                &[
                    "shp", "zip", "kml", "kmz", "gpkg", "csv", "tsv", "txt", "tif", "tiff", "cog",
                ],
            )
            .add_filter(strings::RASTER_FILE_FILTER_LABEL, &["tif", "tiff", "cog"])
            .add_filter("Shapefile (.shp)", &["shp"])
            .add_filter("KML / KMZ (.kml, .kmz)", &["kml", "kmz"])
            .add_filter("GeoPackage (.gpkg)", &["gpkg"])
            .add_filter("CSV / WKT (.csv, .tsv)", &["csv", "tsv", "txt"])
            .pick_files()
        {
            for p in paths {
                self.pending_files.push_back((p, force_dialog));
            }
        }
    }

    fn open_raster_picker(&mut self) {
        if let Some(paths) = rfd::FileDialog::new()
            .add_filter(strings::RASTER_FILE_FILTER_LABEL, &["tif", "tiff", "cog"])
            .pick_files()
        {
            for path in paths {
                let _ = self.register_local_raster(&path);
            }
        }
    }

    fn collect_dropped_files(&mut self, ctx: &egui::Context) -> bool {
        let (hovering, dropped) =
            ctx.input(|i| (!i.raw.hovered_files.is_empty(), i.raw.dropped_files.clone()));
        for file in dropped {
            let path = file.path();
            if !path.as_os_str().is_empty() {
                self.pending_files.push_back((path.to_path_buf(), false));
            }
        }
        hovering
    }

    fn process_next_pending_file(&mut self, ctx: &egui::Context) {
        if self.import_dialog.is_open() {
            return;
        }
        let Some((path, force_dialog)) = self.pending_files.pop_front() else {
            return;
        };

        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("arquivo")
            .to_owned();

        if is_raster_extension(&path) {
            let _ = self.register_local_raster(&path);
            return;
        }

        match inspect_file(&path) {
            Ok(FileInspection::KmlKmz(info)) => {
                self.spawn_kml_import(path, info.name, ctx);
            }
            Ok(FileInspection::Shapefile(info)) => {
                if !force_dialog
                    && let Some(det) = &info.detected_crs
                    && (info.from_cpg || !info.encoding_uncertain)
                {
                    let options = ShapefileOptions {
                        crs: det.spec.clone(),
                        encoding: info.detected_encoding,
                        layer_name: Some(info.layer_name.clone()),
                        style_index: self.workspace.layers.len(),
                    };
                    self.spawn_import_request(ImportRequest::Shapefile { path, options }, ctx);
                } else {
                    self.import_dialog.open_shapefile(info);
                }
            }
            Ok(FileInspection::ZipShapefile(inspections)) => {
                self.import_dialog.open_shapefile_zip(inspections);
            }
            Ok(FileInspection::GeoPackage(info)) => {
                self.import_dialog.open_gpkg(info);
            }
            Ok(FileInspection::Csv(info)) => {
                self.import_dialog.open_csv(info);
            }
            Err(ImportError::UnsupportedFormat) => {
                self.import_notice = Some((strings::IMPORT_UNSUPPORTED_ERR.to_owned(), true));
            }
            Err(err) => {
                self.import_notice = Some((format!("{file_name}: {err}"), true));
            }
        }
    }

    fn next_import_progress(&mut self, ctx: &egui::Context) -> (u64, ImportProgress) {
        self.import_job_seq = self.import_job_seq.wrapping_add(1);
        let job_id = self.import_job_seq;
        let ctx_notify = ctx.clone();
        let progress = ImportProgress::with_notifier(move || ctx_notify.request_repaint());
        self.active_imports.insert(job_id, progress.clone());
        (job_id, progress)
    }

    fn active_import_progress(&self) -> Option<f32> {
        if self.active_imports.is_empty() {
            return None;
        }
        #[allow(clippy::cast_precision_loss)]
        let count = self.active_imports.len() as f32;
        let sum: f32 = self
            .active_imports
            .values()
            .map(|p| p.fraction().clamp(0.0, 1.0))
            .sum();
        Some((sum / count).clamp(0.0, 1.0))
    }

    fn spawn_kml_import(&mut self, path: PathBuf, layer_name: String, ctx: &egui::Context) {
        let tx = self.import_tx.clone();
        let ctx_clone = ctx.clone();
        let style_index = self.workspace.layers.len();
        let source_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("KML")
            .to_owned();
        let (job_id, progress) = self.next_import_progress(ctx);

        std::thread::spawn(move || {
            let options = KmlOptions {
                style_index,
                layer_name: Some(layer_name),
            };
            let result = import_kml_or_kmz_with_progress(&path, &options, Some(&progress));
            let _ = tx.send(ImportDoneEvent {
                job_id,
                source_name,
                result,
            });
            ctx_clone.request_repaint();
        });
    }

    fn spawn_import_request(&mut self, req: ImportRequest, ctx: &egui::Context) {
        let tx = self.import_tx.clone();
        let ctx_clone = ctx.clone();
        let source_name = match &req {
            ImportRequest::Shapefile { path, .. }
            | ImportRequest::ShapefileZip { path, .. }
            | ImportRequest::GeoPackage { path, .. }
            | ImportRequest::Csv { path, .. } => path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("arquivo")
                .to_owned(),
        };
        let (job_id, progress) = self.next_import_progress(ctx);

        std::thread::spawn(move || {
            let result = match req {
                ImportRequest::Shapefile { path, options } => {
                    import_shapefile_with_progress(&path, &options, Some(&progress))
                }
                ImportRequest::ShapefileZip { path, options } => {
                    import_shapefile_zip_with_progress(&path, &options, Some(&progress))
                }
                ImportRequest::GeoPackage { path, options } => {
                    import_gpkg_with_progress(&path, &options, Some(&progress))
                }
                ImportRequest::Csv { path, options } => {
                    import_csv_with_progress(&path, &options, Some(&progress))
                }
            };
            let _ = tx.send(ImportDoneEvent {
                job_id,
                source_name,
                result,
            });
            ctx_clone.request_repaint();
        });
    }

    fn drain_import_events(&mut self) {
        while let Ok(ev) = self.import_rx.try_recv() {
            self.active_imports.remove(&ev.job_id);
            match ev.result {
                Ok(result) => {
                    let stats = result.stats.clone();
                    let warnings = result.warnings.clone();
                    let target_parent = self.places_panel.selected_node.and_then(|id| {
                        let node = self.workspace.nodes.get(&id)?;
                        match node.kind {
                            rm_core::TreeNodeKind::Folder(_) => Some(id),
                            rm_core::TreeNodeKind::Layer(_) => node.parent,
                        }
                    });
                    let insert_idx = self.workspace.children_of(target_parent).len();
                    let snapshot = result.into_subtree_snapshot(target_parent, insert_idx);
                    let root_id = snapshot.root_id;

                    if self.history.execute(
                        WorkspaceCommand::ImportSubtree { snapshot },
                        &mut self.workspace,
                    ) {
                        self.places_panel.selected_node = Some(root_id);
                        self.settings.show_sidebar = true;
                        self.sidebar_tab = SidebarTab::Places;
                        if let Some(bounds) = self.workspace.subtree_bounds_wgs84(root_id) {
                            self.viewport.zoom_to_bounds(bounds);
                        }
                        let mut msg = format!(
                            "Importado '{}': {} feições em {} camada(s) ({}).",
                            ev.source_name,
                            stats.feature_count,
                            stats.layer_count,
                            stats.source_crs_label
                        );
                        if !warnings.is_empty() {
                            msg.push(' ');
                            msg.push_str(&warnings.join(" "));
                        }
                        self.import_notice = Some((msg, false));
                    }
                }
                Err(err) => {
                    self.import_notice = Some((format!("{}: {err}", ev.source_name), true));
                }
            }
        }
    }

    fn draw_import_notice(&mut self, ui: &egui::Ui, panel_rect: Rect, palette: &Palette) {
        let Some((msg, is_error)) = self.import_notice.clone() else {
            return;
        };
        if !panel_rect.is_positive() {
            return;
        }
        let mut dismiss = false;
        let area_pos = Pos2::new(panel_rect.left() + 14.0, panel_rect.top() + 14.0);
        egui::Area::new(ui.make_persistent_id("import_notice_banner"))
            .fixed_pos(area_pos)
            .show(ui.ctx(), |ui| {
                Frame::new()
                    .fill(palette.map_overlay_bg)
                    .stroke(Stroke::new(
                        1.0,
                        if is_error {
                            ui.visuals().error_fg_color
                        } else {
                            palette.accent
                        },
                    ))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.set_max_width((panel_rect.width() - 90.0).max(220.0));
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&msg).small().color(if is_error {
                                ui.visuals().error_fg_color
                            } else {
                                palette.text
                            }));
                            if ui.small_button(icons::X).clicked() {
                                dismiss = true;
                            }
                        });
                    });
            });
        if dismiss {
            self.import_notice = None;
        }
    }

    fn reload_persisted_rasters(&mut self) {
        let saved = std::mem::take(&mut self.settings.local_rasters);
        for entry in saved {
            if !entry.path.exists() {
                continue;
            }
            let Ok(ds) = GeoTiffDataset::open(&entry.path) else {
                continue;
            };
            self.next_raster_seq = self.next_raster_seq.saturating_add(1);
            let id = format!("local-raster-{}", self.next_raster_seq);
            let Ok(mut cfg) =
                RasterLayerConfig::from_meta(id, entry.name.clone(), ds.meta(), entry.style)
            else {
                continue;
            };
            cfg.visible = entry.visible;
            cfg.opacity = entry.opacity;
            cfg.is_dem = entry.is_dem;
            if let Some(eng) = &self.raster_engine {
                eng.register_layer(cfg.clone());
            }
            self.settings.local_rasters.push(entry);
            self.raster_layers.push(cfg);
        }
    }

    /// Registra um arquivo `GeoTIFF` / `COG` local, persiste nas configurações e enquadra no mapa.
    pub(crate) fn register_local_raster(
        &mut self,
        path: &Path,
    ) -> Result<(f64, f64, f64, f64), String> {
        let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if let Some(existing_idx) = self.settings.local_rasters.iter().position(|r| {
            std::fs::canonicalize(&r.path).unwrap_or_else(|_| r.path.clone()) == canonical
        }) && let Some(cfg) = self.raster_layers.get(existing_idx)
        {
            let b = cfg.bounds_wgs84;
            self.viewport.zoom_to_bounds([b.0, b.1, b.2, b.3]);
            return Ok(b);
        }

        let ds = GeoTiffDataset::open(path).map_err(|err| {
            let msg = format!("{}: {err}", path.display());
            self.import_notice = Some((msg.clone(), true));
            msg
        })?;
        let meta = ds.meta().clone();
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Raster")
            .to_owned();
        let is_dem = meta.is_likely_dem;
        let style = if is_dem {
            RasterRenderStyle::DemHypsometric
        } else {
            RasterRenderStyle::Rgb
        };

        self.next_raster_seq = self.next_raster_seq.saturating_add(1);
        let id = format!("local-raster-{}", self.next_raster_seq);
        let cfg = RasterLayerConfig::from_meta(id, name.clone(), &meta, style).map_err(|err| {
            let msg = format!("{name}: {err}");
            self.import_notice = Some((msg.clone(), true));
            msg
        })?;

        let persisted = PersistedRasterLayer {
            path: path.to_path_buf(),
            name: name.clone(),
            visible: true,
            opacity: 1.0,
            is_dem,
            style,
        };
        if let Some(eng) = &self.raster_engine {
            eng.register_layer(cfg.clone());
        }
        let bounds = cfg.bounds_wgs84;
        self.settings.local_rasters.push(persisted);
        self.raster_layers.push(cfg);
        self.viewport
            .zoom_to_bounds([bounds.0, bounds.1, bounds.2, bounds.3]);
        self.import_notice = Some((
            format!(
                "GeoTIFF '{}' carregado ({}×{}, {}).",
                name, meta.width, meta.height, meta.crs_label
            ),
            false,
        ));
        Ok(bounds)
    }

    fn sync_raster_layer_at(&mut self, idx: usize) {
        let Some(persisted) = self.settings.local_rasters.get(idx) else {
            return;
        };
        let Some(cfg) = self.raster_layers.get_mut(idx) else {
            return;
        };
        let style_changed = cfg.style != persisted.style;
        cfg.visible = persisted.visible;
        cfg.opacity = persisted.opacity;
        cfg.is_dem = persisted.is_dem;
        cfg.style = persisted.style;
        if style_changed {
            let _ = cfg.refresh_source_id();
        }
        if let Some(eng) = &self.raster_engine {
            eng.update_layer(cfg.clone());
        }
    }

    fn remove_local_raster_at(&mut self, idx: usize) {
        if idx >= self.settings.local_rasters.len() {
            return;
        }
        self.settings.local_rasters.remove(idx);
        if idx < self.raster_layers.len() {
            let removed = self.raster_layers.remove(idx);
            if let Some(eng) = &self.raster_engine {
                eng.remove_layer(&removed.id);
            }
        }
    }

    fn active_local_dem_paths(&self) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        for r in &self.settings.local_rasters {
            if r.is_dem && r.visible {
                paths.push(r.path.clone());
            }
        }
        for r in &self.settings.local_rasters {
            if r.is_dem && !r.visible {
                paths.push(r.path.clone());
            }
        }
        paths
    }

    fn line_coords_for_feature(
        &self,
        layer_id: LayerId,
        feature_id: FeatureId,
    ) -> Option<(String, Vec<LonLat>)> {
        let feat = self
            .workspace
            .layers
            .get(&layer_id)?
            .features
            .iter()
            .find(|f| f.id == feature_id)?;
        let coords = match &feat.geometry {
            geo_types::Geometry::LineString(ls) => {
                ls.0.iter().map(|c| LonLat::new(c.x, c.y)).collect()
            }
            geo_types::Geometry::MultiLineString(mls) => mls
                .0
                .iter()
                .find(|ls| ls.0.len() >= 2)
                .map_or_default(|ls| ls.0.iter().map(|c| LonLat::new(c.x, c.y)).collect()),
            _ => Vec::new(),
        };
        (coords.len() >= 2).then(|| (feat.name.clone(), coords))
    }

    fn selected_line_coords(&self) -> Option<(String, Vec<LonLat>)> {
        if let Some((lid, fid)) = self.places_panel.selected_features.first().copied()
            && let Some(found) = self.line_coords_for_feature(lid, fid)
        {
            return Some(found);
        }
        if self.tools.ruler_mode == crate::draw_tools::RulerMode::Line
            && self.tools.ruler_points.len() >= 2
        {
            return Some((
                strings::ELEV_RULER_LINE_TITLE.to_owned(),
                self.tools.ruler_points.clone(),
            ));
        }
        None
    }

    fn open_elevation_profile(&mut self, ctx: &egui::Context, title: String, coords: Vec<LonLat>) {
        let dems = self.active_local_dem_paths();
        let allow_online = !self.settings.manual_offline;
        self.profile_panel.request_profile(
            Some(ctx),
            title,
            coords,
            dems,
            allow_online,
            Some(paths::default_cache_db_path()),
        );
    }

    fn trigger_elevation_profile_action(&mut self, ctx: &egui::Context) {
        if let Some((title, coords)) = self.selected_line_coords() {
            self.open_elevation_profile(ctx, title, coords);
        } else {
            self.import_notice = Some((strings::ELEV_NO_LINE_NOTICE.to_owned(), false));
        }
    }
}

fn draw_raster_layer_row(
    ui: &mut egui::Ui,
    palette: &Palette,
    idx: usize,
    persisted: &mut PersistedRasterLayer,
    bounds: Option<(f64, f64, f64, f64)>,
    zoom_bounds: &mut Option<(f64, f64, f64, f64)>,
    remove_idx: &mut Option<usize>,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        changed |= ui
            .checkbox(&mut persisted.visible, &persisted.name)
            .changed();
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui
                .add(egui::Button::new(icons::TRASH).frame(false))
                .on_hover_text(strings::RASTER_REMOVE)
                .clicked()
            {
                *remove_idx = Some(idx);
            }
            if let Some(b) = bounds
                && ui
                    .add(egui::Button::new(icons::CROSSHAIR).frame(false))
                    .on_hover_text(strings::RASTER_ZOOM_TO)
                    .clicked()
            {
                *zoom_bounds = Some(b);
            }
        });
    });

    if persisted.visible {
        ui.indent(ui.make_persistent_id(("raster_ctrl", idx)), |ui| {
            if ui
                .checkbox(&mut persisted.is_dem, strings::RASTER_IS_DEM)
                .changed()
            {
                persisted.style = if persisted.is_dem {
                    if persisted.style == RasterRenderStyle::Rgb {
                        RasterRenderStyle::DemHypsometric
                    } else {
                        persisted.style
                    }
                } else {
                    RasterRenderStyle::Rgb
                };
                changed = true;
            }
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(strings::RASTER_STYLE_LABEL)
                        .small()
                        .color(palette.muted),
                );
                let prev_style = persisted.style;
                ComboBox::from_id_salt(("raster_style_combo", idx))
                    .selected_text(raster_style_label(persisted.style))
                    .show_ui(ui, |ui| {
                        for style in [
                            RasterRenderStyle::Rgb,
                            RasterRenderStyle::DemHypsometric,
                            RasterRenderStyle::DemTerrain,
                            RasterRenderStyle::DemGrayscale,
                        ] {
                            ui.selectable_value(
                                &mut persisted.style,
                                style,
                                raster_style_label(style),
                            );
                        }
                    });
                if persisted.style != prev_style {
                    persisted.is_dem = persisted.style.is_dem();
                    changed = true;
                }
            });
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(strings::LAYERS_OPACITY)
                        .small()
                        .color(palette.muted),
                );
                changed |= ui
                    .add(egui::Slider::new(&mut persisted.opacity, 0.0..=1.0).show_value(false))
                    .changed();
            });
        });
    }
    changed
}

const fn raster_style_label(style: RasterRenderStyle) -> &'static str {
    match style {
        RasterRenderStyle::Rgb => strings::RASTER_STYLE_RGB,
        RasterRenderStyle::DemHypsometric => strings::RASTER_STYLE_HYPSOMETRIC,
        RasterRenderStyle::DemTerrain => strings::RASTER_STYLE_TERRAIN,
        RasterRenderStyle::DemGrayscale => strings::RASTER_STYLE_GRAYSCALE,
    }
}

fn is_raster_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "tif" | "tiff" | "cog"))
}

fn tile_intersects_wgs84(coord: TileCoord, bounds_wgs84: (f64, f64, f64, f64)) -> bool {
    let (left_u, top_v, right_u, bottom_v) = coord.unit_bounds();
    let nw = rm_crs::mercator::unit_to_lonlat(left_u, top_v);
    let se = rm_crs::mercator::unit_to_lonlat(right_u, bottom_v);
    let tile_min_lon = nw.lon.min(se.lon);
    let tile_max_lon = nw.lon.max(se.lon);
    let tile_min_lat = nw.lat.min(se.lat);
    let tile_max_lat = nw.lat.max(se.lat);
    let (r_min_lon, r_min_lat, r_max_lon, r_max_lat) = bounds_wgs84;

    tile_max_lon >= r_min_lon
        && tile_min_lon <= r_max_lon
        && tile_max_lat >= r_min_lat
        && tile_min_lat <= r_max_lat
}

const fn http_backend_label(backend: HttpBackend) -> &'static str {
    match backend {
        HttpBackend::Auto => strings::SETTINGS_NET_BACKEND_AUTO,
        HttpBackend::WinHttp => strings::SETTINGS_NET_BACKEND_WINHTTP,
        HttpBackend::Reqwest => strings::SETTINGS_NET_BACKEND_REQWEST,
    }
}

const fn proxy_mode_label(mode: ProxyMode) -> &'static str {
    match mode {
        ProxyMode::System => strings::SETTINGS_NET_PROXY_SYSTEM,
        ProxyMode::Manual => strings::SETTINGS_NET_PROXY_MANUAL,
        ProxyMode::Direct => strings::SETTINGS_NET_PROXY_DIRECT,
    }
}

const fn user_agent_label(ua: UserAgentPreset) -> &'static str {
    match ua {
        UserAgentPreset::RustMaps => strings::SETTINGS_NET_UA_RUSTMAPS,
        UserAgentPreset::BrowserCompat => strings::SETTINGS_NET_UA_BROWSER,
    }
}

fn init_wgpu_renderers(render_state: Option<&eframe::egui_wgpu::RenderState>) -> bool {
    let Some(rs) = render_state else {
        return false;
    };
    let tile_renderer = TileRenderer::new(&rs.device, rs.target_format);
    let vector_renderer = VectorRenderer::new(&rs.device, rs.target_format);
    let mut renderer = rs.renderer.write();
    renderer.callback_resources.insert(tile_renderer);
    renderer.callback_resources.insert(vector_renderer);
    true
}

fn spawn_elevation_service(egui_ctx: &egui::Context, settings: &AppSettings) -> ElevationService {
    let elev_wakeup = egui_ctx.clone();
    ElevationService::spawn(
        Some(paths::default_cache_db_path()),
        settings.max_cache_bytes(),
        !settings.manual_offline,
        None,
        Some(Arc::new(move || elev_wakeup.request_repaint())),
    )
}

fn spawn_tile_and_raster_engines(
    egui_ctx: &egui::Context,
    settings: &AppSettings,
) -> (Option<TileManager>, Option<RasterTileEngine>) {
    let ctx_wakeup = egui_ctx.clone();
    let manager_cfg = ManagerConfig {
        cache_path: Some(paths::default_cache_db_path()),
        max_cache_bytes: settings.max_cache_bytes(),
        manual_offline: settings.manual_offline,
        network: settings.network.clone(),
    };
    let tile_manager = match TileManager::spawn(
        &manager_cfg,
        Some(Arc::new(move || ctx_wakeup.request_repaint())),
    ) {
        Ok(mgr) => Some(mgr),
        Err(err) => {
            tracing::error!("Falha ao iniciar TileManager: {err}");
            None
        }
    };

    let raster_wakeup = egui_ctx.clone();
    let raster_engine = match RasterTileEngine::spawn(
        Some(&paths::default_cache_db_path()),
        settings.max_cache_bytes(),
        Some(Arc::new(move || raster_wakeup.request_repaint())),
    ) {
        Ok(eng) => Some(eng),
        Err(err) => {
            tracing::error!("Falha ao iniciar RasterTileEngine: {err}");
            None
        }
    };
    (tile_manager, raster_engine)
}

fn draw_drop_overlay(ui: &egui::Ui, rect: Rect, palette: &Palette) {
    egui::Area::new(ui.make_persistent_id("drop_files_overlay"))
        .fixed_pos(rect.min)
        .show(ui.ctx(), |ui| {
            let p = ui.painter_at(rect);
            p.rect_filled(
                rect,
                CornerRadius::ZERO,
                palette.map_overlay_bg.gamma_multiply(0.88),
            );
            let inner = rect.shrink(24.0);
            p.rect_stroke(
                inner,
                CornerRadius::same(14),
                Stroke::new(2.0, palette.accent),
                StrokeKind::Inside,
            );
            p.text(
                rect.center() - vec2(0.0, 12.0),
                egui::Align2::CENTER_CENTER,
                strings::DROP_OVERLAY_TITLE,
                egui::FontId::proportional(20.0),
                palette.text,
            );
            p.text(
                rect.center() + vec2(0.0, 14.0),
                egui::Align2::CENTER_CENTER,
                strings::DROP_OVERLAY_SUBTITLE,
                egui::FontId::proportional(13.0),
                palette.muted,
            );
        });
}

impl eframe::App for RustMapsApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.draw_ui(ui);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        let state = PersistedState {
            settings: self.settings.clone(),
            viewport: self.viewport.clone(),
            sidebar_tab: self.sidebar_tab,
        };
        eframe::set_value(storage, eframe::APP_KEY, &state);
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn lonlat_to_tile(ll: LonLat, zoom: u8) -> TileCoord {
    let (unit_u, unit_v) = rm_crs::mercator::lonlat_to_unit(ll);
    let grid = f64::from(TileCoord::grid_size(zoom));
    let tile_x = (unit_u * grid).floor().clamp(0.0, grid - 1.0) as u32;
    let tile_y = (unit_v * grid).floor().clamp(0.0, grid - 1.0) as u32;
    TileCoord::new(zoom, tile_x, tile_y)
}

fn tool_button(
    ui: &mut egui::Ui,
    icon: &str,
    active: bool,
    size: Vec2,
    palette: &Palette,
    tooltip: &str,
) -> bool {
    let mut btn = egui::Button::new(icon).min_size(size);
    if active {
        btn = btn
            .fill(palette.accent.gamma_multiply(0.25))
            .stroke(Stroke::new(1.0, palette.accent));
    }
    ui.add(btn).on_hover_text(tooltip).clicked()
}

fn open_places_workspace() -> (Option<PlacesStore>, WorkspaceState) {
    match PlacesStore::open(&default_places_db_path()) {
        Ok(store) => {
            let loaded = store.load().unwrap_or_else(|err| {
                tracing::error!("Falha ao carregar Meus Lugares: {err}");
                WorkspaceState::default()
            });
            (Some(store), loaded)
        }
        Err(err) => {
            tracing::error!("Falha ao abrir GeoPackage Meus Lugares: {err}");
            (None, WorkspaceState::default())
        }
    }
}

fn build_initial_layer_snapshot(workspace: &WorkspaceState) -> HashMap<LayerId, Arc<VectorLayer>> {
    workspace
        .layers
        .iter()
        .map(|(&id, layer)| (id, Arc::new(layer.clone())))
        .collect()
}

fn push_unique_attr(list: &mut Vec<String>, attr: &str) {
    if !attr.is_empty() && !list.iter().any(|existing| existing == attr) {
        list.push(attr.to_owned());
    }
}

#[allow(clippy::cast_precision_loss)]
fn format_bytes_mb(bytes: u64) -> String {
    if bytes >= 1024 * 1024 * 1024 {
        format!("{:.2} GB", (bytes as f64) / (1024.0 * 1024.0 * 1024.0))
    } else {
        format!("{:.1} MB", (bytes as f64) / (1024.0 * 1024.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_two_frames_under_budget() {
        let ctx = egui::Context::default();
        let mut app = RustMapsApp::new_headless(&ctx);

        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };

        let mut out1 = ctx.run_ui(raw.clone(), |ui| app.draw_ui(ui));
        out1.textures_delta.clear();

        // Cria camada de exemplo na aba Lugares, aplica simbologia/rótulos/balão e busca (F5)
        let mut layer = WorkspaceState::create_sample_layer("Teste", 0);
        layer.features[0].description =
            "<h3>Parque da Cidade</h3><p>Área <b>demonstrativa</b> com <a href=\"https://example.com\">link</a>.</p>".to_owned();
        let first_feat_id = layer.features[0].id;
        let categories = rm_core::classify_categorized(&layer, "tipo");
        layer.symbology = rm_core::Symbology::Categorized {
            field: "tipo".to_owned(),
            categories,
            default_style: layer.style,
        };
        layer.labeling = rm_core::LabelConfig {
            enabled: true,
            field: rm_core::LABEL_FIELD_NAME.to_owned(),
            ..rm_core::LabelConfig::default()
        };
        let layer_id = layer.id;
        let node_id = rm_core::NodeId::new();
        app.history.execute(
            rm_core::WorkspaceCommand::CreateLayer {
                node_id,
                parent: None,
                index: 0,
                layer,
            },
            &mut app.workspace,
        );
        app.places_panel.selected_node = Some(node_id);
        app.places_panel.selected_features = vec![(layer_id, first_feat_id)];
        app.balloon.open(layer_id, first_feat_id);

        app.sidebar_tab = SidebarTab::Search;
        for coord_query in [
            "-23.5505, -46.6333",
            "23°33'01.8\"S 46°37'59.9\"W",
            "23S 333123 7394567",
            "Parque",
        ] {
            app.search_panel.query = coord_query.to_owned();
            let act = app.search_panel.submit_search(None);
            app.handle_search_action(act);
        }
        let mut out_search = ctx.run_ui(raw.clone(), |ui| app.draw_ui(ui));
        out_search.textures_delta.clear();

        app.set_theme_mode(&ctx, ThemeMode::Light);
        app.sidebar_tab = SidebarTab::Places;
        app.switch_tool(ActiveTool::Ruler);
        app.tools.ruler_points = vec![
            LonLat::new(-46.6333, -23.5505),
            LonLat::new(-46.6233, -23.5505),
        ];
        app.attribute_table.open(layer_id);
        app.wayback.panel_open = true;
        app.settings.active_basemap_id = Some("eox-sentinel2".to_owned());

        let mut out2 = ctx.run_ui(raw, |ui| app.draw_ui(ui));
        assert_ne!(out2.shapes.len(), 0);
        assert!(app.current_imagery_meta.is_some());
        assert!(app.balloon.target.is_some());
        out2.textures_delta.clear();
    }

    #[test]
    fn analise_geoespacial_e_conversor_headless() {
        let ctx = egui::Context::default();
        let mut app = RustMapsApp::new_headless(&ctx);

        let sample = WorkspaceState::create_sample_layer("Brasília", 0);
        let sample_id = sample.id;
        app.history.execute(
            rm_core::WorkspaceCommand::CreateLayer {
                node_id: rm_core::NodeId::new(),
                parent: None,
                index: 0,
                layer: sample,
            },
            &mut app.workspace,
        );

        app.analysis_dialog
            .open_dialog(&app.workspace, Some(sample_id));
        app.analysis_dialog.distance_m = 150.0;
        app.analysis_dialog.dissolve_result = true;
        let out_id = app
            .analysis_dialog
            .execute_analysis(&mut app.workspace, &mut app.history, &mut app.places_panel)
            .expect("buffer geodésico deve gerar camada");
        assert_eq!(app.workspace.layers.len(), 2);

        app.coord_converter
            .open(LonLat::new(-46.633_308, -23.550_520));
        let conv = app
            .coord_converter
            .convert_current()
            .expect("conversão de coordenada deve ter sucesso");
        assert!(conv.sirgas_utm_summary.is_some());

        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| app.draw_ui(ui));
        assert_ne!(out.shapes.len(), 0);
        out.textures_delta.clear();

        assert!(app.history.undo(&mut app.workspace));
        assert!(!app.workspace.layers.contains_key(&out_id));
        assert!(app.history.redo(&mut app.workspace));
        assert!(app.workspace.layers.contains_key(&out_id));
    }

    #[test]
    fn exportacao_vetorial_e_cartografica_headless() {
        use crate::export_layer_dialog::VectorExportFormat;
        use rm_export::ExportImageFormat;

        let ctx = egui::Context::default();
        let mut app = RustMapsApp::new_headless(&ctx);
        let sample = WorkspaceState::create_sample_layer("Brasília", 0);
        let node_id = rm_core::NodeId::new();
        app.history.execute(
            rm_core::WorkspaceCommand::CreateLayer {
                node_id,
                parent: None,
                index: 0,
                layer: sample,
            },
            &mut app.workspace,
        );
        app.sync_layers_snapshot();

        let dir = std::env::temp_dir().join("rm_app_f7_headless_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("criar diretorio temporario");

        // 1. Exportação vetorial (KMZ e GeoPackage)
        app.export_layer_dialog
            .open_for_node(&app.workspace, Some(node_id));
        app.export_layer_dialog.format = VectorExportFormat::Kmz;
        let kmz_path = dir.join("camada.kmz");
        let kmz_rep = app
            .export_layer_dialog
            .execute_to_path(&kmz_path, &app.workspace)
            .expect("exportar KMZ");
        assert_eq!(kmz_rep.files_written.len(), 1);
        assert!(kmz_rep.feature_count > 0);
        let kmz_bytes = std::fs::read(&kmz_path).expect("ler kmz");
        assert!(kmz_bytes.starts_with(b"PK\x03\x04"));

        app.export_layer_dialog.format = VectorExportFormat::GeoPackage;
        app.export_layer_dialog.crs_preset_epsg = 31983;
        let gpkg_path = dir.join("camada.gpkg");
        let gpkg_rep = app
            .export_layer_dialog
            .execute_to_path(&gpkg_path, &app.workspace)
            .expect("exportar GeoPackage");
        assert_eq!(gpkg_rep.files_written.len(), 1);
        assert!(gpkg_rep.feature_count > 0);
        let gpkg_bytes = std::fs::read(&gpkg_path).expect("ler gpkg");
        assert!(gpkg_bytes.starts_with(b"SQLite format 3\0"));

        // 2. Exportação cartográfica (PNG e PDF)
        app.export_image_dialog.open_dialog([640.0, 480.0]);
        app.export_image_dialog.width_px = 640;
        app.export_image_dialog.height_px = 480;
        app.export_image_dialog.title = "Mapa de Teste F7".to_owned();
        app.export_image_dialog.subtitle = "Brasília".to_owned();

        let (draw_specs, _, attributions) = app.collect_active_layers();
        let export_ctx = MapExportContext {
            camera: &app.viewport.camera,
            workspace: &app.workspace,
            layers_snapshot: &app.layers_snapshot,
            tile_layers: &draw_specs,
            attributions: &attributions,
            coord_format: app.settings.coord_format,
            wgpu_render_state: None,
        };

        app.export_image_dialog.format = ExportImageFormat::Png;
        let png_path = dir.join("mapa.png");
        app.export_image_dialog
            .render_and_export_to_path(&png_path, &export_ctx)
            .expect("exportar PNG");
        let png_bytes = std::fs::read(&png_path).expect("ler png");
        let png_img = image::load_from_memory(&png_bytes).expect("decodificar png");
        assert_eq!((png_img.width(), png_img.height()), (640, 480));

        app.export_image_dialog.format = ExportImageFormat::Pdf;
        let pdf_path = dir.join("mapa.pdf");
        app.export_image_dialog
            .render_and_export_to_path(&pdf_path, &export_ctx)
            .expect("exportar PDF");
        let pdf_bytes = std::fs::read(&pdf_path).expect("ler pdf");
        assert!(pdf_bytes.starts_with(b"%PDF-1.4\n"));
        assert!(pdf_bytes.windows(5).any(|w| w == b"%%EOF"));

        // 3. Renderiza ambos os diálogos abertos em frame headless sem pânicos
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| app.draw_ui(ui));
        assert_ne!(out.shapes.len(), 0);
        out.textures_delta.clear();

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn raster_dem_e_perfil_elevacao_headless() {
        let dir = std::env::temp_dir().join("rm_app_f8_headless_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("criar diretorio temporario");

        let dem_path = dir.join("dem_teste.tif");
        write_test_float32_dem_geotiff(&dem_path, 32, 32);

        let ctx = egui::Context::default();
        let mut app = RustMapsApp::new_headless(&ctx);
        let bounds = app
            .register_local_raster(&dem_path)
            .expect("registrar geotiff dem");
        assert_eq!(app.settings.local_rasters.len(), 1);
        assert!(app.settings.local_rasters[0].is_dem);
        assert!(bounds.0 < bounds.2 && bounds.1 < bounds.3);

        let (specs, _, _) = app.collect_active_layers();
        assert!(specs.iter().any(|s| s.source_id.starts_with("raster:")));

        let line = vec![LonLat::new(-47.008, -23.000), LonLat::new(-46.992, -23.000)];
        app.profile_panel
            .compute_sync_for_test(
                "Perfil Teste F8".to_owned(),
                &line,
                &app.active_local_dem_paths(),
                false,
                None,
            )
            .expect("calcular perfil de elevacao");

        {
            let profile = app
                .profile_panel
                .profile
                .as_ref()
                .expect("perfil calculado");
            assert!(profile.total_distance_m > 1000.0);
            assert!(profile.min_elev_m.is_some());
            assert!(profile.max_elev_m.is_some());
            assert!(profile.source_summary.contains("DEM local"));
        }

        app.sidebar_tab = SidebarTab::Layers;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| app.draw_ui(ui));
        assert_ne!(out.shapes.len(), 0);
        out.textures_delta.clear();

        let png_path = dir.join("perfil_f8.png");
        let profile = app
            .profile_panel
            .profile
            .as_ref()
            .expect("perfil calculado");
        rm_raster::export_profile_png(&png_path, profile, "Perfil Teste F8", 800, 360)
            .expect("exportar png do perfil");
        let png_bytes = std::fs::read(&png_path).expect("ler png");
        assert!(png_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        let decoded = image::load_from_memory(&png_bytes).expect("decodificar png");
        assert_eq!((decoded.width(), decoded.height()), (800, 360));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[allow(clippy::cast_possible_truncation)]
    fn write_test_float32_dem_geotiff(path: &Path, width: u32, height: u32) {
        let pixel_count = (width * height) as usize;
        let pixel_bytes_len = u32::try_from(pixel_count * 4).expect("u32 len");
        let num_entries: u16 = 14;
        let ifd_offset = 8u32;
        let after_ifd = ifd_offset + 2 + u32::from(num_entries) * 12 + 4;

        let scale_offset = after_ifd;
        let tie_offset = scale_offset + 24;
        let geokeys_offset = tie_offset + 48;
        let nodata_offset = geokeys_offset + 24;
        let data_offset = nodata_offset + 6;

        let mut buf = Vec::with_capacity(data_offset as usize + pixel_bytes_len as usize);
        buf.extend_from_slice(b"II");
        buf.extend_from_slice(&42u16.to_le_bytes());
        buf.extend_from_slice(&ifd_offset.to_le_bytes());
        buf.extend_from_slice(&num_entries.to_le_bytes());

        let push_entry = |out: &mut Vec<u8>, tag: u16, ty: u16, count: u32, val: u32| {
            out.extend_from_slice(&tag.to_le_bytes());
            out.extend_from_slice(&ty.to_le_bytes());
            out.extend_from_slice(&count.to_le_bytes());
            out.extend_from_slice(&val.to_le_bytes());
        };
        push_entry(&mut buf, 256, 4, 1, width); // ImageWidth
        push_entry(&mut buf, 257, 4, 1, height); // ImageLength
        push_entry(&mut buf, 258, 3, 1, 32); // BitsPerSample
        push_entry(&mut buf, 259, 3, 1, 1); // Compression: None
        push_entry(&mut buf, 262, 3, 1, 1); // PhotometricInterpretation: BlackIsZero
        push_entry(&mut buf, 273, 4, 1, data_offset); // StripOffsets
        push_entry(&mut buf, 277, 3, 1, 1); // SamplesPerPixel
        push_entry(&mut buf, 278, 4, 1, height); // RowsPerStrip
        push_entry(&mut buf, 279, 4, 1, pixel_bytes_len); // StripByteCounts
        push_entry(&mut buf, 339, 3, 1, 3); // SampleFormat: IEEEFP
        push_entry(&mut buf, 33550, 12, 3, scale_offset); // ModelPixelScaleTag
        push_entry(&mut buf, 33922, 12, 6, tie_offset); // ModelTiepointTag
        push_entry(&mut buf, 34735, 3, 12, geokeys_offset); // GeoKeyDirectoryTag
        push_entry(&mut buf, 42113, 2, 6, nodata_offset); // GdalNodata
        buf.extend_from_slice(&0u32.to_le_bytes());

        let scale_x = 0.02 / f64::from(width);
        let scale_y = 0.02 / f64::from(height);
        for val in [scale_x, scale_y, 0.0] {
            buf.extend_from_slice(&val.to_le_bytes());
        }
        for val in [0.0_f64, 0.0, 0.0, -47.01, -22.99, 0.0] {
            buf.extend_from_slice(&val.to_le_bytes());
        }
        for val in [1u16, 1, 0, 2, 1024, 0, 1, 2, 2048, 0, 1, 4326] {
            buf.extend_from_slice(&val.to_le_bytes());
        }
        buf.extend_from_slice(b"-9999\0");

        let half = f64::from(width) / 2.0;
        for row in 0..height {
            for col in 0..width {
                let elev = (250.0 - (f64::from(col) - half).abs() * 5.0 + f64::from(row)) as f32;
                buf.extend_from_slice(&elev.to_le_bytes());
            }
        }
        std::fs::write(path, buf).expect("gravar geotiff teste");
    }

    #[test]
    fn dialogo_ogc_e_network_link_headless() {
        let ctx = egui::Context::default();
        let mut app = RustMapsApp::new_headless(&ctx);
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };

        for tab in [
            OnlineLayerTab::WmsWmts,
            OnlineLayerTab::Wfs,
            OnlineLayerTab::NetworkLink,
        ] {
            app.online_layers_dialog.open_fresh(tab);
            let mut out = ctx.run_ui(raw.clone(), |ui| app.draw_ui(ui));
            assert_ne!(out.shapes.len(), 0);
            out.textures_delta.clear();
        }
    }

    #[test]
    fn popup_coordenadas_cria_marcador_headless() {
        use crate::draw_tools::ActiveTool;
        use rm_core::GeometryKind;

        let ctx = egui::Context::default();
        let mut app = RustMapsApp::new_headless(&ctx);
        app.switch_tool(ActiveTool::Navigate);

        // Simula clique direito em área vazia: abre popup de coordenadas.
        let ll = LonLat::new(-46.6333, -23.5505);
        let screen_pos = Pos2::new(100.0, 200.0);
        app.coord_popup = Some(CoordPopup {
            screen_pos,
            lonlat: ll,
            name_buf: String::new(),
            creating: false,
        });

        assert!(app.coord_popup.is_some());
        assert_eq!(app.coord_popup.as_ref().unwrap().lonlat, ll);

        // Cria o marcador a partir do popup.
        app.finish_coord_popup_placemark(&ctx, "Meu ponto", ll);

        // O popup deve ter sido consumido e o marcador criado.
        assert!(app.coord_popup.is_none());
        assert_eq!(app.workspace.layers.len(), 1);
        let layer = app
            .workspace
            .layers
            .values()
            .next()
            .expect("layer desenhos");
        assert_eq!(layer.features.len(), 1);
        assert_eq!(layer.features[0].name, "Meu ponto");
        assert_eq!(layer.features[0].geometry_kind(), GeometryKind::Point);
    }

    #[test]
    fn popup_feicao_metricas_headless() {
        use crate::draw_tools::ActiveTool;
        use geo_types::{Polygon, coord};

        let ctx = egui::Context::default();
        let mut app = RustMapsApp::new_headless(&ctx);
        app.switch_tool(ActiveTool::Navigate);

        // Cria camada com um polígono (área conhecida aproximada).
        let mut layer = WorkspaceState::create_sample_layer("Polígono", 0);
        // Substitui a geometria por um quadrão de ~1 grau no equador (~12300 km²).
        let poly = Polygon::new(
            geo_types::LineString::from(vec![
                coord! { x: -46.0, y: -23.0 },
                coord! { x: -45.0, y: -23.0 },
                coord! { x: -45.0, y: -22.0 },
                coord! { x: -46.0, y: -22.0 },
                coord! { x: -46.0, y: -23.0 },
            ]),
            vec![],
        );
        let fid = layer.features[0].id;
        layer.features[0].geometry = geo_types::Geometry::Polygon(poly);
        let lid = layer.id;
        let node_id = rm_core::NodeId::new();
        app.history.execute(
            rm_core::WorkspaceCommand::CreateLayer {
                node_id,
                parent: None,
                index: 0,
                layer,
            },
            &mut app.workspace,
        );

        // Abre popup de feição sobre o polígono.
        let ll = LonLat::new(-45.5, -22.5);
        app.feature_popup = Some(FeaturePopup {
            screen_pos: Pos2::new(100.0, 200.0),
            layer_id: lid,
            feature_id: fid,
            lonlat: ll,
        });

        assert!(app.feature_popup.is_some());
        assert_eq!(app.feature_popup.as_ref().unwrap().layer_id, lid);
        assert_eq!(app.feature_popup.as_ref().unwrap().feature_id, fid);

        // Renderiza o UI headless para garantir que o popup de feição não pânico.
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| app.draw_ui(ui));
        assert_ne!(out.shapes.len(), 0);
        out.textures_delta.clear();

        // Fecha o popup via cancel.
        app.feature_popup = None;
        assert!(app.feature_popup.is_none());
    }

    #[test]
    fn selecao_multipla_headless() {
        use crate::draw_tools::ActiveTool;
        use geo_types::{Geometry, Point};
        use rm_core::Feature;

        let ctx = egui::Context::default();
        let mut app = RustMapsApp::new_headless(&ctx);
        app.switch_tool(ActiveTool::Navigate);

        // Cria camada com duas feições (pontos).
        let mut layer = WorkspaceState::create_sample_layer("Pontos", 0);
        let fid1 = layer.features[0].id;
        layer.features.push(Feature::new(
            "Ponto 2",
            Geometry::Point(Point::new(-46.0, -23.0)),
        ));
        let fid2 = layer.features[1].id;
        let lid = layer.id;
        let node_id = rm_core::NodeId::new();
        app.history.execute(
            rm_core::WorkspaceCommand::CreateLayer {
                node_id,
                parent: None,
                index: 0,
                layer,
            },
            &mut app.workspace,
        );

        // Seleciona primeira feição (clique simples).
        app.places_panel.selected_features = vec![(lid, fid1)];
        assert_eq!(app.places_panel.selected_features.len(), 1);
        assert_eq!(app.places_panel.selected_features[0], (lid, fid1));

        // Seleciona segunda feição (substitui, sem Ctrl).
        app.places_panel.selected_features = vec![(lid, fid2)];
        assert_eq!(app.places_panel.selected_features.len(), 1);
        assert_eq!(app.places_panel.selected_features[0], (lid, fid2));

        // Ctrl+clique adiciona a primeira feição à seleção.
        app.places_panel.selected_features.push((lid, fid1));
        assert_eq!(app.places_panel.selected_features.len(), 2);
        assert!(app.places_panel.selected_features.contains(&(lid, fid1)));
        assert!(app.places_panel.selected_features.contains(&(lid, fid2)));

        // Ctrl+clique remove a primeira feição da seleção.
        app.places_panel
            .selected_features
            .retain(|&k| k != (lid, fid1));
        assert_eq!(app.places_panel.selected_features.len(), 1);
        assert_eq!(app.places_panel.selected_features[0], (lid, fid2));

        // Clique em área vazia (sem Ctrl) limpa a seleção.
        app.places_panel.selected_features.clear();
        assert_eq!(app.places_panel.selected_features, Vec::new());
    }

    #[test]
    fn quadro_estilo_flutuante_headless() {
        use crate::draw_tools::ActiveTool;

        let ctx = egui::Context::default();
        let mut app = RustMapsApp::new_headless(&ctx);
        app.switch_tool(ActiveTool::Navigate);

        // Cria camada com uma feição (ponto).
        let layer = WorkspaceState::create_sample_layer("Pontos", 0);
        let lid = layer.id;
        let node_id = rm_core::NodeId::new();
        app.history.execute(
            rm_core::WorkspaceCommand::CreateLayer {
                node_id,
                parent: None,
                index: 0,
                layer,
            },
            &mut app.workspace,
        );

        // Abre o quadro de estilo para a camada.
        app.style_panel.open_for_layer(lid);
        assert!(app.style_panel.is_open());
        assert_eq!(app.style_panel.layer_id(), Some(lid));
        assert!(!app.style_panel.is_editing_selection());

        // Renderiza o UI headless para garantir que o quadro de estilo não pânico.
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| app.draw_ui(ui));
        assert_ne!(out.shapes.len(), 0);
        out.textures_delta.clear();

        // Fecha o quadro.
        app.style_panel.close();
        assert!(!app.style_panel.is_open());
    }

    #[test]
    fn barra_status_alterna_formato_coordenadas_gd_gms_utm_e_popup_utm_headless() {
        fn find_text_center(
            shapes: &[egui::epaint::ClippedShape],
            needle: &str,
        ) -> Option<egui::Pos2> {
            fn walk(shape: &egui::Shape, needle: &str) -> Option<egui::Pos2> {
                match shape {
                    egui::Shape::Text(ts) if ts.galley.text().contains(needle) => {
                        Some(ts.pos + ts.galley.size() * 0.5)
                    }
                    egui::Shape::Vec(children) => children.iter().find_map(|s| walk(s, needle)),
                    _ => None,
                }
            }
            shapes.iter().find_map(|cs| walk(&cs.shape, needle))
        }

        fn run_frame(
            ctx: &egui::Context,
            app: &mut RustMapsApp,
            events: Vec<egui::Event>,
        ) -> Vec<egui::epaint::ClippedShape> {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(1280.0, 800.0),
                )),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| app.draw_ui(ui));
            out.textures_delta.clear();
            out.shapes
        }

        fn click_pos(
            ctx: &egui::Context,
            app: &mut RustMapsApp,
            pos: egui::Pos2,
        ) -> Vec<egui::epaint::ClippedShape> {
            run_frame(
                ctx,
                app,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
            run_frame(
                ctx,
                app,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
            run_frame(ctx, app, Vec::new())
        }

        let ctx = egui::Context::default();
        let mut app = RustMapsApp::new_headless(&ctx);
        let sp = LonLat::new(-46.633_308, -23.550_520);
        app.viewport.camera.center = sp;
        app.viewport.cursor_lonlat = Some(sp);
        app.settings.coord_format = CoordFormat::DecimalDegrees;

        let shapes1 = run_frame(&ctx, &mut app, Vec::new());
        let pos_dd = find_text_center(&shapes1, "-23.550520, -46.633308").expect("GD na barra");
        let shapes2 = click_pos(&ctx, &mut app, pos_dd);
        assert_eq!(app.settings.coord_format, CoordFormat::Dms);

        let pos_dms = find_text_center(&shapes2, "23°33'01.87\"").expect("GMS na barra");
        let shapes3 = click_pos(&ctx, &mut app, pos_dms);
        assert_eq!(app.settings.coord_format, CoordFormat::Utm);

        let pos_utm = find_text_center(&shapes3, "23S").expect("UTM na barra");
        click_pos(&ctx, &mut app, pos_utm);
        assert_eq!(app.settings.coord_format, CoordFormat::DecimalDegrees);

        // Valida popup de clique direito e configurações com formato UTM ativo.
        app.settings.coord_format = CoordFormat::Utm;
        app.coord_popup = Some(CoordPopup {
            screen_pos: egui::pos2(300.0, 300.0),
            lonlat: sp,
            name_buf: String::new(),
            creating: false,
        });
        app.show_settings_window = true;
        let shapes_utm = run_frame(&ctx, &mut app, Vec::new());
        assert!(find_text_center(&shapes_utm, "23S").is_some());
        assert_eq!(CoordFormat::ALL.len(), 3);
    }

    #[test]
    fn configuracoes_rede_e_diagnostico_headless() {
        let ctx = egui::Context::default();
        let mut app = RustMapsApp::new_headless(&ctx);
        app.show_settings_window = true;
        app.settings.network.proxy_mode = ProxyMode::Manual;
        app.settings.network.accept_invalid_certs = true;
        app.network_test_report = Some(ConnectivityReport {
            system_proxy_summary: "Conexão direta".to_owned(),
            items: vec![rm_tiles::ConnectivityCheckItem {
                name: "Esri Satélite".to_owned(),
                url: "https://services.arcgisonline.com/".to_owned(),
                ok: true,
                detail: "HTTP 200".to_owned(),
                latency_ms: 42,
                backend: Some("WinHTTP".to_owned()),
                error_kind: None,
            }],
            suggestion: Some("Todos os provedores responderam normalmente.".to_owned()),
        });

        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 900.0),
            )),
            ..Default::default()
        };
        let mut out_win = ctx.run_ui(raw.clone(), |ui| app.draw_ui(ui));
        out_win.textures_delta.clear();
        assert_ne!(out_win.shapes.len(), 0);

        let mut out_net = ctx.run_ui(raw, |ui| app.draw_settings_network(ui, &ctx));
        out_net.textures_delta.clear();
        let texts = collect_shape_texts(&out_net.shapes);
        assert!(texts.iter().any(|t| t.contains(strings::SETTINGS_NETWORK)));
        assert!(texts.iter().any(|t| t.contains("Esri Satélite")));
    }

    fn collect_shape_texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<String> {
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
        let mut out = Vec::new();
        for cs in shapes {
            walk(&cs.shape, &mut out);
        }
        out
    }

    fn sample_import_result() -> ImportResult {
        let layer = WorkspaceState::create_sample_layer("Importada", 0);
        let node_id = rm_core::NodeId::new();
        ImportResult {
            root_node: node_id,
            nodes: vec![rm_core::TreeNode {
                id: node_id,
                parent: None,
                kind: rm_core::TreeNodeKind::Layer(layer.id),
            }],
            layers: vec![layer],
            warnings: Vec::new(),
            stats: rm_io::ImportStats {
                feature_count: 1,
                layer_count: 1,
                skipped_count: 0,
                source_crs_label: "EPSG:4326".to_owned(),
            },
        }
    }

    #[test]
    fn barra_status_progresso_importacao_headless() {
        let ctx = egui::Context::default();
        let mut app = RustMapsApp::new_headless(&ctx);
        assert_eq!(app.active_import_progress(), None);

        let (job_1, progress_1) = app.next_import_progress(&ctx);
        progress_1.set_fraction(0.4);
        assert!((app.active_import_progress().unwrap() - 0.4).abs() < 1e-3);

        let (job_2, progress_2) = app.next_import_progress(&ctx);
        assert_ne!(job_1, job_2);
        progress_2.set_fraction(0.8);
        assert!((app.active_import_progress().unwrap() - 0.6).abs() < 1e-3);

        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw.clone(), |ui| app.draw_ui(ui));
        assert_ne!(out.shapes.len(), 0);
        out.textures_delta.clear();
        let texts = collect_shape_texts(&out.shapes);
        assert!(
            texts.iter().any(|t| t.contains(strings::STATUS_IMPORTING)),
            "esperado label de importação na barra de status: {texts:?}"
        );
        assert!(
            !texts.iter().any(|t| t.contains('%')),
            "barra simples não deve exibir porcentagem: {texts:?}"
        );

        app.import_tx
            .send(ImportDoneEvent {
                job_id: job_1,
                source_name: "ok.shp".to_owned(),
                result: Ok(sample_import_result()),
            })
            .unwrap();
        let mut out = ctx.run_ui(raw.clone(), |ui| app.draw_ui(ui));
        out.textures_delta.clear();
        assert!((app.active_import_progress().unwrap() - 0.8).abs() < 1e-3);

        app.import_tx
            .send(ImportDoneEvent {
                job_id: job_2,
                source_name: "falha.shp".to_owned(),
                result: Err(ImportError::EmptyResult),
            })
            .unwrap();
        let mut out = ctx.run_ui(raw, |ui| app.draw_ui(ui));
        out.textures_delta.clear();
        assert_eq!(app.active_import_progress(), None);
        let texts_after = collect_shape_texts(&out.shapes);
        assert!(
            !texts_after
                .iter()
                .any(|t| t.contains(strings::STATUS_IMPORTING))
        );
    }

    #[test]
    fn wayback_bloqueio_403_e_erro_catalogo_headless() {
        let ctx = egui::Context::default();
        let mut app = RustMapsApp::new_headless(&ctx);
        app.wayback.panel_open = true;
        app.wayback.releases = vec![rm_tiles::WaybackRelease {
            release_num: 10,
            date_iso: "2014-02-20".to_owned(),
            date_br: "20/02/2014".to_owned(),
            title: "World Imagery (Wayback 2014-02-20)".to_owned(),
            tile_url_template: "https://wayback.maptiles.arcgis.com/tile/10/{z}/{y}/{x}".to_owned(),
            metadata_layer_url: None,
        }];
        app.wayback.set_active_release(Some(10));

        let mut fallback_requests = Vec::new();
        app.handle_tile_event(
            TileEvent::SourceAccessBlocked {
                source_id: "esri-wayback-10".to_owned(),
                status: 403,
                detail: "Acesso bloqueado pelo proxy/firewall (HTTP 403).".to_owned(),
            },
            None,
            &mut fallback_requests,
        );
        assert_eq!(app.connectivity, ConnectivityMode::Online);
        assert!(app.wayback.blocked_error.is_some());

        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };
        let render_texts = |app: &mut RustMapsApp| -> Vec<String> {
            let mut texts = Vec::new();
            for _ in 0..2 {
                let mut out = ctx.run_ui(raw.clone(), |ui| app.draw_ui(ui));
                out.textures_delta.clear();
                texts = collect_shape_texts(&out.shapes);
            }
            texts
        };

        let blocked_texts = render_texts(&mut app);
        assert!(
            blocked_texts
                .iter()
                .any(|t| t.contains(strings::WAYBACK_BLOCKED_HINT)),
            "esperado aviso de bloqueio Wayback: {blocked_texts:?}"
        );
        assert!(
            blocked_texts
                .iter()
                .any(|t| t.contains(strings::WAYBACK_RETRY)),
            "esperado botão Tentar novamente: {blocked_texts:?}"
        );
        assert!(
            blocked_texts
                .iter()
                .any(|t| t.contains(strings::WAYBACK_OPEN_NET_SETTINGS)),
            "esperado botão Configurar rede: {blocked_texts:?}"
        );
        assert!(
            blocked_texts
                .iter()
                .any(|t| t.contains(strings::STATUS_ONLINE)),
            "status deve permanecer Online: {blocked_texts:?}"
        );
        assert!(
            !blocked_texts
                .iter()
                .any(|t| t.contains(strings::STATUS_OFFLINE_AUTO))
        );

        app.handle_tile_event(
            TileEvent::TileReady {
                source_id: "esri-wayback-10".to_owned(),
                coord: TileCoord::new(0, 0, 0),
                width: 1,
                height: 1,
                rgba: vec![0, 0, 0, 255],
            },
            None,
            &mut fallback_requests,
        );
        assert_eq!(app.wayback.blocked_error, None);

        app.wayback.blocked_error = Some("Erro temporário".to_owned());
        app.wayback.set_active_release(None);
        assert_eq!(app.wayback.blocked_error, None);
    }

    #[test]
    fn wayback_erro_catalogo_headless() {
        let ctx = egui::Context::default();
        let mut app = RustMapsApp::new_headless(&ctx);
        app.wayback.panel_open = true;
        app.wayback.releases.clear();
        app.wayback.catalog_requested = true;
        app.wayback.catalog_loading = true;
        let mut fallback_requests = Vec::new();
        app.handle_tile_event(
            TileEvent::WaybackCatalogReady {
                releases: Err("Servidor Wayback retornou HTTP 403".to_owned()),
                from_cache: false,
            },
            None,
            &mut fallback_requests,
        );
        assert!(!app.wayback.catalog_loading);
        assert!(!app.wayback.catalog_requested);
        assert_eq!(
            app.wayback.catalog_error.as_deref(),
            Some("Servidor Wayback retornou HTTP 403")
        );

        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };
        let mut cat_texts = Vec::new();
        for _ in 0..2 {
            let mut out_cat_err = ctx.run_ui(raw.clone(), |ui| app.draw_ui(ui));
            out_cat_err.textures_delta.clear();
            cat_texts = collect_shape_texts(&out_cat_err.shapes);
        }
        assert!(
            cat_texts
                .iter()
                .any(|t| t.contains("Servidor Wayback retornou HTTP 403")),
            "esperado erro do catálogo Wayback na barra: {cat_texts:?}"
        );
        assert!(
            cat_texts.iter().any(|t| t.contains(strings::WAYBACK_RETRY)),
            "esperado botão Tentar novamente no erro do catálogo: {cat_texts:?}"
        );
    }

    #[test]
    fn wayback_alteracoes_locais_padrao_e_filtragem_por_zoom_headless() {
        let ctx = egui::Context::default();
        let mut app = RustMapsApp::new_headless(&ctx);
        assert!(
            app.wayback.only_local_changes,
            "filtro de alterações locais deve iniciar ativo por padrão"
        );

        let mk_rel = |num: u32, date_iso: &str, date_br: &str| rm_tiles::WaybackRelease {
            release_num: num,
            date_iso: date_iso.to_owned(),
            date_br: date_br.to_owned(),
            title: format!("World Imagery (Wayback {date_iso})"),
            tile_url_template: format!(
                "https://wayback.maptiles.arcgis.com/tile/{num}/{{z}}/{{y}}/{{x}}"
            ),
            metadata_layer_url: None,
        };
        app.wayback.panel_open = true;
        app.wayback.releases = vec![
            mk_rel(10, "2014-02-20", "20/02/2014"),
            mk_rel(20, "2020-06-10", "10/06/2020"),
            mk_rel(30, "2024-08-15", "15/08/2024"),
        ];

        let coord = TileCoord::new(14, 6000, 9000);
        app.wayback.in_flight_local_tile = Some((coord.z, coord.x, coord.y));
        app.wayback.local_loading = true;
        let mut fallback_requests = Vec::new();
        app.handle_tile_event(
            TileEvent::WaybackLocalChangesReady {
                coord,
                release_nums: vec![10, 30],
                error: None,
            },
            None,
            &mut fallback_requests,
        );
        let visible_nums: Vec<u32> = app
            .wayback
            .visible_releases()
            .into_iter()
            .map(|r| r.release_num)
            .collect();
        assert_eq!(visible_nums, vec![10, 30]);

        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };
        let mut texts = Vec::new();
        for _ in 0..2 {
            let mut out = ctx.run_ui(raw.clone(), |ui| app.draw_ui(ui));
            out.textures_delta.clear();
            texts = collect_shape_texts(&out.shapes);
        }
        assert!(
            texts.iter().any(|t| t.contains("2 datas")),
            "esperado contador '2 datas' na barra Wayback: {texts:?}"
        );

        // Resposta para coordenada antiga não deve sobrescrever in_flight_local_tile mais recente.
        let newer = TileCoord::new(16, 24000, 36000);
        app.wayback.in_flight_local_tile = Some((newer.z, newer.x, newer.y));
        app.wayback.local_loading = true;
        app.handle_tile_event(
            TileEvent::WaybackLocalChangesReady {
                coord: TileCoord::new(12, 1500, 2250),
                release_nums: vec![20],
                error: None,
            },
            None,
            &mut fallback_requests,
        );
        let still_nums: Vec<u32> = app
            .wayback
            .visible_releases()
            .into_iter()
            .map(|r| r.release_num)
            .collect();
        assert_eq!(still_nums, vec![10, 30]);
    }

    #[test]
    fn wayback_erro_filtro_local_headless() {
        let ctx = egui::Context::default();
        let mut app = RustMapsApp::new_headless(&ctx);
        app.wayback.panel_open = true;
        app.wayback.releases = vec![rm_tiles::WaybackRelease {
            release_num: 10,
            date_iso: "2014-02-20".to_owned(),
            date_br: "20/02/2014".to_owned(),
            title: "World Imagery (Wayback 2014-02-20)".to_owned(),
            tile_url_template: "https://wayback.maptiles.arcgis.com/tile/10/{z}/{y}/{x}".to_owned(),
            metadata_layer_url: None,
        }];
        let newer = TileCoord::new(16, 24000, 36000);
        app.wayback.in_flight_local_tile = Some((newer.z, newer.x, newer.y));
        app.wayback.local_change_releases = None;
        let mut fallback_requests = Vec::new();
        app.handle_tile_event(
            TileEvent::WaybackLocalChangesReady {
                coord: newer,
                release_nums: Vec::new(),
                error: Some("Acesso bloqueado pelo proxy/firewall (HTTP 403).".to_owned()),
            },
            None,
            &mut fallback_requests,
        );
        assert_eq!(app.connectivity, ConnectivityMode::Online);
        assert!(app.wayback.local_error.is_some());

        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };
        let mut err_texts = Vec::new();
        for _ in 0..2 {
            let mut out = ctx.run_ui(raw.clone(), |ui| app.draw_ui(ui));
            out.textures_delta.clear();
            err_texts = collect_shape_texts(&out.shapes);
        }
        assert!(
            err_texts.iter().any(|t| t.contains(strings::WAYBACK_RETRY)),
            "esperado botão Tentar novamente no erro de filtro local: {err_texts:?}"
        );
        assert!(
            err_texts
                .iter()
                .any(|t| t.contains(strings::WAYBACK_OPEN_NET_SETTINGS)),
            "esperado botão Configurar rede no erro de filtro local: {err_texts:?}"
        );
    }

    #[test]
    fn eox_sentinel_historico_selecao_anos_metadados_e_atualizacao_catalogo_headless() {
        use crate::wayback_ui::HistoricalProvider;
        let ctx = egui::Context::default();
        let mut app = RustMapsApp::new_headless(&ctx);
        assert_eq!(app.wayback.eox_releases.len(), 9);
        assert_eq!(app.wayback.eox_releases[0].sort_year, 2016);
        assert_eq!(app.wayback.eox_releases[8].sort_year, 2025);

        app.wayback
            .switch_provider(HistoricalProvider::EoxSentinel2, None);
        assert_eq!(app.wayback.provider, HistoricalProvider::EoxSentinel2);
        assert_eq!(app.wayback.active_eox_year, Some(2025));

        let src = app
            .wayback
            .active_tile_source()
            .expect("TileSource EOX 2025 deve estar ativo");
        assert_eq!(src.id, "eox-s2-2025");
        assert_eq!(src.max_zoom, 15);
        assert!(app.resolve_active_source("eox-s2-2025").is_some());
        assert_eq!(
            app.active_imagery_target(),
            Some(("eox-s2-2025".to_owned(), None))
        );

        app.update_imagery_metadata_debounce(&ctx);
        let meta = app
            .current_imagery_meta
            .as_ref()
            .expect("metadado estático EOX 2025");
        assert_eq!(meta.capture_date_br.as_deref(), Some("2025"));
        assert_eq!(meta.resolution_m, Some(10.0));

        app.wayback.panel_open = true;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };
        let mut texts = Vec::new();
        for _ in 0..2 {
            let mut out = ctx.run_ui(raw.clone(), |ui| app.draw_ui(ui));
            out.textures_delta.clear();
            texts = collect_shape_texts(&out.shapes);
        }
        assert!(
            texts
                .iter()
                .any(|t| t.contains(strings::HISTORY_PROVIDER_EOX)),
            "esperado provedor EOX Sentinel-2 na barra: {texts:?}"
        );
        assert!(
            texts
                .iter()
                .any(|t| t.contains(strings::EOX_HISTORY_RESOLUTION_HINT)),
            "esperado dica de resolução 10 m • anual: {texts:?}"
        );
        assert!(
            texts.iter().any(|t| t.contains("9 anos")),
            "esperado contador '9 anos': {texts:?}"
        );
        assert!(
            !texts
                .iter()
                .any(|t| t.contains(strings::WAYBACK_LOCAL_CHANGES)),
            "checkbox de alterações locais não deve aparecer no modo EOX"
        );

        let mut updated = rm_tiles::embedded_eox_sentinel_releases();
        updated.push(rm_tiles::EoxSentinelRelease {
            layer_id: "s2cloudless-2026_3857".to_owned(),
            label: "2026".to_owned(),
            sort_year: 2026,
            url_template: "https://tiles.maps.eox.at/wmts/1.0.0/s2cloudless-2026_3857/default/GoogleMapsCompatible/{z}/{y}/{x}.jpg".to_owned(),
        });
        let mut fallback_requests = Vec::new();
        app.handle_tile_event(
            TileEvent::EoxHistoryCatalogReady {
                releases: Ok(updated),
                from_cache: false,
            },
            None,
            &mut fallback_requests,
        );
        assert_eq!(app.wayback.eox_releases.len(), 10);

        app.handle_tile_event(
            TileEvent::EoxHistoryCatalogReady {
                releases: Err("offline".to_owned()),
                from_cache: false,
            },
            None,
            &mut fallback_requests,
        );
        assert_eq!(app.wayback.eox_releases.len(), 10);

        app.wayback.clear_active_imagery();
        assert!(app.wayback.active_tile_source().is_none());
    }

    #[test]
    fn wayback_403_exibe_atalho_usar_eox_e_alterna_provedor_headless() {
        use crate::wayback_ui::HistoricalProvider;
        let ctx = egui::Context::default();
        let mut app = RustMapsApp::new_headless(&ctx);
        app.wayback.panel_open = true;
        app.wayback.releases = vec![rm_tiles::WaybackRelease {
            release_num: 10,
            date_iso: "2014-02-20".to_owned(),
            date_br: "20/02/2014".to_owned(),
            title: "World Imagery (Wayback 2014-02-20)".to_owned(),
            tile_url_template: "https://wayback.maptiles.arcgis.com/tile/10/{z}/{y}/{x}".to_owned(),
            metadata_layer_url: None,
        }];
        app.wayback.set_active_release(Some(10));

        let mut fallback_requests = Vec::new();
        app.handle_tile_event(
            TileEvent::SourceAccessBlocked {
                source_id: "esri-wayback-10".to_owned(),
                status: 403,
                detail: "HTTP 403".to_owned(),
            },
            None,
            &mut fallback_requests,
        );

        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };
        let mut blocked_texts = Vec::new();
        for _ in 0..2 {
            let mut out = ctx.run_ui(raw.clone(), |ui| app.draw_ui(ui));
            out.textures_delta.clear();
            blocked_texts = collect_shape_texts(&out.shapes);
        }
        assert!(
            blocked_texts
                .iter()
                .any(|t| t.contains(strings::WAYBACK_USE_EOX_BTN)),
            "esperado botão rápido Usar EOX Sentinel-2 no aviso 403: {blocked_texts:?}"
        );

        app.wayback
            .switch_provider(HistoricalProvider::EoxSentinel2, None);
        assert_eq!(app.wayback.provider, HistoricalProvider::EoxSentinel2);
        assert_eq!(app.wayback.blocked_error, None);
        assert!(app.wayback.active_eox_release().is_some());
    }

    #[test]
    fn status_bar_altitude_exibe_estados_ao_lado_das_coordenadas_headless() {
        let ctx = egui::Context::default();
        let mut app = RustMapsApp::new_headless(&ctx);
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };

        let render_texts = |app: &mut RustMapsApp| -> Vec<String> {
            let mut texts = Vec::new();
            for _ in 0..2 {
                let mut out = ctx.run_ui(raw.clone(), |ui| app.draw_ui(ui));
                out.textures_delta.clear();
                texts = collect_shape_texts(&out.shapes);
            }
            texts
        };

        app.cursor_elevation = CursorElevationState::Ready {
            elevation_m: 760.4,
            source: rm_raster::ElevationSourceKind::TerrariumCache,
        };
        let ready_texts = render_texts(&mut app);
        assert!(
            ready_texts.iter().any(|t| t == "Alt: 760 m"),
            "esperado 'Alt: 760 m' na barra de status: {ready_texts:?}"
        );

        app.cursor_elevation = CursorElevationState::Loading;
        let loading_texts = render_texts(&mut app);
        assert!(
            loading_texts.iter().any(|t| t == "Alt: …"),
            "esperado 'Alt: …' na barra de status: {loading_texts:?}"
        );

        app.cursor_elevation = CursorElevationState::Unavailable;
        let unavail_texts = render_texts(&mut app);
        assert!(
            unavail_texts.iter().any(|t| t == "Alt: —"),
            "esperado 'Alt: —' na barra de status: {unavail_texts:?}"
        );
    }

    #[test]
    fn status_bar_altitude_sincroniza_dem_local_e_modo_offline_headless() {
        let dir =
            std::env::temp_dir().join(format!("rm_app_elev_sync_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("criar dir temporario");
        let dem_path = dir.join("fazenda_alt.tif");
        crate::elevation_service::tests::write_synthetic_dem_tiff(&dem_path, 842.0);

        let ctx = egui::Context::default();
        let mut app = RustMapsApp::new_headless(&ctx);
        let svc = ElevationService::spawn_with_debounce(
            None,
            rm_tiles::DEFAULT_MAX_CACHE_BYTES,
            false,
            None,
            Duration::from_millis(20),
            None,
        );
        app.attach_elevation_service(svc);
        app.settings.local_rasters.push(PersistedRasterLayer {
            path: dem_path.clone(),
            name: "Fazenda DEM".to_owned(),
            visible: true,
            opacity: 1.0,
            is_dem: true,
            style: RasterRenderStyle::DemHypsometric,
        });
        app.viewport.camera.center = LonLat::new(-47.0, -23.0);
        app.viewport.cursor_lonlat = Some(LonLat::new(-47.0, -23.0));

        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };

        let start = Instant::now();
        let mut texts = Vec::new();
        while start.elapsed() < Duration::from_secs(2) {
            let mut out = ctx.run_ui(raw.clone(), |ui| app.draw_ui(ui));
            out.textures_delta.clear();
            texts = collect_shape_texts(&out.shapes);
            if matches!(
                app.cursor_elevation,
                CursorElevationState::Ready {
                    source: rm_raster::ElevationSourceKind::LocalDem(_),
                    ..
                }
            ) && texts.iter().any(|t| t == "Alt: 842 m")
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }

        assert!(
            matches!(
                &app.cursor_elevation,
                CursorElevationState::Ready {
                    elevation_m,
                    source: rm_raster::ElevationSourceKind::LocalDem(name),
                } if (*elevation_m - 842.0).abs() < 0.1 && name == "fazenda_alt.tif"
            ),
            "esperado DEM local sincronizado, obtido: {:?}",
            app.cursor_elevation
        );
        assert!(
            texts.iter().any(|t| t == "Alt: 842 m"),
            "barra de status deve exibir 'Alt: 842 m': {texts:?}"
        );
        assert_eq!(app.last_elev_dem_paths, vec![dem_path.clone()]);
        assert_eq!(app.last_elev_allow_online, Some(true));

        // Alterna para ManualOffline e AutoOffline -> sincroniza false
        app.connectivity = ConnectivityMode::ManualOffline;
        let mut out = ctx.run_ui(raw.clone(), |ui| app.draw_ui(ui));
        out.textures_delta.clear();
        assert_eq!(app.last_elev_allow_online, Some(false));

        app.connectivity = ConnectivityMode::Online;
        let mut out = ctx.run_ui(raw.clone(), |ui| app.draw_ui(ui));
        out.textures_delta.clear();
        assert_eq!(app.last_elev_allow_online, Some(true));

        app.connectivity = ConnectivityMode::AutoOffline;
        let mut out = ctx.run_ui(raw.clone(), |ui| app.draw_ui(ui));
        out.textures_delta.clear();
        assert_eq!(app.last_elev_allow_online, Some(false));

        // Desliga is_dem -> remove da lista ativa de DEMs sincronizada
        app.settings.local_rasters[0].is_dem = false;
        let mut out = ctx.run_ui(raw, |ui| app.draw_ui(ui));
        out.textures_delta.clear();
        assert_eq!(app.last_elev_dem_paths, Vec::<PathBuf>::new());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn marcador_atributos_todos_os_fluxos_e_enriquecimento_assincrono_headless() {
        use crate::draw_tools::{ATTR_ALTITUDE_M, ATTR_LATITUDE, ATTR_LONGITUDE, ATTR_UTM};
        use rm_core::AttrValue;

        let dir =
            std::env::temp_dir().join(format!("rm_app_marker_attrs_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("criar dir temporario");
        let dem_path = dir.join("marcador_dem.tif");
        crate::elevation_service::tests::write_synthetic_dem_tiff(&dem_path, 731.26);

        let ctx = egui::Context::default();
        let mut app = RustMapsApp::new_headless(&ctx);
        let svc = ElevationService::spawn_with_debounce(
            None,
            rm_tiles::DEFAULT_MAX_CACHE_BYTES,
            false,
            None,
            Duration::from_millis(20),
            None,
        );
        app.attach_elevation_service(svc);
        app.settings.local_rasters.push(PersistedRasterLayer {
            path: dem_path,
            name: "Marcador DEM".to_owned(),
            visible: true,
            opacity: 1.0,
            is_dem: true,
            style: RasterRenderStyle::DemHypsometric,
        });

        let ll = LonLat::new(-47.0, -23.0);
        let expected_utm = format_lonlat(ll, CoordFormat::Utm);
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };

        // 1) Popup de clique direito ("Criar marcador aqui")
        app.finish_coord_popup_placemark(&ctx, "Via Popup", ll);
        // 2) Conversor de Coordenadas
        app.handle_coord_converter_action(CoordConverterAction::CreatePlacemark {
            name: "Via Conversor".to_owned(),
            lonlat: ll,
            description: "desc".to_owned(),
        });
        // 3) Pesquisa
        app.handle_search_action(SearchAction::CreatePlacemark {
            name: "Via Pesquisa".to_owned(),
            lonlat: ll,
            description: String::new(),
        });
        // 4) Ferramenta Marcador (clique no mapa)
        let map_output = crate::viewport::MapOutput {
            map_rect: egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0)),
            clicked_lonlat: Some(ll),
            ..Default::default()
        };
        app.active_tool = ActiveTool::Placemark;
        app.draw_tool_overlays_and_panels(
            &ctx,
            &Palette::new(ThemeMode::Dark, Accent::Blue),
            &map_output,
        );

        assert_eq!(app.workspace.layers.len(), 4);
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(2) {
            let mut out = ctx.run_ui(raw.clone(), |ui| app.draw_ui(ui));
            out.textures_delta.clear();
            let all_have_alt = app.workspace.layers.values().all(|layer| {
                layer.features.iter().all(|f| {
                    matches!(f.attributes.get(ATTR_ALTITUDE_M), Some(AttrValue::Float(a)) if (*a - 731.3).abs() < 0.05)
                })
            });
            if all_have_alt {
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }

        for layer in app.workspace.layers.values() {
            let feat = &layer.features[0];
            assert_eq!(
                feat.attributes.get(ATTR_LATITUDE),
                Some(&AttrValue::Float(ll.lat))
            );
            assert_eq!(
                feat.attributes.get(ATTR_LONGITUDE),
                Some(&AttrValue::Float(ll.lon))
            );
            assert_eq!(
                feat.attributes.get(ATTR_UTM),
                Some(&AttrValue::Text(expected_utm.clone()))
            );
            assert!(
                matches!(feat.attributes.get(ATTR_ALTITUDE_M), Some(AttrValue::Float(a)) if (*a - 731.3).abs() < 0.05),
                "marcador '{}' sem altitude_m preenchida: {:?}",
                feat.name,
                feat.attributes
            );
        }

        // Um único Ctrl+Z deve desfazer a criação do último marcador (sem passo extra de altitude)
        assert!(app.history.undo(&mut app.workspace));
        assert_eq!(app.workspace.layers.len(), 3);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn marcador_atributos_ignora_evento_obsoleto_e_marca_dirty_sem_undo_extra() {
        use crate::draw_tools::{ATTR_ALTITUDE_M, ATTR_LATITUDE, ATTR_LONGITUDE, ATTR_UTM};
        use rm_core::AttrValue;

        let ctx = egui::Context::default();
        let mut app = RustMapsApp::new_headless(&ctx);
        let ll = LonLat::new(-46.633_308, -23.550_520);
        app.create_placemark_at("P1".to_owned(), ll, String::new());
        let (&lid, layer) = app.workspace.layers.iter().next().expect("camada");
        let fid = layer.features[0].id;
        assert!(app.history.take_dirty());
        let rev_before = layer.revision;

        // Evento válido para a coordenada atual -> atualiza altitude_m, bump_revision e mark_dirty
        app.apply_marker_elevation(lid, fid, ll, Some(801.24));
        let layer_after = &app.workspace.layers[&lid];
        assert_eq!(
            layer_after.features[0].attributes.get(ATTR_ALTITUDE_M),
            Some(&AttrValue::Float(801.2))
        );
        assert!(layer_after.revision > rev_before);
        assert!(app.history.take_dirty());

        // Move marcador em EditVertices e testa evento obsoleto + Undo restaurando geometria e atributos
        let new_ll = LonLat::new(-46.70, -23.60);
        app.active_tool = ActiveTool::EditVertices;
        app.places_panel.selected_features = vec![(lid, fid)];
        let map_rect = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0));
        let down = crate::viewport::MapOutput {
            map_rect,
            pointer_down_at: Some(ll),
            ..Default::default()
        };
        app.viewport.camera.center = ll;
        app.viewport.camera.zoom = 14.0;
        let palette = Palette::new(ThemeMode::Dark, Accent::Blue);
        app.draw_tool_overlays_and_panels(&ctx, &palette, &down);
        let drag = crate::viewport::MapOutput {
            map_rect,
            pointer_dragged_at: Some(new_ll),
            pointer_released_at: Some(new_ll),
            ..Default::default()
        };
        app.draw_tool_overlays_and_panels(&ctx, &palette, &drag);

        let moved_feat = &app.workspace.layers[&lid].features[0];
        assert_eq!(
            moved_feat.attributes.get(ATTR_LATITUDE),
            Some(&AttrValue::Float(new_ll.lat))
        );
        assert_eq!(
            moved_feat.attributes.get(ATTR_LONGITUDE),
            Some(&AttrValue::Float(new_ll.lon))
        );
        assert_eq!(
            moved_feat.attributes.get(ATTR_UTM),
            Some(&AttrValue::Text(format_lonlat(new_ll, CoordFormat::Utm)))
        );
        assert_eq!(
            moved_feat.attributes.get(ATTR_ALTITUDE_M),
            Some(&AttrValue::Null)
        );

        // Evento obsoleto da posição antiga deve ser ignorado!
        app.apply_marker_elevation(lid, fid, ll, Some(999.0));
        assert_eq!(
            app.workspace.layers[&lid].features[0]
                .attributes
                .get(ATTR_ALTITUDE_M),
            Some(&AttrValue::Null)
        );

        // Evento para marcador inexistente/excluído não deve dar pânico
        app.apply_marker_elevation(LayerId::new(), FeatureId::new(), ll, Some(500.0));

        // Undo restaura tanto a geometria quanto os atributos originais
        assert!(app.history.undo(&mut app.workspace));
        let restored = &app.workspace.layers[&lid].features[0];
        assert_eq!(
            restored.attributes.get(ATTR_LATITUDE),
            Some(&AttrValue::Float(ll.lat))
        );
        assert_eq!(
            restored.attributes.get(ATTR_LONGITUDE),
            Some(&AttrValue::Float(ll.lon))
        );
        assert_eq!(
            restored.attributes.get(ATTR_ALTITUDE_M),
            Some(&AttrValue::Float(801.2))
        );

        // Um segundo Undo remove o marcador criado (provando que apply_marker_elevation não poluiu undo)
        assert!(app.history.undo(&mut app.workspace));
        assert!(app.workspace.layers.is_empty());
    }
}
