//! Janela "Sobre o `RustMaps`" com diagnóstico de orçamento de memória, atribuições e licenças.

use crate::strings;
use crate::theme::Palette;
use egui::{Align, CornerRadius, Grid, Layout, RichText, ScrollArea, Stroke, TextEdit, Window};
use rm_tiles::BasemapCatalog;
use std::sync::OnceLock;

const RAW_THIRD_PARTY_LICENSES: &str = include_str!("../../../assets/THIRD_PARTY_LICENSES.txt");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AboutTab {
    #[default]
    General,
    Attributions,
    Licenses,
}

#[derive(Debug, Clone)]
struct ThirdPartyEntry {
    name: &'static str,
    version: &'static str,
    license: &'static str,
    repository: &'static str,
    name_lower: String,
    license_lower: String,
}

fn third_party_entries() -> &'static [ThirdPartyEntry] {
    static CACHE: OnceLock<Vec<ThirdPartyEntry>> = OnceLock::new();
    CACHE.get_or_init(|| {
        RAW_THIRD_PARTY_LICENSES
            .lines()
            .filter_map(|line| {
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    return None;
                }
                let mut parts = trimmed.splitn(4, '|');
                let name = parts.next()?.trim();
                let version = parts.next()?.trim();
                let license = parts.next()?.trim();
                let repository = parts.next().unwrap_or("").trim();
                Some(ThirdPartyEntry {
                    name,
                    version,
                    license,
                    repository,
                    name_lower: name.to_ascii_lowercase(),
                    license_lower: license.to_ascii_lowercase(),
                })
            })
            .collect()
    })
}

/// Métricas instantâneas de orçamento de memória exibidas na aba "Sobre".
#[derive(Debug, Clone, Copy, Default)]
pub struct AboutDiagnostics {
    pub workspace_bytes: u64,
    pub rtree_bytes: u64,
    pub gpu_tiles_bytes: u64,
    pub gpu_tiles_count: usize,
    pub gpu_vectors_bytes: u64,
    pub gpu_vectors_count: usize,
    pub disk_cache_bytes: u64,
    pub disk_cache_limit_bytes: u64,
}

/// Estado do diálogo "Sobre o `RustMaps`".
#[derive(Debug, Default)]
pub struct AboutDialogState {
    pub open: bool,
    pub active_tab: AboutTab,
    pub license_filter: String,
    copied_notice: bool,
}

impl AboutDialogState {
    /// Abre o diálogo na aba principal.
    pub fn show_general(&mut self) {
        self.open = true;
        self.active_tab = AboutTab::General;
        self.copied_notice = false;
    }

    /// Renderiza o diálogo modal/flutuante quando aberto.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        palette: &Palette,
        catalog: &BasemapCatalog,
        diag: &AboutDiagnostics,
    ) {
        let mut open = self.open;
        if !open {
            return;
        }
        let mut close_clicked = false;

        Window::new(strings::ACT_ABOUT)
            .open(&mut open)
            .resizable(true)
            .collapsible(false)
            .default_size([560.0, 440.0])
            .min_width(440.0)
            .min_height(340.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(
                        &mut self.active_tab,
                        AboutTab::General,
                        strings::ABOUT_TAB_GENERAL,
                    );
                    ui.selectable_value(
                        &mut self.active_tab,
                        AboutTab::Attributions,
                        strings::ABOUT_TAB_ATTRIBUTIONS,
                    );
                    ui.selectable_value(
                        &mut self.active_tab,
                        AboutTab::Licenses,
                        strings::ABOUT_TAB_LICENSES,
                    );
                });
                ui.separator();

                let body_height = (ui.available_height() - 36.0).max(160.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), body_height),
                    Layout::top_down(Align::Min),
                    |ui| match self.active_tab {
                        AboutTab::General => draw_general_tab(ui, palette, diag),
                        AboutTab::Attributions => draw_attributions_tab(ui, palette, catalog),
                        AboutTab::Licenses => self.draw_licenses_tab(ui, ctx, palette),
                    },
                );

                ui.separator();
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button(strings::CLOSE).clicked() {
                        close_clicked = true;
                        ui.close();
                    }
                });
            });

        self.open = open && !close_clicked;
    }

    fn draw_licenses_tab(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, palette: &Palette) {
        let entries = third_party_entries();
        let filter_lower = self.license_filter.trim().to_ascii_lowercase();
        let filtered: Vec<&ThirdPartyEntry> = if filter_lower.is_empty() {
            entries.iter().collect()
        } else {
            entries
                .iter()
                .filter(|e| {
                    e.name_lower.contains(&filter_lower) || e.license_lower.contains(&filter_lower)
                })
                .collect()
        };

        ui.horizontal(|ui| {
            ui.add(
                TextEdit::singleline(&mut self.license_filter)
                    .hint_text(strings::ABOUT_LICENSES_SEARCH_HINT)
                    .desired_width(240.0),
            );
            ui.label(
                RichText::new(format!(
                    "{}/{} {}",
                    filtered.len(),
                    entries.len(),
                    strings::ABOUT_LICENSES_COUNT
                ))
                .small()
                .weak(),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button(strings::ABOUT_LICENSES_COPY_ALL).clicked() {
                    ctx.copy_text(RAW_THIRD_PARTY_LICENSES.to_owned());
                    self.copied_notice = true;
                }
            });
        });

        if self.copied_notice {
            ui.label(
                RichText::new(strings::ABOUT_LICENSES_COPIED)
                    .small()
                    .color(palette.accent),
            );
        }

        ui.add_space(4.0);
        ScrollArea::vertical()
            .id_salt("about_licenses_scroll")
            .auto_shrink([false, false])
            .show_rows(ui, 24.0, filtered.len(), |ui, row_range| {
                for entry in &filtered[row_range] {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("{} v{}", entry.name, entry.version)).strong(),
                        );
                        egui::Frame::NONE
                            .fill(palette.faint)
                            .stroke(Stroke::new(1.0, palette.border))
                            .corner_radius(CornerRadius::same(4))
                            .inner_margin(egui::Margin::symmetric(6, 1))
                            .show(ui, |ui| {
                                ui.label(RichText::new(entry.license).small());
                            });
                        if !entry.repository.is_empty() {
                            ui.hyperlink_to("↗", entry.repository);
                        }
                    });
                }
            });
    }
}

fn draw_general_tab(ui: &mut egui::Ui, palette: &Palette, diag: &AboutDiagnostics) {
    ui.heading(strings::APP_NAME);
    ui.label(RichText::new(strings::APP_TAGLINE).small().weak());
    ui.add_space(4.0);
    ui.label(format!(
        "{}: {}",
        strings::ABOUT_VERSION,
        env!("CARGO_PKG_VERSION")
    ));
    ui.label(RichText::new(strings::ABOUT_LICENSE).small());
    let repo = env!("CARGO_PKG_REPOSITORY");
    if !repo.is_empty() {
        ui.horizontal(|ui| {
            ui.label(format!("{}:", strings::ABOUT_REPOSITORY));
            ui.hyperlink(repo);
        });
    }
    ui.add_space(6.0);
    ui.label(strings::ABOUT_BODY);
    ui.add_space(10.0);

    egui::Frame::NONE
        .fill(palette.faint)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.label(RichText::new(strings::ABOUT_DIAGNOSTICS_TITLE).strong());
            ui.add_space(4.0);
            Grid::new("about_memory_budget_grid")
                .num_columns(2)
                .spacing([16.0, 4.0])
                .show(ui, |ui| {
                    ui.label(strings::ABOUT_MEM_WORKSPACE);
                    ui.label(format_bytes(diag.workspace_bytes));
                    ui.end_row();

                    ui.label(strings::ABOUT_MEM_RTREE);
                    ui.label(format_bytes(diag.rtree_bytes));
                    ui.end_row();

                    ui.label(strings::ABOUT_MEM_GPU_TILES);
                    ui.label(format!(
                        "{} ({} tiles)",
                        format_bytes(diag.gpu_tiles_bytes),
                        diag.gpu_tiles_count
                    ));
                    ui.end_row();

                    ui.label(strings::ABOUT_MEM_GPU_VECTORS);
                    ui.label(format!(
                        "{} ({} camadas)",
                        format_bytes(diag.gpu_vectors_bytes),
                        diag.gpu_vectors_count
                    ));
                    ui.end_row();

                    ui.label(strings::ABOUT_MEM_DISK_CACHE);
                    ui.label(format!(
                        "{} / {}",
                        format_bytes(diag.disk_cache_bytes),
                        format_bytes(diag.disk_cache_limit_bytes)
                    ));
                    ui.end_row();
                });
            ui.add_space(6.0);
            ui.label(RichText::new(strings::ABOUT_TARGETS_NOTE).small().weak());
        });
}

fn draw_attributions_tab(ui: &mut egui::Ui, palette: &Palette, catalog: &BasemapCatalog) {
    ui.label(strings::ABOUT_ATTRIBUTIONS_INTRO);
    ui.add_space(6.0);

    ScrollArea::vertical()
        .id_salt("about_attributions_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for src in catalog.all() {
                egui::Frame::NONE
                    .fill(palette.faint)
                    .stroke(Stroke::new(1.0, palette.border))
                    .corner_radius(CornerRadius::same(5))
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        ui.label(RichText::new(&src.name).strong());
                        let attr = if src.attribution.trim().is_empty() {
                            "—"
                        } else {
                            src.attribution.trim()
                        };
                        ui.label(RichText::new(attr).small());
                    });
                ui.add_space(4.0);
            }

            ui.add_space(6.0);
            ui.separator();
            ui.add_space(4.0);
            for extra in [
                strings::ABOUT_ATTR_WAYBACK,
                strings::ABOUT_ATTR_TERRARIUM,
                strings::ABOUT_ATTR_NOMINATIM,
                strings::ABOUT_ATTR_PHOTON,
            ] {
                ui.label(RichText::new(format!("• {extra}")).small());
                ui.add_space(2.0);
            }
        });
}

#[allow(clippy::cast_precision_loss)]
fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.2} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Accent, Palette, ThemeMode};

    #[test]
    fn carrega_licencas_e_renderiza_abas_headless() {
        let entries = third_party_entries();
        assert!(
            entries.len() >= 50,
            "esperava dezenas de componentes de terceiros em THIRD_PARTY_LICENSES.txt"
        );
        assert!(entries.iter().any(|e| e.name == "egui"));

        let ctx = egui::Context::default();
        let pal = Palette::new(ThemeMode::Dark, Accent::Blue);
        let catalog = BasemapCatalog::embedded_only();
        let diag = AboutDiagnostics {
            workspace_bytes: 2 * 1024 * 1024,
            rtree_bytes: 256 * 1024,
            gpu_tiles_bytes: 16 * 1024 * 1024,
            gpu_tiles_count: 64,
            gpu_vectors_bytes: 512 * 1024,
            gpu_vectors_count: 2,
            disk_cache_bytes: 128 * 1024 * 1024,
            disk_cache_limit_bytes: 5 * 1024 * 1024 * 1024,
        };

        let mut state = AboutDialogState::default();
        state.show_general();

        for tab in [
            AboutTab::General,
            AboutTab::Attributions,
            AboutTab::Licenses,
        ] {
            state.active_tab = tab;
            if tab == AboutTab::Licenses {
                state.license_filter = "egui".to_owned();
            }
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 800.0),
                    )),
                    ..Default::default()
                },
                |ui| state.show(ui.ctx(), &pal, &catalog, &diag),
            );
            out.textures_delta.clear();
            assert_ne!(out.shapes.len(), 0);
        }
    }
}
