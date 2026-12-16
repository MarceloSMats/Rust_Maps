//! Barra de linha do tempo histórica para `Esri World Imagery Wayback`.

use crate::strings;
use crate::theme::Palette;
use egui::{
    Align2, Area, ComboBox, CornerRadius, Frame, Margin, Order, Rect, RichText, Stroke, vec2,
};
use egui_phosphor::regular as icons;
use rm_crs::TileCoord;
use rm_tiles::{
    EoxSentinelRelease, SourceCategory, TileManager, TileScheme, TileSource, WaybackRelease,
    embedded_eox_sentinel_releases,
};
use std::collections::HashSet;
use std::time::{Duration, Instant};

const LOCAL_CHANGES_DEBOUNCE: Duration = Duration::from_millis(350);

/// Ação retornada pela barra flutuante do Wayback para a janela principal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WaybackBarAction {
    #[default]
    None,
    RetryRelease,
    OpenNetworkSettings,
}

/// Provedor selecionado na barra de Imagens Históricas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HistoricalProvider {
    #[default]
    EsriWayback,
    EoxSentinel2,
}

/// Estado da linha do tempo histórica do Wayback.
#[derive(Debug)]
#[allow(clippy::struct_excessive_bools)]
pub struct WaybackState {
    pub panel_open: bool,
    pub provider: HistoricalProvider,
    pub releases: Vec<WaybackRelease>,
    pub catalog_loading: bool,
    pub catalog_requested: bool,
    pub catalog_error: Option<String>,
    pub active_release_num: Option<u32>,
    pub blocked_error: Option<String>,
    pub only_local_changes: bool,
    pub local_change_releases: Option<HashSet<u32>>,
    pub last_local_tile: Option<(u8, u32, u32)>,
    pub in_flight_local_tile: Option<(u8, u32, u32)>,
    pub pending_local_tile: Option<(TileCoord, Instant)>,
    pub local_loading: bool,
    pub local_error: Option<String>,
    pub eox_releases: Vec<EoxSentinelRelease>,
    pub eox_catalog_requested: bool,
    pub eox_catalog_loading: bool,
    pub active_eox_year: Option<u16>,
}

impl Default for WaybackState {
    fn default() -> Self {
        Self {
            panel_open: false,
            provider: HistoricalProvider::EsriWayback,
            releases: Vec::new(),
            catalog_loading: false,
            catalog_requested: false,
            catalog_error: None,
            active_release_num: None,
            blocked_error: None,
            only_local_changes: true,
            local_change_releases: None,
            last_local_tile: None,
            in_flight_local_tile: None,
            pending_local_tile: None,
            local_loading: false,
            local_error: None,
            eox_releases: embedded_eox_sentinel_releases(),
            eox_catalog_requested: false,
            eox_catalog_loading: false,
            active_eox_year: None,
        }
    }
}

impl HistoricalProvider {
    /// Rótulo exibido ao usuário para o provedor histórico.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::EsriWayback => strings::HISTORY_PROVIDER_WAYBACK,
            Self::EoxSentinel2 => strings::HISTORY_PROVIDER_EOX,
        }
    }
}

impl WaybackState {
    /// Abre/fecha o painel de linha do tempo e solicita o catálogo se necessário.
    pub fn toggle_panel(&mut self, mgr: Option<&TileManager>) {
        self.panel_open = !self.panel_open;
        if self.panel_open {
            match self.provider {
                HistoricalProvider::EsriWayback => self.ensure_catalog_loaded(mgr),
                HistoricalProvider::EoxSentinel2 => self.ensure_eox_catalog_loaded(mgr),
            }
        }
    }

    /// Garante que o catálogo de releases seja carregado (cache SQLite ou rede).
    pub fn ensure_catalog_loaded(&mut self, mgr: Option<&TileManager>) {
        if self.catalog_requested || self.catalog_loading || !self.releases.is_empty() {
            return;
        }
        if let Some(m) = mgr {
            self.catalog_requested = true;
            self.catalog_loading = true;
            self.catalog_error = None;
            m.load_wayback_catalog(false);
        }
    }

    /// Garante que a lista dinâmica de mosaicos anuais EOX Sentinel-2 seja verificada em segundo plano.
    pub fn ensure_eox_catalog_loaded(&mut self, mgr: Option<&TileManager>) {
        if self.eox_catalog_requested || self.eox_catalog_loading {
            return;
        }
        if let Some(m) = mgr {
            self.eox_catalog_requested = true;
            self.eox_catalog_loading = true;
            m.load_eox_history_catalog(false);
        }
    }

    /// Alterna o provedor ativo na barra de imagens históricas.
    pub fn switch_provider(&mut self, provider: HistoricalProvider, mgr: Option<&TileManager>) {
        self.provider = provider;
        self.blocked_error = None;
        self.local_error = None;
        match provider {
            HistoricalProvider::EsriWayback => {
                self.ensure_catalog_loaded(mgr);
            }
            HistoricalProvider::EoxSentinel2 => {
                self.ensure_eox_catalog_loaded(mgr);
                if self.active_eox_year.is_none() {
                    self.active_eox_year = self.eox_releases.last().map(|r| r.sort_year);
                }
            }
        }
    }

    /// Limpa a seleção histórica de ambos os provedores e retorna à imagem atual.
    pub fn clear_active_imagery(&mut self) {
        self.set_active_release(None);
        self.set_active_eox_year(None);
    }

    /// Indica se há alguma imagem histórica selecionada (Wayback ou EOX Sentinel-2).
    #[must_use]
    pub const fn is_active(&self) -> bool {
        match self.provider {
            HistoricalProvider::EsriWayback => self.active_release_num.is_some(),
            HistoricalProvider::EoxSentinel2 => self.active_eox_year.is_some(),
        }
    }

    /// Atualiza o ano selecionado no provedor EOX Sentinel-2 e limpa avisos de bloqueio.
    pub fn set_active_eox_year(&mut self, year: Option<u16>) {
        if self.active_eox_year != year || year.is_none() {
            self.blocked_error = None;
        }
        self.active_eox_year = year;
    }

    /// Retorna o mosaico EOX selecionado no momento, se o provedor ativo for `EoxSentinel2`.
    #[must_use]
    pub fn active_eox_release(&self) -> Option<&EoxSentinelRelease> {
        if self.provider != HistoricalProvider::EoxSentinel2 {
            return None;
        }
        let year = self.active_eox_year?;
        self.eox_releases.iter().find(|r| r.sort_year == year)
    }

    /// Texto de status compacto exibido na aba Camadas quando uma imagem histórica está ativa.
    #[must_use]
    pub fn active_badge_text(&self) -> Option<String> {
        match self.provider {
            HistoricalProvider::EsriWayback => self
                .active_release()
                .map(|rel| format!("{}: {}", strings::WAYBACK_ACTIVE_BADGE, rel.date_br)),
            HistoricalProvider::EoxSentinel2 => self
                .active_eox_release()
                .map(|rel| format!("{}: {}", strings::EOX_HISTORY_ACTIVE_BADGE, rel.label)),
        }
    }

    /// Aplica o resultado da atualização do catálogo EOX preservando anos já carregados em falha.
    pub fn apply_eox_catalog_result(&mut self, releases: Result<Vec<EoxSentinelRelease>, String>) {
        self.eox_catalog_loading = false;
        match releases {
            Ok(list) if !list.is_empty() => {
                self.eox_releases = list;
                self.eox_catalog_requested = true;
                if self.provider == HistoricalProvider::EoxSentinel2
                    && self
                        .active_eox_year
                        .is_some_and(|y| !self.eox_releases.iter().any(|r| r.sort_year == y))
                {
                    self.active_eox_year = self.eox_releases.last().map(|r| r.sort_year);
                }
            }
            Ok(_) | Err(_) => {
                self.eox_catalog_requested = false;
            }
        }
    }

    /// Atualiza a release selecionada e limpa o aviso de bloqueio anterior.
    pub fn set_active_release(&mut self, release_num: Option<u32>) {
        if self.active_release_num != release_num || release_num.is_none() {
            self.blocked_error = None;
        }
        self.active_release_num = release_num;
    }

    /// Retorna o `source_id` correspondente à imagem histórica ativa, se houver.
    #[must_use]
    pub fn active_source_id(&self) -> Option<String> {
        match self.provider {
            HistoricalProvider::EsriWayback => self
                .active_release_num
                .map(|num| format!("esri-wayback-{num}")),
            HistoricalProvider::EoxSentinel2 => {
                self.active_eox_year.map(|year| format!("eox-s2-{year}"))
            }
        }
    }

    /// Aplica o resultado do carregamento do catálogo Wayback, liberando nova tentativa em falha.
    pub fn apply_catalog_result(&mut self, releases: Result<Vec<WaybackRelease>, String>) {
        self.catalog_loading = false;
        match releases {
            Ok(list) if !list.is_empty() => {
                self.releases = list;
                self.catalog_error = None;
                self.catalog_requested = true;
            }
            Ok(_) => {
                self.catalog_requested = false;
                self.catalog_error = Some(strings::WAYBACK_NO_RELEASES.to_owned());
            }
            Err(err) => {
                self.catalog_requested = false;
                self.catalog_error = Some(err);
            }
        }
    }

    /// Solicita novamente o catálogo Wayback ignorando falha anterior.
    pub fn retry_catalog(&mut self, mgr: Option<&TileManager>) {
        self.catalog_error = None;
        if let Some(m) = mgr {
            self.catalog_requested = true;
            self.catalog_loading = true;
            m.load_wayback_catalog(true);
        }
    }

    /// Registra erro de acesso bloqueado (HTTP 403) se corresponder à release ativa.
    pub fn note_source_blocked(&mut self, source_id: &str, detail: String) {
        if self.active_source_id().as_deref() == Some(source_id) {
            self.blocked_error = Some(detail);
        }
    }

    /// Limpa o aviso de bloqueio quando a release ativa volta a entregar tiles.
    pub fn clear_blocked_if_matches(&mut self, source_id: &str) {
        if self.active_source_id().as_deref() == Some(source_id) {
            self.blocked_error = None;
        }
    }

    /// Dispara a consulta assíncrona de alterações visuais locais para `coord`.
    pub fn trigger_local_changes_query(&mut self, mgr: Option<&TileManager>, coord: TileCoord) {
        if self.releases.is_empty() {
            return;
        }
        if let Some(m) = mgr {
            self.in_flight_local_tile = Some((coord.z, coord.x, coord.y));
            self.pending_local_tile = None;
            self.local_loading = true;
            self.local_error = None;
            m.query_wayback_local_changes(self.releases.clone(), coord);
        }
    }

    /// Aplica o resultado do filtro de alterações locais, descartando respostas obsoletas.
    pub fn apply_local_changes(
        &mut self,
        coord: TileCoord,
        release_nums: Vec<u32>,
        error: Option<String>,
    ) {
        let key = (coord.z, coord.x, coord.y);
        self.local_loading = false;
        if self
            .in_flight_local_tile
            .is_some_and(|expected| expected != key)
        {
            self.in_flight_local_tile = None;
            return;
        }
        self.in_flight_local_tile = None;
        self.last_local_tile = Some(key);
        if let Some(err) = error {
            self.local_error = Some(err);
        } else {
            self.local_error = None;
            self.local_change_releases = Some(release_nums.into_iter().collect());
        }
    }

    /// Retorna a release histórica Wayback selecionada no momento, se houver.
    #[must_use]
    pub fn active_release(&self) -> Option<&WaybackRelease> {
        if self.provider != HistoricalProvider::EsriWayback {
            return None;
        }
        let num = self.active_release_num?;
        self.releases.iter().find(|r| r.release_num == num)
    }

    /// Constrói uma fonte de tiles dedicada para a imagem histórica ativa (Wayback ou EOX).
    #[must_use]
    pub fn active_tile_source(&self) -> Option<TileSource> {
        match self.provider {
            HistoricalProvider::EsriWayback => {
                let rel = self.active_release()?;
                Some(TileSource {
                    id: format!("esri-wayback-{}", rel.release_num),
                    name: rel.title.clone(),
                    category: SourceCategory::Basemap,
                    scheme: TileScheme::Xyz,
                    url_template: rel.tile_url_template.clone(),
                    subdomains: Vec::new(),
                    min_zoom: 0,
                    max_zoom: 19,
                    attribution: format!("Esri Wayback ({})", rel.date_br),
                    built_in: true,
                })
            }
            HistoricalProvider::EoxSentinel2 => self
                .active_eox_release()
                .map(EoxSentinelRelease::to_tile_source),
        }
    }

    /// Retorna a `metadataLayerUrl` da release ativa, se existir.
    #[must_use]
    pub fn active_metadata_url(&self) -> Option<&str> {
        self.active_release()
            .and_then(|r| r.metadata_layer_url.as_deref())
    }

    /// Releases visíveis conforme o filtro de alterações locais.
    #[must_use]
    pub fn visible_releases(&self) -> Vec<&WaybackRelease> {
        if self.only_local_changes
            && let Some(local) = &self.local_change_releases
        {
            return self
                .releases
                .iter()
                .filter(|r| local.contains(&r.release_num))
                .collect();
        }
        self.releases.iter().collect()
    }

    /// Renderiza a barra flutuante discreta de linha do tempo sobre o mapa.
    pub fn draw_floating_bar(
        &mut self,
        ctx: &egui::Context,
        map_rect: Rect,
        palette: &Palette,
        mgr: Option<&TileManager>,
        center_tile: TileCoord,
    ) -> WaybackBarAction {
        if !self.panel_open {
            return WaybackBarAction::None;
        }
        match self.provider {
            HistoricalProvider::EsriWayback => {
                self.ensure_catalog_loaded(mgr);
                self.sync_local_changes_filter(ctx, mgr, center_tile);
            }
            HistoricalProvider::EoxSentinel2 => {
                self.ensure_eox_catalog_loaded(mgr);
            }
        }

        let mut action = WaybackBarAction::None;
        Area::new(egui::Id::unique("rm_wayback_timeline"))
            .order(Order::Foreground)
            .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -48.0))
            .constrain_to(map_rect)
            .show(ctx, |ui| {
                Frame::new()
                    .fill(palette.map_overlay_bg)
                    .stroke(Stroke::new(1.0, palette.accent.gamma_multiply(0.6)))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        self.draw_header_row(ui, palette, mgr, center_tile);
                        ui.add_space(4.0);
                        action = self.draw_timeline_controls(ui, palette, mgr, center_tile);
                        if let Some(detail) = self.blocked_error.clone() {
                            ui.add_space(4.0);
                            let block_action = self.draw_blocked_warning_row(ui, &detail, mgr);
                            if block_action != WaybackBarAction::None {
                                action = block_action;
                            }
                        }
                    });
            });
        action
    }

    fn sync_local_changes_filter(
        &mut self,
        ctx: &egui::Context,
        mgr: Option<&TileManager>,
        center_tile: TileCoord,
    ) {
        if !self.only_local_changes || self.releases.is_empty() || self.local_loading {
            return;
        }
        let tile_key = (center_tile.z, center_tile.x, center_tile.y);
        if self.last_local_tile.is_none() && self.local_error.is_none() {
            self.trigger_local_changes_query(mgr, center_tile);
            return;
        }
        if self.last_local_tile == Some(tile_key) {
            self.pending_local_tile = None;
            return;
        }
        if let Some((pending_coord, since)) = self.pending_local_tile
            && (pending_coord.z, pending_coord.x, pending_coord.y) == tile_key
        {
            let elapsed = since.elapsed();
            if elapsed >= LOCAL_CHANGES_DEBOUNCE {
                self.trigger_local_changes_query(mgr, center_tile);
            } else {
                ctx.request_repaint_after(LOCAL_CHANGES_DEBOUNCE.saturating_sub(elapsed));
            }
        } else {
            self.pending_local_tile = Some((center_tile, Instant::now()));
            ctx.request_repaint_after(LOCAL_CHANGES_DEBOUNCE);
        }
    }

    fn draw_blocked_warning_row(
        &mut self,
        ui: &mut egui::Ui,
        detail: &str,
        mgr: Option<&TileManager>,
    ) -> WaybackBarAction {
        let mut action = WaybackBarAction::None;
        let warn = ui.visuals().warn_fg_color;
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!(
                    "{} {}",
                    icons::WARNING,
                    strings::WAYBACK_BLOCKED_HINT
                ))
                .small()
                .color(warn),
            )
            .on_hover_text(detail);
            if self.provider == HistoricalProvider::EsriWayback
                && ui.small_button(strings::WAYBACK_USE_EOX_BTN).clicked()
            {
                self.switch_provider(HistoricalProvider::EoxSentinel2, mgr);
                return;
            }
            if ui.small_button(strings::WAYBACK_RETRY).clicked() {
                self.blocked_error = None;
                action = WaybackBarAction::RetryRelease;
            }
            if ui
                .small_button(strings::WAYBACK_OPEN_NET_SETTINGS)
                .clicked()
            {
                action = WaybackBarAction::OpenNetworkSettings;
            }
        });
        action
    }

    fn draw_header_row(
        &mut self,
        ui: &mut egui::Ui,
        palette: &Palette,
        mgr: Option<&TileManager>,
        center_tile: TileCoord,
    ) {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!(
                    "{} {}",
                    icons::CLOCK_COUNTER_CLOCKWISE,
                    strings::WAYBACK_TITLE
                ))
                .small()
                .strong()
                .color(palette.text),
            );
            for prov in [
                HistoricalProvider::EsriWayback,
                HistoricalProvider::EoxSentinel2,
            ] {
                if ui
                    .selectable_label(self.provider == prov, prov.label())
                    .clicked()
                    && self.provider != prov
                {
                    self.switch_provider(prov, mgr);
                }
            }
            match self.provider {
                HistoricalProvider::EsriWayback => {
                    if ui
                        .checkbox(&mut self.only_local_changes, strings::WAYBACK_LOCAL_CHANGES)
                        .changed()
                    {
                        if self.only_local_changes {
                            self.last_local_tile = None;
                            self.local_change_releases = None;
                            self.local_error = None;
                            self.trigger_local_changes_query(mgr, center_tile);
                        } else {
                            self.local_error = None;
                            self.pending_local_tile = None;
                        }
                    }
                    if self.local_loading || self.catalog_loading {
                        ui.add(egui::Spinner::new().size(12.0));
                    }
                }
                HistoricalProvider::EoxSentinel2 => {
                    ui.label(
                        RichText::new(strings::EOX_HISTORY_RESOLUTION_HINT)
                            .small()
                            .color(palette.muted),
                    );
                    if self.eox_catalog_loading {
                        ui.add(egui::Spinner::new().size(12.0));
                    }
                }
            }
            if ui
                .add_enabled(
                    self.is_active(),
                    egui::Button::new(strings::WAYBACK_CURRENT_IMG).small(),
                )
                .clicked()
            {
                self.clear_active_imagery();
            }
            if ui
                .small_button("×")
                .on_hover_text(strings::WAYBACK_CLOSE)
                .clicked()
            {
                self.panel_open = false;
            }
        });
    }

    fn draw_timeline_controls(
        &mut self,
        ui: &mut egui::Ui,
        palette: &Palette,
        mgr: Option<&TileManager>,
        center_tile: TileCoord,
    ) -> WaybackBarAction {
        if self.provider == HistoricalProvider::EoxSentinel2 {
            self.draw_eox_timeline_controls(ui, palette);
            return WaybackBarAction::None;
        }
        if self.catalog_loading && self.releases.is_empty() {
            ui.label(
                RichText::new(strings::WAYBACK_LOADING)
                    .small()
                    .color(palette.muted),
            );
            return WaybackBarAction::None;
        }

        if self.only_local_changes
            && self.local_loading
            && self.local_change_releases.is_none()
            && !self.releases.is_empty()
        {
            ui.label(
                RichText::new(strings::WAYBACK_LOCAL_LOADING)
                    .small()
                    .color(palette.muted),
            );
            return WaybackBarAction::None;
        }

        if self.only_local_changes
            && self.local_change_releases.is_none()
            && let Some(err) = self.local_error.clone()
            && !self.releases.is_empty()
        {
            return self.draw_local_error_row(ui, &err, mgr, center_tile);
        }

        let visible: Vec<(u32, String)> = self
            .visible_releases()
            .into_iter()
            .map(|r| (r.release_num, r.date_br.clone()))
            .collect();

        if visible.is_empty() {
            return self.draw_empty_timeline_row(ui, palette, mgr, center_tile);
        }

        let max_idx = visible.len() - 1;
        let mut idx = self
            .active_release_num
            .and_then(|num| visible.iter().position(|(r, _)| *r == num))
            .unwrap_or(max_idx);

        ui.horizontal(|ui| {
            if ui
                .add_enabled(idx > 0, egui::Button::new("◀").small())
                .clicked()
            {
                idx = idx.saturating_sub(1);
                self.set_active_release(Some(visible[idx].0));
            }

            let mut idx_slider = idx;
            if ui
                .add(
                    egui::Slider::new(&mut idx_slider, 0..=max_idx)
                        .show_value(false)
                        .trailing_fill(true),
                )
                .changed()
            {
                self.set_active_release(Some(visible[idx_slider].0));
                idx = idx_slider;
            }

            if ui
                .add_enabled(idx < max_idx, egui::Button::new("▶").small())
                .clicked()
            {
                idx = (idx + 1).min(max_idx);
                self.set_active_release(Some(visible[idx].0));
            }

            self.draw_release_combobox(ui, &visible);

            let count_text = if visible.len() == 1 {
                "1 data".to_owned()
            } else {
                format!("{} datas", visible.len())
            };
            ui.label(RichText::new(count_text).small().color(palette.muted));
        });
        WaybackBarAction::None
    }

    fn draw_eox_timeline_controls(&mut self, ui: &mut egui::Ui, palette: &Palette) {
        let items: Vec<(u16, String)> = self
            .eox_releases
            .iter()
            .map(|r| (r.sort_year, r.label.clone()))
            .collect();
        if items.is_empty() {
            return;
        }
        let max_idx = items.len() - 1;
        let mut idx = self
            .active_eox_year
            .and_then(|year| items.iter().position(|(y, _)| *y == year))
            .unwrap_or(max_idx);

        ui.horizontal(|ui| {
            if ui
                .add_enabled(idx > 0, egui::Button::new("◀").small())
                .clicked()
            {
                idx = idx.saturating_sub(1);
                self.set_active_eox_year(Some(items[idx].0));
            }

            let mut idx_slider = idx;
            if ui
                .add(
                    egui::Slider::new(&mut idx_slider, 0..=max_idx)
                        .show_value(false)
                        .trailing_fill(true),
                )
                .changed()
            {
                self.set_active_eox_year(Some(items[idx_slider].0));
                idx = idx_slider;
            }

            if ui
                .add_enabled(idx < max_idx, egui::Button::new("▶").small())
                .clicked()
            {
                idx = (idx + 1).min(max_idx);
                self.set_active_eox_year(Some(items[idx].0));
            }

            let current_text = self.active_eox_release().map_or_else(
                || strings::WAYBACK_CURRENT_IMG.to_owned(),
                |r| r.label.clone(),
            );
            ComboBox::from_id_salt("eox_release_combo")
                .selected_text(current_text)
                .width(110.0)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(
                            self.active_eox_year.is_none(),
                            strings::WAYBACK_CURRENT_IMG,
                        )
                        .clicked()
                    {
                        self.set_active_eox_year(None);
                    }
                    for (year, label) in items.iter().rev() {
                        if ui
                            .selectable_label(self.active_eox_year == Some(*year), label)
                            .clicked()
                        {
                            self.set_active_eox_year(Some(*year));
                        }
                    }
                });

            let count_text = if items.len() == 1 {
                "1 ano".to_owned()
            } else {
                format!("{} anos", items.len())
            };
            ui.label(RichText::new(count_text).small().color(palette.muted));
        });
    }

    fn draw_release_combobox(&mut self, ui: &mut egui::Ui, visible: &[(u32, String)]) {
        let current_text = self.active_release().map_or_else(
            || strings::WAYBACK_CURRENT_IMG.to_owned(),
            |r| r.date_br.clone(),
        );
        ComboBox::from_id_salt("wayback_release_combo")
            .selected_text(current_text)
            .width(120.0)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(
                        self.active_release_num.is_none(),
                        strings::WAYBACK_CURRENT_IMG,
                    )
                    .clicked()
                {
                    self.set_active_release(None);
                }
                for (rel_num, date_br) in visible.iter().rev() {
                    if ui
                        .selectable_label(self.active_release_num == Some(*rel_num), date_br)
                        .clicked()
                    {
                        self.set_active_release(Some(*rel_num));
                    }
                }
            });
    }

    fn draw_local_error_row(
        &mut self,
        ui: &mut egui::Ui,
        err: &str,
        mgr: Option<&TileManager>,
        center_tile: TileCoord,
    ) -> WaybackBarAction {
        let mut action = WaybackBarAction::None;
        let warn = ui.visuals().warn_fg_color;
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("{} {err}", icons::WARNING))
                    .small()
                    .color(warn),
            );
            if ui.small_button(strings::WAYBACK_USE_EOX_BTN).clicked() {
                self.switch_provider(HistoricalProvider::EoxSentinel2, mgr);
                return;
            }
            if ui.small_button(strings::WAYBACK_RETRY).clicked() {
                self.trigger_local_changes_query(mgr, center_tile);
            }
            if ui
                .small_button(strings::WAYBACK_OPEN_NET_SETTINGS)
                .clicked()
            {
                action = WaybackBarAction::OpenNetworkSettings;
            }
        });
        action
    }

    fn draw_empty_timeline_row(
        &mut self,
        ui: &mut egui::Ui,
        palette: &Palette,
        mgr: Option<&TileManager>,
        center_tile: TileCoord,
    ) -> WaybackBarAction {
        let mut action = WaybackBarAction::None;
        ui.horizontal(|ui| {
            let (msg, color) = if self.releases.is_empty() {
                match &self.catalog_error {
                    Some(err) => (err.as_str(), ui.visuals().warn_fg_color),
                    None => (strings::WAYBACK_NO_RELEASES, palette.muted),
                }
            } else if let Some(err) = &self.local_error {
                (err.as_str(), ui.visuals().warn_fg_color)
            } else {
                (strings::WAYBACK_NO_LOCAL_CHANGES, palette.muted)
            };
            ui.label(RichText::new(msg).small().color(color));
            if (self.catalog_error.is_some() || self.local_error.is_some())
                && ui.small_button(strings::WAYBACK_USE_EOX_BTN).clicked()
            {
                self.switch_provider(HistoricalProvider::EoxSentinel2, mgr);
                return;
            }
            if ui.small_button(strings::WAYBACK_RETRY).clicked() {
                if self.releases.is_empty() {
                    self.retry_catalog(mgr);
                } else {
                    self.trigger_local_changes_query(mgr, center_tile);
                }
            }
            if ui
                .small_button(strings::WAYBACK_OPEN_NET_SETTINGS)
                .clicked()
            {
                action = WaybackBarAction::OpenNetworkSettings;
            }
        });
        action
    }
}
