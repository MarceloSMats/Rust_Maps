//! Diálogo de exportação vetorial (`KML`, `KMZ`, `Shapefile`, `GeoPackage` e `CSV`/`WKT`).

use crate::strings;
use egui::{
    Align, ComboBox, CornerRadius, Frame, Grid, Layout, Margin, RichText, ScrollArea, Stroke,
    TextEdit, Window, vec2,
};
use egui_phosphor::regular as icons;
use rm_core::{NodeId, TreeNodeKind, WorkspaceState};
use rm_crs::{COMMON_CRS_PRESETS, CrsSpec, lookup_epsg};
use rm_io::{
    CsvExportMode, CsvExportOptions, ExportReport, ExportTarget, TextEncoding, export_csv,
    export_gpkg, export_kml_or_kmz, export_shapefile,
};
use std::path::Path;

/// Formatos vetoriais suportados para exportação.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VectorExportFormat {
    Kml,
    #[default]
    Kmz,
    Shapefile,
    GeoPackage,
    Csv,
}

impl VectorExportFormat {
    /// Lista ordenada de formatos exibidos na interface.
    pub const ALL: [Self; 5] = [
        Self::Kmz,
        Self::Kml,
        Self::Shapefile,
        Self::GeoPackage,
        Self::Csv,
    ];

    /// Rótulo legível em PT-BR.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Kml => strings::EXPORT_LAYER_FMT_KML,
            Self::Kmz => strings::EXPORT_LAYER_FMT_KMZ,
            Self::Shapefile => strings::EXPORT_LAYER_FMT_SHP,
            Self::GeoPackage => strings::EXPORT_LAYER_FMT_GPKG,
            Self::Csv => strings::EXPORT_LAYER_FMT_CSV,
        }
    }

    /// Extensão padrão do arquivo de saída.
    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Kml => "kml",
            Self::Kmz => "kmz",
            Self::Shapefile => "shp",
            Self::GeoPackage => "gpkg",
            Self::Csv => "csv",
        }
    }

    /// Indica se o formato aceita escolha de `SRC` de saída.
    #[must_use]
    pub const fn supports_crs(self) -> bool {
        matches!(self, Self::Shapefile | Self::GeoPackage | Self::Csv)
    }

    /// Indica se o formato aceita escolha de codificação de texto (`UTF-8` / `Latin-1`).
    #[must_use]
    pub const fn supports_encoding(self) -> bool {
        matches!(self, Self::Shapefile | Self::Csv)
    }
}

/// Estado do diálogo flutuante de exportação vetorial.
#[derive(Debug, Clone)]
pub struct ExportLayerDialog {
    pub open: bool,
    pub target_node: Option<NodeId>,
    pub format: VectorExportFormat,
    pub crs_preset_epsg: u16,
    pub custom_epsg: String,
    pub encoding: TextEncoding,
    pub csv_mode: CsvExportMode,
    pub csv_delimiter: u8,
    pub csv_utf8_bom: bool,
    pub status_message: Option<(String, bool)>,
    pub last_report: Option<ExportReport>,
}

impl Default for ExportLayerDialog {
    fn default() -> Self {
        Self {
            open: false,
            target_node: None,
            format: VectorExportFormat::Kmz,
            crs_preset_epsg: 4326,
            custom_epsg: String::new(),
            encoding: TextEncoding::Utf8,
            csv_mode: CsvExportMode::LatLon,
            csv_delimiter: b',',
            csv_utf8_bom: false,
            status_message: None,
            last_report: None,
        }
    }
}

impl ExportLayerDialog {
    /// Abre o diálogo para um nó específico (camada/pasta) ou para todo "Meus Lugares" (`None`).
    pub fn open_for_node(&mut self, workspace: &WorkspaceState, target_node: Option<NodeId>) {
        self.open = true;
        self.target_node = target_node.filter(|id| workspace.nodes.contains_key(id));
        self.status_message = None;
        self.last_report = None;
    }

    /// Executa a exportação diretamente para `path` sem abrir o seletor de arquivo do sistema.
    pub fn execute_to_path(
        &mut self,
        path: &Path,
        workspace: &WorkspaceState,
    ) -> Result<ExportReport, String> {
        let target = match self.target_node {
            Some(node_id) => {
                if !workspace.nodes.contains_key(&node_id) {
                    let msg = strings::EXPORT_LAYER_ERR_NO_TARGET.to_owned();
                    self.status_message = Some((msg.clone(), true));
                    self.last_report = None;
                    return Err(msg);
                }
                ExportTarget::Node { workspace, node_id }
            }
            None => ExportTarget::Workspace(workspace),
        };

        let target_crs = if self.format.supports_crs() {
            match self.resolve_crs() {
                Ok(crs) => crs,
                Err(msg) => {
                    self.status_message = Some((msg.clone(), true));
                    self.last_report = None;
                    return Err(msg);
                }
            }
        } else {
            CrsSpec::wgs84()
        };

        let result = match self.format {
            VectorExportFormat::Kml => export_kml_or_kmz(target, path, false),
            VectorExportFormat::Kmz => export_kml_or_kmz(target, path, true),
            VectorExportFormat::Shapefile => {
                export_shapefile(target, path, &target_crs, self.encoding)
            }
            VectorExportFormat::GeoPackage => export_gpkg(target, path, &target_crs),
            VectorExportFormat::Csv => export_csv(
                target,
                path,
                &CsvExportOptions {
                    geometry_mode: self.csv_mode,
                    delimiter: self.csv_delimiter,
                    target_crs,
                    encoding: self.encoding,
                    utf8_bom: self.csv_utf8_bom && self.encoding == TextEncoding::Utf8,
                },
            ),
        };

        match result {
            Ok(report) => {
                let summary = format!(
                    "Exportação concluída: {} arquivo(s) gravado(s), {} feição(ões) em {} camada(s).",
                    report.files_written.len(),
                    report.feature_count,
                    report.layer_count
                );
                self.status_message = Some((summary, false));
                self.last_report = Some(report.clone());
                Ok(report)
            }
            Err(err) => {
                let msg = err.to_string();
                self.status_message = Some((msg.clone(), true));
                self.last_report = None;
                Err(msg)
            }
        }
    }

    /// Renderiza o diálogo modal/flutuante de exportação vetorial.
    pub fn show(&mut self, ctx: &egui::Context, workspace: &WorkspaceState) {
        let mut open = self.open;
        if !open {
            return;
        }

        if let Some(nid) = self.target_node
            && !workspace.nodes.contains_key(&nid)
        {
            self.target_node = None;
        }

        let mut close_clicked = false;
        Window::new(format!("{} {}", icons::EXPORT, strings::EXPORT_LAYER_TITLE))
            .id(egui::Id::unique("rm_export_layer_dialog_win"))
            .open(&mut open)
            .resizable(true)
            .collapsible(false)
            .default_width(480.0)
            .show(ctx, |ui| {
                if workspace.root_children.is_empty() {
                    ui.label(
                        RichText::new(strings::EXPORT_LAYER_ERR_EMPTY)
                            .small()
                            .color(ui.visuals().warn_fg_color),
                    );
                } else {
                    self.draw_form(ui, workspace);
                }

                self.draw_feedback(ui);

                ui.add_space(10.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let can_export = !workspace.root_children.is_empty();
                    if ui
                        .add_enabled(
                            can_export,
                            egui::Button::new(format!(
                                "{} {}",
                                icons::EXPORT,
                                strings::EXPORT_LAYER_BTN
                            )),
                        )
                        .clicked()
                    {
                        self.pick_and_export(workspace);
                    }
                    if ui.button(strings::CLOSE).clicked() {
                        close_clicked = true;
                    }
                });
            });

        self.open = open && !close_clicked;
    }

    fn resolve_crs(&self) -> Result<CrsSpec, String> {
        let trimmed = self.custom_epsg.trim();
        if !trimmed.is_empty() {
            let code = trimmed
                .parse::<u16>()
                .map_err(|_| strings::IMPORT_CRS_INVALID_EPSG.to_owned())?;
            if lookup_epsg(code).is_none() {
                return Err(strings::IMPORT_CRS_INVALID_EPSG.to_owned());
            }
            return Ok(CrsSpec::Epsg(code));
        }
        Ok(CrsSpec::Epsg(self.crs_preset_epsg))
    }

    fn draw_form(&mut self, ui: &mut egui::Ui, workspace: &WorkspaceState) {
        let targets = collect_target_entries(workspace);
        let selected_target_label = self
            .target_node
            .and_then(|nid| {
                targets
                    .iter()
                    .find(|(id, _)| *id == nid)
                    .map(|(_, lbl)| lbl.clone())
            })
            .unwrap_or_else(|| strings::EXPORT_LAYER_ALL_PLACES.to_owned());

        Grid::new("export_layer_form_grid")
            .num_columns(2)
            .spacing(vec2(12.0, 8.0))
            .show(ui, |ui| {
                ui.label(strings::EXPORT_LAYER_TARGET);
                ComboBox::from_id_salt("export_layer_target_combo")
                    .width(290.0)
                    .selected_text(selected_target_label)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut self.target_node,
                            None,
                            strings::EXPORT_LAYER_ALL_PLACES,
                        );
                        for (nid, label) in &targets {
                            ui.selectable_value(&mut self.target_node, Some(*nid), label);
                        }
                    });
                ui.end_row();

                ui.label(strings::EXPORT_LAYER_FORMAT);
                ComboBox::from_id_salt("export_layer_format_combo")
                    .width(290.0)
                    .selected_text(self.format.label())
                    .show_ui(ui, |ui| {
                        for fmt in VectorExportFormat::ALL {
                            ui.selectable_value(&mut self.format, fmt, fmt.label());
                        }
                    });
                ui.end_row();
            });

        ui.add_space(6.0);
        self.draw_crs_section(ui);
        if self.format.supports_encoding() {
            ui.add_space(6.0);
            self.draw_encoding_section(ui);
        }
        if self.format == VectorExportFormat::Csv {
            ui.add_space(6.0);
            self.draw_csv_section(ui);
        }
    }

    fn draw_crs_section(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new(strings::EXPORT_LAYER_CRS).small().strong());
        if !self.format.supports_crs() {
            ui.label(
                RichText::new(strings::EXPORT_LAYER_KML_CRS_NOTE)
                    .small()
                    .color(ui.visuals().weak_text_color()),
            );
            return;
        }

        let selected_label = COMMON_CRS_PRESETS
            .iter()
            .find(|p| p.epsg == self.crs_preset_epsg)
            .map_or_else(
                || format!("EPSG:{}", self.crs_preset_epsg),
                |p| p.name.to_owned(),
            );
        ComboBox::from_id_salt("export_layer_crs_combo")
            .width(360.0)
            .selected_text(selected_label)
            .show_ui(ui, |ui| {
                for preset in COMMON_CRS_PRESETS {
                    if ui
                        .selectable_value(&mut self.crs_preset_epsg, preset.epsg, preset.name)
                        .clicked()
                    {
                        self.custom_epsg.clear();
                    }
                }
            });

        ui.horizontal(|ui| {
            ui.label(RichText::new(strings::IMPORT_CRS_CUSTOM_EPSG).small());
            ui.add(
                TextEdit::singleline(&mut self.custom_epsg)
                    .desired_width(90.0)
                    .hint_text("ex.: 31983"),
            );
        });
    }

    fn draw_encoding_section(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(strings::EXPORT_LAYER_ENCODING)
                    .small()
                    .strong(),
            );
            for enc in [TextEncoding::Utf8, TextEncoding::Windows1252] {
                ui.radio_value(&mut self.encoding, enc, enc.label());
            }
        });
    }

    fn draw_csv_section(&mut self, ui: &mut egui::Ui) {
        Grid::new("export_layer_csv_grid")
            .num_columns(2)
            .spacing(vec2(12.0, 6.0))
            .show(ui, |ui| {
                ui.label(strings::EXPORT_LAYER_CSV_MODE);
                ui.horizontal(|ui| {
                    ui.radio_value(
                        &mut self.csv_mode,
                        CsvExportMode::LatLon,
                        strings::EXPORT_LAYER_CSV_LATLON,
                    );
                    ui.radio_value(
                        &mut self.csv_mode,
                        CsvExportMode::Wkt,
                        strings::EXPORT_LAYER_CSV_WKT,
                    );
                });
                ui.end_row();

                ui.label(strings::EXPORT_LAYER_CSV_DELIMITER);
                ui.horizontal(|ui| {
                    ui.radio_value(
                        &mut self.csv_delimiter,
                        b',',
                        strings::EXPORT_LAYER_CSV_DELIM_COMMA,
                    );
                    ui.radio_value(
                        &mut self.csv_delimiter,
                        b';',
                        strings::EXPORT_LAYER_CSV_DELIM_SEMI,
                    );
                });
                ui.end_row();
            });

        if self.encoding == TextEncoding::Utf8 {
            ui.checkbox(&mut self.csv_utf8_bom, strings::EXPORT_LAYER_CSV_BOM);
        }
    }

    fn draw_feedback(&self, ui: &mut egui::Ui) {
        if let Some((msg, is_error)) = &self.status_message {
            ui.add_space(8.0);
            let color = if *is_error {
                ui.visuals().error_fg_color
            } else {
                ui.visuals().selection.stroke.color
            };
            ui.label(RichText::new(msg).small().color(color));
        }

        if let Some(report) = &self.last_report {
            ui.add_space(6.0);
            Frame::new()
                .fill(ui.visuals().faint_bg_color)
                .stroke(Stroke::new(
                    1.0,
                    ui.visuals().widgets.noninteractive.bg_stroke.color,
                ))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::same(8))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(format!(
                            "{} ({})",
                            strings::EXPORT_LAYER_FILES_WRITTEN,
                            report.files_written.len()
                        ))
                        .small()
                        .strong(),
                    );
                    ScrollArea::vertical().max_height(84.0).show(ui, |ui| {
                        for path in &report.files_written {
                            ui.label(
                                RichText::new(path.display().to_string())
                                    .small()
                                    .monospace(),
                            );
                        }
                    });
                    if !report.warnings.is_empty() {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(strings::EXPORT_LAYER_WARNINGS)
                                .small()
                                .strong()
                                .color(ui.visuals().warn_fg_color),
                        );
                        for warn in &report.warnings {
                            ui.label(
                                RichText::new(format!("• {warn}"))
                                    .small()
                                    .color(ui.visuals().warn_fg_color),
                            );
                        }
                    }
                });
        }
    }

    fn pick_and_export(&mut self, workspace: &WorkspaceState) {
        let default_name = self.suggested_file_name(workspace);
        let ext = self.format.extension();
        let Some(mut path) = rfd::FileDialog::new()
            .set_file_name(&default_name)
            .add_filter(self.format.label(), &[ext])
            .save_file()
        else {
            return;
        };
        if path.extension().is_none() {
            path.set_extension(ext);
        }
        let _ = self.execute_to_path(&path, workspace);
    }

    fn suggested_file_name(&self, workspace: &WorkspaceState) -> String {
        let raw = self
            .target_node
            .and_then(|nid| workspace.node_name(nid))
            .unwrap_or("meus_lugares");
        let sanitized: String = raw
            .chars()
            .map(|ch| {
                if ch.is_alphanumeric() || ch == '-' || ch == '_' {
                    ch
                } else {
                    '_'
                }
            })
            .collect();
        let base = sanitized.trim_matches('_');
        let stem = if base.is_empty() { "exportacao" } else { base };
        format!("{stem}.{}", self.format.extension())
    }
}

fn collect_target_entries(workspace: &WorkspaceState) -> Vec<(NodeId, String)> {
    let mut out = Vec::new();
    for &root_id in &workspace.root_children {
        collect_target_recursive(workspace, root_id, 0, &mut out);
    }
    out
}

fn collect_target_recursive(
    workspace: &WorkspaceState,
    node_id: NodeId,
    depth: usize,
    out: &mut Vec<(NodeId, String)>,
) {
    let Some(node) = workspace.nodes.get(&node_id) else {
        return;
    };
    let indent = "  ".repeat(depth);
    match &node.kind {
        TreeNodeKind::Folder(folder) => {
            out.push((
                node_id,
                format!("{indent}{} {}", icons::FOLDER, folder.name),
            ));
            for &child in &folder.children {
                collect_target_recursive(workspace, child, depth + 1, out);
            }
        }
        TreeNodeKind::Layer(lid) => {
            if let Some(layer) = workspace.layers.get(lid) {
                out.push((
                    node_id,
                    format!(
                        "{indent}{} {} ({})",
                        icons::MAP_PIN,
                        layer.name,
                        layer.features.len()
                    ),
                ));
            }
        }
    }
}
