//! Diálogo modal para adicionar fontes XYZ/TMS personalizadas com aviso de termos de uso.

use crate::strings;
use crate::theme::Palette;
use egui::{Align, CornerRadius, Frame, Layout, Margin, RichText, Stroke, TextEdit, Window, vec2};
use egui_phosphor::regular as icons;
use rm_tiles::{SourceCategory, TileScheme, TileSource};

/// Estado do formulário de criação de basemap/sobreposição personalizada.
#[derive(Debug, Clone)]
pub struct CustomBasemapDialog {
    pub open: bool,
    name: String,
    category: SourceCategory,
    url_template: String,
    scheme: TileScheme,
    subdomains_csv: String,
    min_zoom: u8,
    max_zoom: u8,
    attribution: String,
    accepted_terms: bool,
    error_message: Option<String>,
}

impl Default for CustomBasemapDialog {
    fn default() -> Self {
        Self {
            open: false,
            name: String::new(),
            category: SourceCategory::Basemap,
            url_template: String::new(),
            scheme: TileScheme::Xyz,
            subdomains_csv: String::new(),
            min_zoom: 0,
            max_zoom: 19,
            attribution: String::new(),
            accepted_terms: false,
            error_message: None,
        }
    }
}

impl CustomBasemapDialog {
    /// Abre o diálogo limpo para uma nova fonte.
    pub fn open_fresh(&mut self, default_category: SourceCategory) {
        *self = Self {
            open: true,
            category: default_category,
            ..Default::default()
        };
    }

    /// Desenha o diálogo; retorna `Some(TileSource)` validado quando o usuário confirmar.
    pub fn show(&mut self, ctx: &egui::Context, palette: &Palette) -> Option<TileSource> {
        let mut open = self.open;
        if !open {
            return None;
        }

        let mut submitted = None;
        Window::new(strings::CUSTOM_BM_TITLE)
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .default_width(430.0)
            .show(ctx, |ui| {
                self.draw_form_fields(ui);
                ui.add_space(10.0);
                self.draw_terms_box(ui, palette);

                if let Some(err) = &self.error_message {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(err)
                            .small()
                            .color(ui.visuals().error_fg_color),
                    );
                }

                ui.add_space(12.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button(strings::CUSTOM_BM_SAVE).clicked() {
                        submitted = self.try_build_source();
                        if submitted.is_some() {
                            ui.close_kind(egui::UiKind::Window);
                        }
                    }
                    if ui.button(strings::CANCEL).clicked() {
                        ui.close_kind(egui::UiKind::Window);
                    }
                });
            });

        self.open = open && submitted.is_none();
        submitted
    }

    fn draw_form_fields(&mut self, ui: &mut egui::Ui) {
        egui::Grid::new("custom_basemap_form")
            .num_columns(2)
            .spacing(vec2(12.0, 8.0))
            .show(ui, |ui| {
                ui.label(strings::CUSTOM_BM_NAME);
                ui.add_sized(vec2(260.0, 24.0), TextEdit::singleline(&mut self.name));
                ui.end_row();

                ui.label(strings::CUSTOM_BM_CATEGORY);
                ui.horizontal(|ui| {
                    ui.selectable_value(
                        &mut self.category,
                        SourceCategory::Basemap,
                        strings::CUSTOM_BM_CAT_BASEMAP,
                    );
                    ui.selectable_value(
                        &mut self.category,
                        SourceCategory::Overlay,
                        strings::CUSTOM_BM_CAT_OVERLAY,
                    );
                });
                ui.end_row();

                ui.label(strings::CUSTOM_BM_URL);
                ui.add_sized(
                    vec2(260.0, 24.0),
                    TextEdit::singleline(&mut self.url_template)
                        .hint_text(strings::CUSTOM_BM_URL_HINT),
                );
                ui.end_row();

                ui.label(strings::CUSTOM_BM_SCHEME);
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.scheme, TileScheme::Xyz, "XYZ");
                    ui.selectable_value(&mut self.scheme, TileScheme::Tms, "TMS");
                });
                ui.end_row();

                ui.label(strings::CUSTOM_BM_SUBDOMAINS);
                ui.add_sized(
                    vec2(260.0, 24.0),
                    TextEdit::singleline(&mut self.subdomains_csv)
                        .hint_text(strings::CUSTOM_BM_SUBDOMAINS_HINT),
                );
                ui.end_row();

                ui.label(strings::CUSTOM_BM_ZOOM_RANGE);
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut self.min_zoom).range(0..=22));
                    ui.label("—");
                    ui.add(egui::DragValue::new(&mut self.max_zoom).range(0..=22));
                });
                ui.end_row();

                ui.label(strings::CUSTOM_BM_ATTRIBUTION);
                ui.add_sized(
                    vec2(260.0, 24.0),
                    TextEdit::singleline(&mut self.attribution)
                        .hint_text(strings::CUSTOM_BM_ATTRIBUTION_HINT),
                );
                ui.end_row();
            });
    }

    fn draw_terms_box(&mut self, ui: &mut egui::Ui, palette: &Palette) {
        let warn = ui.visuals().warn_fg_color;
        Frame::new()
            .fill(palette.faint)
            .stroke(Stroke::new(1.0, warn.gamma_multiply(0.6)))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.label(
                    RichText::new(format!(
                        "{} {}",
                        icons::WARNING,
                        strings::CUSTOM_BM_TERMS_TITLE
                    ))
                    .strong()
                    .color(warn),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new(strings::CUSTOM_BM_TERMS_BODY)
                        .small()
                        .color(palette.muted),
                );
                ui.add_space(6.0);
                ui.checkbox(&mut self.accepted_terms, strings::CUSTOM_BM_ACCEPT_TERMS);
            });
    }

    fn try_build_source(&mut self) -> Option<TileSource> {
        if !self.accepted_terms {
            self.error_message = Some(strings::CUSTOM_BM_NEED_TERMS.to_owned());
            return None;
        }

        let subdomains: Vec<String> = self
            .subdomains_csv
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();

        let source = TileSource {
            id: String::new(),
            name: self.name.trim().to_owned(),
            category: self.category,
            url_template: self.url_template.trim().to_owned(),
            subdomains,
            scheme: self.scheme,
            min_zoom: self.min_zoom,
            max_zoom: self.max_zoom,
            attribution: self.attribution.trim().to_owned(),
            built_in: false,
        };

        if let Err(err) = source.validate() {
            self.error_message = Some(err.to_string());
            return None;
        }

        self.error_message = None;
        Some(source)
    }
}
