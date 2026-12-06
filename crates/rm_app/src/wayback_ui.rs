//! Barra de linha do tempo histórica para `Esri World Imagery Wayback`.

use crate::strings;
use crate::theme::Palette;
use egui::{
    Align2, Area, ComboBox, CornerRadius, Frame, Margin, Order, Rect, RichText, Stroke, vec2,
};
use egui_phosphor::regular as icons;
use rm_crs::TileCoord;
use rm_tiles::{SourceCategory, TileManager, TileScheme, TileSource, WaybackRelease};
use std::collections::HashSet;

/// Estado da linha do tempo histórica do Wayback.
#[derive(Debug, Default)]
#[allow(clippy::struct_excessive_bools)]
pub struct WaybackState {
    pub panel_open: bool,
    pub releases: Vec<WaybackRelease>,
    pub catalog_loading: bool,
    pub catalog_requested: bool,
    pub active_release_num: Option<u32>,
    pub only_local_changes: bool,
    pub local_change_releases: Option<HashSet<u32>>,
    pub last_local_tile: Option<(u8, u32, u32)>,
    pub local_loading: bool,
}

impl WaybackState {
    /// Abre/fecha o painel de linha do tempo e solicita o catálogo se necessário.
    pub fn toggle_panel(&mut self, mgr: Option<&TileManager>) {
        self.panel_open = !self.panel_open;
        if self.panel_open {
            self.ensure_catalog_loaded(mgr);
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
            m.load_wayback_catalog(false);
        }
    }

    /// Retorna a release histórica selecionada no momento, se houver.
    #[must_use]
    pub fn active_release(&self) -> Option<&WaybackRelease> {
        let num = self.active_release_num?;
        self.releases.iter().find(|r| r.release_num == num)
    }

    /// Constrói uma fonte de tiles dedicada para a release Wayback ativa.
    #[must_use]
    pub fn active_tile_source(&self) -> Option<TileSource> {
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
    ) {
        if !self.panel_open {
            return;
        }
        self.ensure_catalog_loaded(mgr);

        if self.only_local_changes {
            let tile_key = (center_tile.z, center_tile.x, center_tile.y);
            if self.last_local_tile != Some(tile_key) && !self.local_loading {
                self.last_local_tile = Some(tile_key);
                if let Some(m) = mgr {
                    let nums: Vec<u32> = self.releases.iter().map(|r| r.release_num).collect();
                    self.local_loading = true;
                    m.query_wayback_local_changes(nums, center_tile);
                }
            }
        }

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
                        self.draw_timeline_controls(ui, palette);
                    });
            });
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
            if ui
                .checkbox(&mut self.only_local_changes, strings::WAYBACK_LOCAL_CHANGES)
                .changed()
                && self.only_local_changes
            {
                self.last_local_tile = Some((center_tile.z, center_tile.x, center_tile.y));
                if let Some(m) = mgr {
                    let nums: Vec<u32> = self.releases.iter().map(|r| r.release_num).collect();
                    self.local_loading = true;
                    m.query_wayback_local_changes(nums, center_tile);
                }
            }
            if self.local_loading || self.catalog_loading {
                ui.add(egui::Spinner::new().size(12.0));
            }
            if ui
                .add_enabled(
                    self.active_release_num.is_some(),
                    egui::Button::new(strings::WAYBACK_CURRENT_IMG).small(),
                )
                .clicked()
            {
                self.active_release_num = None;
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

    fn draw_timeline_controls(&mut self, ui: &mut egui::Ui, palette: &Palette) {
        if self.catalog_loading && self.releases.is_empty() {
            ui.label(
                RichText::new(strings::WAYBACK_LOADING)
                    .small()
                    .color(palette.muted),
            );
            return;
        }

        let visible: Vec<(u32, String)> = self
            .visible_releases()
            .into_iter()
            .map(|r| (r.release_num, r.date_br.clone()))
            .collect();

        if visible.is_empty() {
            ui.label(
                RichText::new(strings::WAYBACK_NO_RELEASES)
                    .small()
                    .color(palette.muted),
            );
            return;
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
                self.active_release_num = Some(visible[idx].0);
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
                self.active_release_num = Some(visible[idx_slider].0);
                idx = idx_slider;
            }

            if ui
                .add_enabled(idx < max_idx, egui::Button::new("▶").small())
                .clicked()
            {
                idx = (idx + 1).min(max_idx);
                self.active_release_num = Some(visible[idx].0);
            }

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
                        self.active_release_num = None;
                    }
                    for (rel_num, date_br) in visible.iter().rev() {
                        if ui
                            .selectable_label(self.active_release_num == Some(*rel_num), date_br)
                            .clicked()
                        {
                            self.active_release_num = Some(*rel_num);
                        }
                    }
                });
        });
    }
}
