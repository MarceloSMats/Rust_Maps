//! Diálogo modal em PT-BR para adicionar camadas `WMS`, `WMTS`, `WFS` e `KML NetworkLink`.

use crate::settings::PersistedNetworkLink;
use crate::strings;
use crossbeam_channel::{Receiver, Sender};
use egui::{Align, ComboBox, Layout, RichText, TextEdit, Vec2, Window, vec2};
use rm_tiles::{
    SourceCategory, TileSource, WfsCapabilities, WfsLayerConfig, WmsCapabilities, WmtsCapabilities,
    build_capabilities_url, build_wms_tile_source, build_wmts_tile_source, fetch_text_online,
    parse_wfs_capabilities, parse_wms_capabilities, parse_wmts_capabilities,
};

/// Aba ativa do diálogo de serviços online `OGC / NetworkLink`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OnlineLayerTab {
    #[default]
    WmsWmts,
    Wfs,
    NetworkLink,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum RasterOgcProtocol {
    #[default]
    Wms,
    Wmts,
}

impl RasterOgcProtocol {
    const fn label(self) -> &'static str {
        match self {
            Self::Wms => "WMS (1.1.1 / 1.3.0)",
            Self::Wmts => "WMTS (1.0.0)",
        }
    }

    const fn service_param(self) -> &'static str {
        match self {
            Self::Wms => "WMS",
            Self::Wmts => "WMTS",
        }
    }
}

/// Resultado confirmado pelo usuário ao adicionar um serviço no diálogo.
#[derive(Debug, Clone)]
pub enum OnlineLayerAddition {
    TileSource(TileSource),
    WfsLayer(WfsLayerConfig),
    NetworkLink(PersistedNetworkLink),
}

enum CapsFetchResult {
    Wms(Result<WmsCapabilities, String>),
    Wmts(Result<WmtsCapabilities, String>),
    Wfs(Result<WfsCapabilities, String>),
}

/// Estado do diálogo modal para serviços `WMS`, `WMTS`, `WFS` e `KML NetworkLink`.
pub struct OnlineLayersDialog {
    pub open: bool,
    pub active_tab: OnlineLayerTab,
    // Aba WMS / WMTS
    protocol: RasterOgcProtocol,
    wms_url: String,
    wms_caps: Option<WmsCapabilities>,
    wmts_caps: Option<WmtsCapabilities>,
    selected_layer_idx: usize,
    selected_style_idx: usize,
    selected_format_idx: usize,
    selected_matrix_idx: usize,
    raster_category: SourceCategory,
    raster_display_name: String,
    // Aba WFS
    wfs_url: String,
    wfs_caps: Option<WfsCapabilities>,
    wfs_selected_idx: usize,
    wfs_display_name: String,
    wfs_tile_zoom: u8,
    // Aba NetworkLink
    netlink_name: String,
    netlink_href: String,
    netlink_interval_secs: u64,
    // Estado compartilhado de consulta assíncrona e erros
    loading_caps: bool,
    error_message: Option<String>,
    caps_tx: Sender<CapsFetchResult>,
    caps_rx: Receiver<CapsFetchResult>,
    next_id_seq: u64,
}

impl Default for OnlineLayersDialog {
    fn default() -> Self {
        let (caps_tx, caps_rx) = crossbeam_channel::unbounded();
        Self {
            open: false,
            active_tab: OnlineLayerTab::WmsWmts,
            protocol: RasterOgcProtocol::Wms,
            wms_url: String::new(),
            wms_caps: None,
            wmts_caps: None,
            selected_layer_idx: 0,
            selected_style_idx: 0,
            selected_format_idx: 0,
            selected_matrix_idx: 0,
            raster_category: SourceCategory::Overlay,
            raster_display_name: String::new(),
            wfs_url: String::new(),
            wfs_caps: None,
            wfs_selected_idx: 0,
            wfs_display_name: String::new(),
            wfs_tile_zoom: 13,
            netlink_name: String::new(),
            netlink_href: String::new(),
            netlink_interval_secs: 300,
            loading_caps: false,
            error_message: None,
            caps_tx,
            caps_rx,
            next_id_seq: 1,
        }
    }
}

impl OnlineLayersDialog {
    /// Abre o diálogo limpo na aba informada.
    pub fn open_fresh(&mut self, tab: OnlineLayerTab) {
        self.open = true;
        self.active_tab = tab;
        self.loading_caps = false;
        self.error_message = None;
        self.wms_caps = None;
        self.wmts_caps = None;
        self.wfs_caps = None;
        self.selected_layer_idx = 0;
        self.selected_style_idx = 0;
        self.selected_format_idx = 0;
        self.selected_matrix_idx = 0;
        self.wfs_selected_idx = 0;
    }

    /// Renderiza o diálogo e devolve um serviço confirmado quando o usuário clica em "Adicionar".
    pub fn show(&mut self, ctx: &egui::Context) -> Option<OnlineLayerAddition> {
        self.poll_caps_results();
        if !self.open {
            return None;
        }

        let mut addition: Option<OnlineLayerAddition> = None;
        let mut cancel_clicked = false;
        let mut open_flag = self.open;

        Window::new(strings::OGC_DIALOG_TITLE)
            .open(&mut open_flag)
            .collapsible(false)
            .resizable(false)
            .default_size(vec2(520.0, 400.0))
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(
                        &mut self.active_tab,
                        OnlineLayerTab::WmsWmts,
                        strings::OGC_TAB_WMS_WMTS,
                    );
                    ui.selectable_value(
                        &mut self.active_tab,
                        OnlineLayerTab::Wfs,
                        strings::OGC_TAB_WFS,
                    );
                    ui.selectable_value(
                        &mut self.active_tab,
                        OnlineLayerTab::NetworkLink,
                        strings::OGC_TAB_NETLINK,
                    );
                });
                ui.separator();
                ui.add_space(4.0);

                match self.active_tab {
                    OnlineLayerTab::WmsWmts => self.draw_wms_wmts_tab(ui, ctx),
                    OnlineLayerTab::Wfs => self.draw_wfs_tab(ui, ctx),
                    OnlineLayerTab::NetworkLink => self.draw_network_link_tab(ui),
                }

                if let Some(err) = &self.error_message {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(err)
                            .small()
                            .color(ui.visuals().error_fg_color),
                    );
                }

                ui.add_space(10.0);
                ui.separator();
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button(strings::DRAFT_CANCEL).clicked() {
                        cancel_clicked = true;
                    }
                    if ui
                        .add_enabled(
                            !self.loading_caps,
                            egui::Button::new(strings::OGC_ADD_TO_MAP),
                        )
                        .clicked()
                    {
                        addition = self.try_build_addition();
                    }
                });
            });

        self.open = open_flag && !cancel_clicked && addition.is_none();
        addition
    }

    fn poll_caps_results(&mut self) {
        while let Ok(msg) = self.caps_rx.try_recv() {
            self.loading_caps = false;
            match msg {
                CapsFetchResult::Wms(Ok(caps)) => {
                    self.selected_layer_idx = 0;
                    self.selected_style_idx = 0;
                    self.selected_format_idx = 0;
                    self.raster_display_name =
                        caps.layers.first().map_or_default(|l| l.title.clone());
                    self.wms_caps = Some(caps);
                    self.wmts_caps = None;
                    self.error_message = None;
                }
                CapsFetchResult::Wmts(Ok(caps)) => {
                    self.selected_layer_idx = 0;
                    self.selected_style_idx = 0;
                    self.selected_format_idx = 0;
                    self.selected_matrix_idx = 0;
                    self.raster_display_name =
                        caps.layers.first().map_or_default(|l| l.title.clone());
                    self.wmts_caps = Some(caps);
                    self.wms_caps = None;
                    self.error_message = None;
                }
                CapsFetchResult::Wfs(Ok(caps)) => {
                    self.wfs_selected_idx = 0;
                    self.wfs_display_name = caps
                        .feature_types
                        .first()
                        .map_or_default(|f| f.title.clone());
                    self.wfs_caps = Some(caps);
                    self.error_message = None;
                }
                CapsFetchResult::Wms(Err(err))
                | CapsFetchResult::Wmts(Err(err))
                | CapsFetchResult::Wfs(Err(err)) => {
                    self.error_message = Some(err);
                }
            }
        }
    }

    fn draw_wms_wmts_tab(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            ui.label(strings::OGC_SERVICE_TYPE);
            ComboBox::from_id_salt("ogc_proto_combo")
                .selected_text(self.protocol.label())
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut self.protocol,
                        RasterOgcProtocol::Wms,
                        RasterOgcProtocol::Wms.label(),
                    );
                    ui.selectable_value(
                        &mut self.protocol,
                        RasterOgcProtocol::Wmts,
                        RasterOgcProtocol::Wmts.label(),
                    );
                });
        });

        ui.add_space(4.0);
        ui.label(strings::OGC_URL_LABEL);
        ui.horizontal(|ui| {
            ui.add(
                TextEdit::singleline(&mut self.wms_url)
                    .desired_width(320.0)
                    .hint_text("https://servidor/geoserver/wms"),
            );
            let btn_label = if self.loading_caps {
                strings::OGC_FETCHING
            } else {
                strings::OGC_FETCH_CAPS
            };
            if ui
                .add_enabled(!self.loading_caps, egui::Button::new(btn_label))
                .clicked()
            {
                self.spawn_raster_caps_fetch(ctx);
            }
        });

        ui.add_space(6.0);
        match self.protocol {
            RasterOgcProtocol::Wms => self.draw_wms_selectors(ui),
            RasterOgcProtocol::Wmts => self.draw_wmts_selectors(ui),
        }

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(strings::OGC_CATEGORY_LABEL);
            ui.radio_value(
                &mut self.raster_category,
                SourceCategory::Basemap,
                strings::LAYERS_BASEMAPS,
            );
            ui.radio_value(
                &mut self.raster_category,
                SourceCategory::Overlay,
                strings::LAYERS_OVERLAYS,
            );
        });

        ui.add_space(4.0);
        ui.label(strings::OGC_DISPLAY_NAME_LABEL);
        ui.add(TextEdit::singleline(&mut self.raster_display_name).desired_width(480.0));
    }

    fn draw_wms_selectors(&mut self, ui: &mut egui::Ui) {
        let Some(caps) = &self.wms_caps else {
            return;
        };
        if caps.layers.is_empty() {
            return;
        }
        let layer_idx = self.selected_layer_idx.min(caps.layers.len() - 1);
        self.selected_layer_idx = layer_idx;
        let current_layer = &caps.layers[layer_idx];

        ui.horizontal(|ui| {
            ui.label(strings::OGC_LAYER_LABEL);
            ComboBox::from_id_salt("wms_layer_combo")
                .selected_text(format!("{} ({})", current_layer.title, current_layer.name))
                .width(360.0)
                .show_ui(ui, |ui| {
                    for (idx, layer) in caps.layers.iter().enumerate() {
                        if ui
                            .selectable_value(
                                &mut self.selected_layer_idx,
                                idx,
                                format!("{} ({})", layer.title, layer.name),
                            )
                            .clicked()
                        {
                            self.selected_style_idx = 0;
                            self.raster_display_name.clone_from(&layer.title);
                        }
                    }
                });
        });

        let layer = &caps.layers[self.selected_layer_idx.min(caps.layers.len() - 1)];
        if !layer.styles.is_empty() {
            let s_idx = self.selected_style_idx.min(layer.styles.len() - 1);
            self.selected_style_idx = s_idx;
            ui.horizontal(|ui| {
                ui.label(strings::OGC_STYLE_LABEL);
                ComboBox::from_id_salt("wms_style_combo")
                    .selected_text(&layer.styles[s_idx].title)
                    .show_ui(ui, |ui| {
                        for (idx, st) in layer.styles.iter().enumerate() {
                            ui.selectable_value(&mut self.selected_style_idx, idx, &st.title);
                        }
                    });
            });
        }

        if !caps.formats.is_empty() {
            let f_idx = self.selected_format_idx.min(caps.formats.len() - 1);
            self.selected_format_idx = f_idx;
            ui.horizontal(|ui| {
                ui.label(strings::OGC_FORMAT_LABEL);
                ComboBox::from_id_salt("wms_format_combo")
                    .selected_text(&caps.formats[f_idx])
                    .show_ui(ui, |ui| {
                        for (idx, fmt) in caps.formats.iter().enumerate() {
                            ui.selectable_value(&mut self.selected_format_idx, idx, fmt);
                        }
                    });
            });
        }
    }

    fn draw_wmts_selectors(&mut self, ui: &mut egui::Ui) {
        let Some(caps) = &self.wmts_caps else {
            return;
        };
        if caps.layers.is_empty() {
            return;
        }
        let layer_idx = self.selected_layer_idx.min(caps.layers.len() - 1);
        self.selected_layer_idx = layer_idx;
        let current_layer = &caps.layers[layer_idx];

        ui.horizontal(|ui| {
            ui.label(strings::OGC_LAYER_LABEL);
            ComboBox::from_id_salt("wmts_layer_combo")
                .selected_text(format!(
                    "{} ({})",
                    current_layer.title, current_layer.identifier
                ))
                .width(360.0)
                .show_ui(ui, |ui| {
                    for (idx, layer) in caps.layers.iter().enumerate() {
                        if ui
                            .selectable_value(
                                &mut self.selected_layer_idx,
                                idx,
                                format!("{} ({})", layer.title, layer.identifier),
                            )
                            .clicked()
                        {
                            self.selected_style_idx = 0;
                            self.selected_format_idx = 0;
                            self.selected_matrix_idx = 0;
                            self.raster_display_name.clone_from(&layer.title);
                        }
                    }
                });
        });

        let layer = &caps.layers[self.selected_layer_idx.min(caps.layers.len() - 1)];
        if !layer.tile_matrix_sets.is_empty() {
            let m_idx = self
                .selected_matrix_idx
                .min(layer.tile_matrix_sets.len() - 1);
            self.selected_matrix_idx = m_idx;
            ui.horizontal(|ui| {
                ui.label(strings::OGC_MATRIX_SET_LABEL);
                ComboBox::from_id_salt("wmts_matrix_combo")
                    .selected_text(&layer.tile_matrix_sets[m_idx])
                    .show_ui(ui, |ui| {
                        for (idx, ms) in layer.tile_matrix_sets.iter().enumerate() {
                            ui.selectable_value(&mut self.selected_matrix_idx, idx, ms);
                        }
                    });
            });
        }

        if !layer.formats.is_empty() {
            let f_idx = self.selected_format_idx.min(layer.formats.len() - 1);
            self.selected_format_idx = f_idx;
            ui.horizontal(|ui| {
                ui.label(strings::OGC_FORMAT_LABEL);
                ComboBox::from_id_salt("wmts_format_combo")
                    .selected_text(&layer.formats[f_idx])
                    .show_ui(ui, |ui| {
                        for (idx, fmt) in layer.formats.iter().enumerate() {
                            ui.selectable_value(&mut self.selected_format_idx, idx, fmt);
                        }
                    });
            });
        }
    }

    fn draw_wfs_tab(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.label(strings::OGC_URL_LABEL);
        ui.horizontal(|ui| {
            ui.add(
                TextEdit::singleline(&mut self.wfs_url)
                    .desired_width(320.0)
                    .hint_text("https://servidor/geoserver/wfs"),
            );
            let btn_label = if self.loading_caps {
                strings::OGC_FETCHING
            } else {
                strings::OGC_FETCH_CAPS
            };
            if ui
                .add_enabled(!self.loading_caps, egui::Button::new(btn_label))
                .clicked()
            {
                self.spawn_wfs_caps_fetch(ctx);
            }
        });

        ui.add_space(6.0);
        if let Some(caps) = &self.wfs_caps
            && !caps.feature_types.is_empty()
        {
            let idx = self.wfs_selected_idx.min(caps.feature_types.len() - 1);
            self.wfs_selected_idx = idx;
            let ft = &caps.feature_types[idx];
            ui.horizontal(|ui| {
                ui.label(strings::OGC_LAYER_LABEL);
                ComboBox::from_id_salt("wfs_layer_combo")
                    .selected_text(format!("{} ({})", ft.title, ft.name))
                    .width(360.0)
                    .show_ui(ui, |ui| {
                        for (i, item) in caps.feature_types.iter().enumerate() {
                            if ui
                                .selectable_value(
                                    &mut self.wfs_selected_idx,
                                    i,
                                    format!("{} ({})", item.title, item.name),
                                )
                                .clicked()
                            {
                                self.wfs_display_name.clone_from(&item.title);
                            }
                        }
                    });
            });
        }

        ui.add_space(4.0);
        ui.label(strings::OGC_DISPLAY_NAME_LABEL);
        ui.add(TextEdit::singleline(&mut self.wfs_display_name).desired_width(480.0));

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(strings::OGC_WFS_TILE_ZOOM);
            ui.add(egui::Slider::new(&mut self.wfs_tile_zoom, 10..=16));
        });
    }

    fn draw_network_link_tab(&mut self, ui: &mut egui::Ui) {
        ui.label(strings::OGC_NETLINK_NAME);
        ui.add(
            TextEdit::singleline(&mut self.netlink_name)
                .desired_width(480.0)
                .hint_text("Monitoramento em Tempo Real"),
        );

        ui.add_space(6.0);
        ui.label(strings::OGC_NETLINK_URL);
        ui.add(
            TextEdit::singleline(&mut self.netlink_href)
                .desired_width(480.0)
                .hint_text("https://exemplo.org/camada.kml"),
        );

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(strings::OGC_NETLINK_INTERVAL);
            ui.add(egui::DragValue::new(&mut self.netlink_interval_secs).range(0..=86_400));
        });
    }

    fn spawn_raster_caps_fetch(&mut self, ctx: &egui::Context) {
        let base = self.wms_url.trim().to_owned();
        if base.is_empty() {
            self.error_message = Some(strings::OGC_ERR_URL_EMPTY.to_owned());
            return;
        }
        self.error_message = None;
        self.loading_caps = true;

        let url = build_capabilities_url(&base, self.protocol.service_param());
        let proto = self.protocol;
        let tx = self.caps_tx.clone();
        let wakeup = ctx.clone();

        std::thread::spawn(move || {
            let msg = match fetch_text_online(&url) {
                Ok(xml) => match proto {
                    RasterOgcProtocol::Wms => CapsFetchResult::Wms(parse_wms_capabilities(&xml)),
                    RasterOgcProtocol::Wmts => CapsFetchResult::Wmts(parse_wmts_capabilities(&xml)),
                },
                Err(err) => match proto {
                    RasterOgcProtocol::Wms => CapsFetchResult::Wms(Err(err)),
                    RasterOgcProtocol::Wmts => CapsFetchResult::Wmts(Err(err)),
                },
            };
            let _ = tx.send(msg);
            wakeup.request_repaint();
        });
    }

    fn spawn_wfs_caps_fetch(&mut self, ctx: &egui::Context) {
        let base = self.wfs_url.trim().to_owned();
        if base.is_empty() {
            self.error_message = Some(strings::OGC_ERR_URL_EMPTY.to_owned());
            return;
        }
        self.error_message = None;
        self.loading_caps = true;

        let url = build_capabilities_url(&base, "WFS");
        let tx = self.caps_tx.clone();
        let wakeup = ctx.clone();

        std::thread::spawn(move || {
            let msg = match fetch_text_online(&url) {
                Ok(xml) => CapsFetchResult::Wfs(parse_wfs_capabilities(&xml)),
                Err(err) => CapsFetchResult::Wfs(Err(err)),
            };
            let _ = tx.send(msg);
            wakeup.request_repaint();
        });
    }

    fn try_build_addition(&mut self) -> Option<OnlineLayerAddition> {
        self.error_message = None;
        match self.active_tab {
            OnlineLayerTab::WmsWmts => self.try_build_raster_source(),
            OnlineLayerTab::Wfs => self.try_build_wfs_layer(),
            OnlineLayerTab::NetworkLink => self.try_build_network_link(),
        }
    }

    fn try_build_raster_source(&mut self) -> Option<OnlineLayerAddition> {
        let base = self.wms_url.trim();
        if base.is_empty() {
            self.error_message = Some(strings::OGC_ERR_URL_EMPTY.to_owned());
            return None;
        }

        let mut source = match self.protocol {
            RasterOgcProtocol::Wms => {
                let Some(caps) = &self.wms_caps else {
                    self.error_message = Some(strings::OGC_ERR_NO_LAYER.to_owned());
                    return None;
                };
                let Some(layer) = caps.layers.get(self.selected_layer_idx) else {
                    self.error_message = Some(strings::OGC_ERR_NO_LAYER.to_owned());
                    return None;
                };
                let style = layer
                    .styles
                    .get(self.selected_style_idx)
                    .map(|s| s.name.as_str());
                let fmt = caps
                    .formats
                    .get(self.selected_format_idx)
                    .map_or("image/png", String::as_str);
                build_wms_tile_source(base, caps, layer, style, fmt, self.raster_category)
            }
            RasterOgcProtocol::Wmts => {
                let Some(caps) = &self.wmts_caps else {
                    self.error_message = Some(strings::OGC_ERR_NO_LAYER.to_owned());
                    return None;
                };
                let Some(layer) = caps.layers.get(self.selected_layer_idx) else {
                    self.error_message = Some(strings::OGC_ERR_NO_LAYER.to_owned());
                    return None;
                };
                let style = layer
                    .styles
                    .get(self.selected_style_idx)
                    .map(String::as_str);
                let fmt = layer
                    .formats
                    .get(self.selected_format_idx)
                    .map(String::as_str);
                let matrix = layer
                    .tile_matrix_sets
                    .get(self.selected_matrix_idx)
                    .map(String::as_str);
                build_wmts_tile_source(base, caps, layer, style, fmt, matrix, self.raster_category)
            }
        };

        let custom_name = self.raster_display_name.trim();
        if !custom_name.is_empty() {
            custom_name.clone_into(&mut source.name);
        }
        if let Err(err) = source.validate() {
            self.error_message = Some(err.to_string());
            return None;
        }
        Some(OnlineLayerAddition::TileSource(source))
    }

    fn try_build_wfs_layer(&mut self) -> Option<OnlineLayerAddition> {
        let base_url = self.wfs_url.trim().to_owned();
        if base_url.is_empty() {
            self.error_message = Some(strings::OGC_ERR_URL_EMPTY.to_owned());
            return None;
        }
        let (type_name, title, version) = {
            let Some(caps) = &self.wfs_caps else {
                self.error_message = Some(strings::OGC_ERR_NO_LAYER.to_owned());
                return None;
            };
            let Some(ft) = caps.feature_types.get(self.wfs_selected_idx) else {
                self.error_message = Some(strings::OGC_ERR_NO_LAYER.to_owned());
                return None;
            };
            (ft.name.clone(), ft.title.clone(), caps.version.clone())
        };

        let name = if self.wfs_display_name.trim().is_empty() {
            title
        } else {
            self.wfs_display_name.trim().to_owned()
        };
        let tile_zoom = self.wfs_tile_zoom;
        let id = self.next_unique_id("wfs", &type_name);
        Some(OnlineLayerAddition::WfsLayer(WfsLayerConfig {
            id,
            name,
            base_url,
            type_name,
            version,
            tile_zoom,
            max_features: 1000,
        }))
    }

    fn try_build_network_link(&mut self) -> Option<OnlineLayerAddition> {
        let name = self.netlink_name.trim().to_owned();
        if name.is_empty() {
            self.error_message = Some(strings::OGC_ERR_NAME_EMPTY.to_owned());
            return None;
        }
        let href = self.netlink_href.trim().to_owned();
        if !href.starts_with("http://") && !href.starts_with("https://") {
            self.error_message = Some(strings::OGC_ERR_URL_EMPTY.to_owned());
            return None;
        }
        let refresh_interval_secs = self.netlink_interval_secs;
        let id = self.next_unique_id("netlink", &name);
        Some(OnlineLayerAddition::NetworkLink(PersistedNetworkLink {
            id,
            name,
            href,
            refresh_interval_secs,
        }))
    }

    fn next_unique_id(&mut self, prefix: &str, seed: &str) -> String {
        let seq = self.next_id_seq;
        self.next_id_seq += 1;
        let slug: String = seed
            .chars()
            .filter_map(|c| {
                if c.is_ascii_alphanumeric() {
                    Some(c.to_ascii_lowercase())
                } else {
                    None
                }
            })
            .take(18)
            .collect();
        format!("{prefix}-{slug}-{seq}")
    }
}
