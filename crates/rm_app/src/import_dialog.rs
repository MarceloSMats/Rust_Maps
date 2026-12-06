//! Assistentes interativos de importação (`SHP`, `GPKG`, `CSV`/`WKT`) e seletor de `SRC`.

use crate::strings;
use crate::theme::Palette;
use egui::{
    Align, ComboBox, CornerRadius, Frame, Grid, Layout, Margin, RichText, ScrollArea, Stroke,
    Window, vec2,
};
use rm_crs::{COMMON_CRS_PRESETS, CrsSpec, lookup_epsg};
use rm_io::{
    CsvGeometryMode, CsvInspection, CsvOptions, GpkgInspection, GpkgOptions, ShapefileInspection,
    ShapefileOptions, TextEncoding, inspect_csv, inspect_shapefile,
};
use std::collections::HashMap;
use std::path::PathBuf;

/// Requisição confirmada pelo usuário pronta para execução em worker de segundo plano.
#[derive(Debug, Clone)]
pub enum ImportRequest {
    Shapefile {
        path: PathBuf,
        options: ShapefileOptions,
    },
    ShapefileZip {
        path: PathBuf,
        options: ShapefileOptions,
    },
    GeoPackage {
        path: PathBuf,
        options: GpkgOptions,
    },
    Csv {
        path: PathBuf,
        options: CsvOptions,
    },
}

#[derive(Debug, Clone)]
struct CrsPickerState {
    preset_epsg: u16,
    custom_epsg_text: String,
    custom_proj4: Option<(String, String)>,
}

impl Default for CrsPickerState {
    fn default() -> Self {
        Self {
            preset_epsg: 4326,
            custom_epsg_text: String::new(),
            custom_proj4: None,
        }
    }
}

impl CrsPickerState {
    fn from_detected(spec: Option<&CrsSpec>, label: Option<&str>, fallback_epsg: u16) -> Self {
        match spec {
            Some(CrsSpec::Epsg(code)) => {
                let is_preset = COMMON_CRS_PRESETS.iter().any(|p| p.epsg == *code);
                Self {
                    preset_epsg: if is_preset { *code } else { fallback_epsg },
                    custom_epsg_text: if is_preset {
                        String::new()
                    } else {
                        code.to_string()
                    },
                    custom_proj4: None,
                }
            }
            Some(CrsSpec::Proj4(def)) => Self {
                preset_epsg: fallback_epsg,
                custom_epsg_text: String::new(),
                custom_proj4: Some((
                    def.clone(),
                    label.unwrap_or("SRC WKT do arquivo").to_owned(),
                )),
            },
            None => Self {
                preset_epsg: fallback_epsg,
                custom_epsg_text: String::new(),
                custom_proj4: None,
            },
        }
    }

    fn resolve(&self) -> Result<CrsSpec, &'static str> {
        let trimmed = self.custom_epsg_text.trim();
        if !trimmed.is_empty() {
            let code = trimmed
                .parse::<u16>()
                .map_err(|_| strings::IMPORT_CRS_INVALID_EPSG)?;
            if lookup_epsg(code).is_none() {
                return Err(strings::IMPORT_CRS_INVALID_EPSG);
            }
            return Ok(CrsSpec::Epsg(code));
        }
        if let Some((proj4, _)) = &self.custom_proj4 {
            return Ok(CrsSpec::Proj4(proj4.clone()));
        }
        Ok(CrsSpec::Epsg(self.preset_epsg))
    }

    fn show_ui(&mut self, ui: &mut egui::Ui, id_salt: &str) {
        let selected_label = self
            .custom_proj4
            .as_ref()
            .map(|(_, lbl)| lbl.clone())
            .or_else(|| {
                COMMON_CRS_PRESETS
                    .iter()
                    .find(|p| p.epsg == self.preset_epsg)
                    .map(|p| p.name.to_owned())
            })
            .unwrap_or_else(|| format!("EPSG:{}", self.preset_epsg));

        ComboBox::from_id_salt(id_salt)
            .width(370.0)
            .selected_text(selected_label)
            .show_ui(ui, |ui| {
                for preset in COMMON_CRS_PRESETS {
                    if ui
                        .selectable_value(&mut self.preset_epsg, preset.epsg, preset.name)
                        .clicked()
                    {
                        self.custom_epsg_text.clear();
                        self.custom_proj4 = None;
                    }
                }
            });

        ui.horizontal(|ui| {
            ui.label(RichText::new(strings::IMPORT_CRS_CUSTOM_EPSG).small());
            let resp = ui.add(
                egui::TextEdit::singleline(&mut self.custom_epsg_text)
                    .desired_width(80.0)
                    .hint_text("ex.: 31983"),
            );
            if resp.changed() && !self.custom_epsg_text.trim().is_empty() {
                self.custom_proj4 = None;
            }
        });
    }
}

enum DialogMode {
    Shapefile {
        info: ShapefileInspection,
        encoding: TextEncoding,
        crs: CrsPickerState,
    },
    ShapefileZip {
        inspections: Vec<ShapefileInspection>,
        encoding: TextEncoding,
        crs: CrsPickerState,
    },
    GeoPackage {
        info: GpkgInspection,
        selected: Vec<bool>,
        crs_overrides: HashMap<String, CrsPickerState>,
    },
    Csv {
        info: CsvInspection,
        encoding: TextEncoding,
        delimiter: u8,
        has_headers: bool,
        use_wkt: bool,
        lon_col: usize,
        lat_col: usize,
        wkt_col: usize,
        decimal_comma: bool,
        crs: CrsPickerState,
    },
}

/// Estado do diálogo modal de importação com assistentes por formato.
#[derive(Default)]
pub struct ImportDialog {
    mode: Option<DialogMode>,
    error_message: Option<String>,
}

impl ImportDialog {
    #[must_use]
    pub const fn is_open(&self) -> bool {
        self.mode.is_some()
    }

    pub fn open_shapefile(&mut self, info: ShapefileInspection) {
        let crs = CrsPickerState::from_detected(
            info.detected_crs.as_ref().map(|c| &c.spec),
            info.detected_crs.as_ref().map(|c| c.label.as_str()),
            4674,
        );
        let encoding = info.detected_encoding;
        self.mode = Some(DialogMode::Shapefile {
            info,
            encoding,
            crs,
        });
        self.error_message = None;
    }

    pub fn open_shapefile_zip(&mut self, inspections: Vec<ShapefileInspection>) {
        let first = inspections.first().cloned();
        let crs = CrsPickerState::from_detected(
            first
                .as_ref()
                .and_then(|i| i.detected_crs.as_ref().map(|c| &c.spec)),
            first
                .as_ref()
                .and_then(|i| i.detected_crs.as_ref().map(|c| c.label.as_str())),
            4674,
        );
        let encoding = first.map_or(TextEncoding::Utf8, |i| i.detected_encoding);
        self.mode = Some(DialogMode::ShapefileZip {
            inspections,
            encoding,
            crs,
        });
        self.error_message = None;
    }

    pub fn open_gpkg(&mut self, info: GpkgInspection) {
        let selected = vec![true; info.tables.len()];
        let mut crs_overrides = HashMap::new();
        for t in &info.tables {
            if t.detected_crs.is_none() {
                crs_overrides.insert(t.table_name.clone(), CrsPickerState::default());
            }
        }
        self.mode = Some(DialogMode::GeoPackage {
            info,
            selected,
            crs_overrides,
        });
        self.error_message = None;
    }

    pub fn open_csv(&mut self, info: CsvInspection) {
        let encoding = info.encoding;
        let delimiter = info.delimiter;
        let has_headers = info.has_headers;
        let (use_wkt, lon_col, lat_col, wkt_col, decimal_comma) = match info.suggested_mode {
            Some(CsvGeometryMode::Wkt { wkt_col }) => (true, 0, 1, wkt_col, false),
            Some(CsvGeometryMode::LatLon {
                lon_col,
                lat_col,
                decimal_comma,
            }) => (false, lon_col, lat_col, 0, decimal_comma),
            None => (false, 0, 1, 0, false),
        };
        self.mode = Some(DialogMode::Csv {
            info,
            encoding,
            delimiter,
            has_headers,
            use_wkt,
            lon_col,
            lat_col,
            wkt_col,
            decimal_comma,
            crs: CrsPickerState::default(),
        });
        self.error_message = None;
    }

    /// Desenha o diálogo se ativo; devolve `Some(ImportRequest)` quando confirmado.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        palette: &Palette,
        base_style_index: usize,
    ) -> Option<ImportRequest> {
        let title = match &self.mode {
            None => return None,
            Some(DialogMode::Shapefile { .. } | DialogMode::ShapefileZip { .. }) => {
                strings::IMPORT_DIALOG_TITLE_SHP
            }
            Some(DialogMode::GeoPackage { .. }) => strings::IMPORT_DIALOG_TITLE_GPKG,
            Some(DialogMode::Csv { .. }) => strings::IMPORT_DIALOG_TITLE_CSV,
        };

        let mut open = true;
        let mut submitted = None;
        let mut close_now = false;

        Window::new(title)
            .open(&mut open)
            .resizable(true)
            .collapsible(false)
            .default_width(540.0)
            .show(ctx, |ui| {
                match self.mode.as_mut() {
                    Some(DialogMode::Shapefile {
                        info,
                        encoding,
                        crs,
                    }) => draw_shp_body(ui, palette, info, encoding, crs, &mut self.error_message),
                    Some(DialogMode::ShapefileZip {
                        inspections,
                        encoding,
                        crs,
                    }) => draw_shp_zip_body(
                        ui,
                        palette,
                        inspections.as_mut_slice(),
                        encoding,
                        crs,
                        &mut self.error_message,
                    ),
                    Some(DialogMode::GeoPackage {
                        info,
                        selected,
                        crs_overrides,
                    }) => draw_gpkg_body(ui, palette, info, selected, crs_overrides),
                    Some(DialogMode::Csv {
                        info,
                        encoding,
                        delimiter,
                        has_headers,
                        use_wkt,
                        lon_col,
                        lat_col,
                        wkt_col,
                        decimal_comma,
                        crs,
                    }) => draw_csv_body(
                        ui,
                        palette,
                        info,
                        encoding,
                        delimiter,
                        has_headers,
                        use_wkt,
                        lon_col,
                        lat_col,
                        wkt_col,
                        decimal_comma,
                        crs,
                        &mut self.error_message,
                    ),
                    None => {}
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
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button(strings::IMPORT_CONFIRM).clicked() {
                        match self.build_request(base_style_index) {
                            Ok(req) => {
                                submitted = Some(req);
                                close_now = true;
                            }
                            Err(msg) => {
                                self.error_message = Some(msg);
                            }
                        }
                    }
                    if ui.button(strings::CANCEL).clicked() {
                        close_now = true;
                    }
                });
            });

        if !open || close_now {
            self.mode = None;
            self.error_message = None;
        }
        submitted
    }

    #[allow(clippy::too_many_lines)]
    fn build_request(&self, style_index: usize) -> Result<ImportRequest, String> {
        let Some(mode) = &self.mode else {
            return Err("Nenhum arquivo ativo.".to_owned());
        };
        match mode {
            DialogMode::Shapefile {
                info,
                encoding,
                crs,
            } => {
                let resolved = crs.resolve().map_err(str::to_owned)?;
                Ok(ImportRequest::Shapefile {
                    path: info.path.clone(),
                    options: ShapefileOptions {
                        crs: resolved,
                        encoding: *encoding,
                        layer_name: Some(info.layer_name.clone()),
                        style_index,
                    },
                })
            }
            DialogMode::GeoPackage {
                info,
                selected,
                crs_overrides,
            } => {
                let selected_tables: Vec<String> = info
                    .tables
                    .iter()
                    .zip(selected.iter())
                    .filter(|&(_, &on)| on)
                    .map(|(t, _)| t.table_name.clone())
                    .collect();
                if selected_tables.is_empty() {
                    return Err(strings::IMPORT_GPKG_NEED_ONE.to_owned());
                }
                let mut resolved_overrides = HashMap::new();
                for table in &selected_tables {
                    if let Some(picker) = crs_overrides.get(table) {
                        let resolved = picker.resolve().map_err(str::to_owned)?;
                        resolved_overrides.insert(table.clone(), resolved);
                    }
                }
                Ok(ImportRequest::GeoPackage {
                    path: info.path.clone(),
                    options: GpkgOptions {
                        selected_tables,
                        crs_overrides: resolved_overrides,
                        style_index,
                    },
                })
            }
            DialogMode::ShapefileZip {
                encoding,
                crs,
                inspections: _,
            } => {
                let resolved = crs.resolve().map_err(str::to_owned)?;
                Ok(ImportRequest::ShapefileZip {
                    path: PathBuf::new(),
                    options: ShapefileOptions {
                        crs: resolved,
                        encoding: *encoding,
                        layer_name: None,
                        style_index,
                    },
                })
            }
            DialogMode::Csv {
                info,
                encoding,
                delimiter,
                has_headers,
                use_wkt,
                lon_col,
                lat_col,
                wkt_col,
                decimal_comma,
                crs,
            } => {
                let resolved = crs.resolve().map_err(str::to_owned)?;
                let geometry_mode = if *use_wkt {
                    CsvGeometryMode::Wkt { wkt_col: *wkt_col }
                } else {
                    CsvGeometryMode::LatLon {
                        lon_col: *lon_col,
                        lat_col: *lat_col,
                        decimal_comma: *decimal_comma,
                    }
                };
                Ok(ImportRequest::Csv {
                    path: info.path.clone(),
                    options: CsvOptions {
                        encoding: *encoding,
                        delimiter: *delimiter,
                        has_headers: *has_headers,
                        geometry_mode,
                        crs: resolved,
                        layer_name: Some(info.layer_name.clone()),
                        style_index,
                    },
                })
            }
        }
    }
}

fn draw_shp_body(
    ui: &mut egui::Ui,
    palette: &Palette,
    info: &mut ShapefileInspection,
    encoding: &mut TextEncoding,
    crs: &mut CrsPickerState,
    err_out: &mut Option<String>,
) {
    ui.label(
        RichText::new(info.path.display().to_string())
            .small()
            .color(palette.muted),
    );
    ui.add_space(6.0);

    ui.label(RichText::new(strings::IMPORT_CRS_LABEL).strong());
    if let Some(det) = &info.detected_crs {
        ui.label(
            RichText::new(format!("{}: {}", strings::IMPORT_CRS_DETECTED, det.label))
                .small()
                .color(palette.accent),
        );
    } else {
        ui.label(
            RichText::new(strings::IMPORT_CRS_UNKNOWN)
                .small()
                .color(ui.visuals().warn_fg_color),
        );
    }
    crs.show_ui(ui, "shp_crs_combo");

    if info.has_dbf {
        ui.add_space(8.0);
        ui.label(RichText::new(strings::IMPORT_ENCODING_LABEL).strong());
        let hint = if info.from_cpg {
            strings::IMPORT_ENCODING_CPG_HINT
        } else {
            strings::IMPORT_ENCODING_GUESS_HINT
        };
        ui.label(RichText::new(hint).small().color(palette.muted));

        let mut enc_changed = false;
        ComboBox::from_id_salt("shp_enc_combo")
            .selected_text(encoding.label())
            .show_ui(ui, |ui| {
                for &choice in TextEncoding::ALL_CHOICES {
                    if ui
                        .selectable_value(encoding, choice, choice.label())
                        .changed()
                    {
                        enc_changed = true;
                    }
                }
            });

        if enc_changed {
            match inspect_shapefile(&info.path, Some(*encoding)) {
                Ok(refreshed) => {
                    *info = refreshed;
                    *err_out = None;
                }
                Err(e) => *err_out = Some(e.to_string()),
            }
        }

        if !info.preview_columns.is_empty() {
            ui.add_space(6.0);
            draw_preview_table(
                ui,
                palette,
                "shp_preview",
                &info.preview_columns,
                &info.preview_rows,
            );
        }
    }
}

fn draw_shp_zip_body(
    ui: &mut egui::Ui,
    palette: &Palette,
    inspections: &mut [ShapefileInspection],
    encoding: &mut TextEncoding,
    crs: &mut CrsPickerState,
    err_out: &mut Option<String>,
) {
    ui.label(
        RichText::new(strings::IMPORT_DIALOG_TITLE_SHP)
            .small()
            .color(palette.muted),
    );
    ui.add_space(6.0);

    ui.label(RichText::new("Camadas encontradas no arquivo ZIP:").strong());
    ui.add_space(4.0);
    for info in inspections.iter() {
        ui.label(
            RichText::new(format!("• {}", info.layer_name))
                .small()
                .color(palette.text),
        );
    }
    ui.add_space(8.0);

    ui.label(RichText::new(strings::IMPORT_CRS_LABEL).strong());
    crs.show_ui(ui, "shp_zip_crs_combo");

    ui.add_space(8.0);
    ui.label(RichText::new(strings::IMPORT_ENCODING_LABEL).strong());
    ui.label(
        RichText::new(strings::IMPORT_ENCODING_GUESS_HINT)
            .small()
            .color(palette.muted),
    );

    let mut enc_changed = false;
    ComboBox::from_id_salt("shp_zip_enc_combo")
        .selected_text(encoding.label())
        .show_ui(ui, |ui| {
            for &choice in TextEncoding::ALL_CHOICES {
                if ui
                    .selectable_value(encoding, choice, choice.label())
                    .changed()
                {
                    enc_changed = true;
                }
            }
        });

    if enc_changed {
        for info in inspections.iter_mut() {
            if let Ok(refreshed) = inspect_shapefile(&info.path, Some(*encoding)) {
                *info = refreshed;
                *err_out = None;
            }
        }
    }

    if let Some(err) = err_out {
        ui.add_space(6.0);
        ui.label(
            RichText::new(err.as_str())
                .small()
                .color(ui.visuals().error_fg_color),
        );
    }
}

fn draw_gpkg_body(
    ui: &mut egui::Ui,
    palette: &Palette,
    info: &GpkgInspection,
    selected: &mut [bool],
    crs_overrides: &mut HashMap<String, CrsPickerState>,
) {
    ui.label(
        RichText::new(info.path.display().to_string())
            .small()
            .color(palette.muted),
    );
    ui.add_space(6.0);

    if info.tables.is_empty() {
        ui.label(
            RichText::new(strings::IMPORT_GPKG_NO_TABLES)
                .small()
                .color(ui.visuals().warn_fg_color),
        );
        return;
    }

    ui.horizontal(|ui| {
        if ui.button(strings::IMPORT_GPKG_SELECT_ALL).clicked() {
            selected.fill(true);
        }
        if ui.button(strings::IMPORT_GPKG_CLEAR).clicked() {
            selected.fill(false);
        }
    });
    ui.add_space(4.0);

    ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
        for (idx, table) in info.tables.iter().enumerate() {
            let on = &mut selected[idx];
            Frame::new()
                .fill(palette.faint)
                .stroke(Stroke::new(1.0, palette.border))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::same(8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.checkbox(on, RichText::new(&table.identifier).strong());
                        ui.label(
                            RichText::new(format!(
                                "• {} • {} feições",
                                table.geom_type, table.feature_count
                            ))
                            .small()
                            .color(palette.muted),
                        );
                    });
                    if let Some(det) = &table.detected_crs {
                        ui.label(RichText::new(&det.label).small().color(palette.muted));
                    } else if let Some(picker) = crs_overrides.get_mut(&table.table_name) {
                        ui.label(
                            RichText::new(strings::IMPORT_CRS_UNKNOWN)
                                .small()
                                .color(ui.visuals().warn_fg_color),
                        );
                        picker.show_ui(ui, &format!("gpkg_crs_{idx}"));
                    }
                });
            ui.add_space(4.0);
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn draw_csv_body(
    ui: &mut egui::Ui,
    palette: &Palette,
    info: &mut CsvInspection,
    encoding: &mut TextEncoding,
    delimiter: &mut u8,
    has_headers: &mut bool,
    use_wkt: &mut bool,
    lon_col: &mut usize,
    lat_col: &mut usize,
    wkt_col: &mut usize,
    decimal_comma: &mut bool,
    crs: &mut CrsPickerState,
    err_out: &mut Option<String>,
) {
    ui.label(
        RichText::new(info.path.display().to_string())
            .small()
            .color(palette.muted),
    );
    ui.add_space(6.0);

    let mut refresh = false;
    Grid::new("csv_opts_grid")
        .num_columns(2)
        .spacing(vec2(12.0, 6.0))
        .show(ui, |ui| {
            ui.label(strings::IMPORT_CSV_DELIMITER);
            ui.horizontal(|ui| {
                for (delim, lbl) in [
                    (b',', "Vírgula (,)"),
                    (b';', "Ponto e vírgula (;)"),
                    (b'\t', "Tab"),
                    (b'|', "Pipe (|)"),
                ] {
                    if ui.radio_value(delimiter, delim, lbl).changed() {
                        refresh = true;
                    }
                }
            });
            ui.end_row();

            ui.label(strings::IMPORT_ENCODING_LABEL);
            ComboBox::from_id_salt("csv_enc_combo")
                .selected_text(encoding.label())
                .show_ui(ui, |ui| {
                    for &choice in TextEncoding::ALL_CHOICES {
                        if ui
                            .selectable_value(encoding, choice, choice.label())
                            .changed()
                        {
                            refresh = true;
                        }
                    }
                });
            ui.end_row();

            ui.label("");
            ui.checkbox(has_headers, strings::IMPORT_CSV_HAS_HEADERS);
            ui.end_row();

            ui.label(strings::IMPORT_CSV_GEOM_MODE);
            ui.horizontal(|ui| {
                ui.radio_value(use_wkt, false, strings::IMPORT_CSV_MODE_LATLON);
                ui.radio_value(use_wkt, true, strings::IMPORT_CSV_MODE_WKT);
            });
            ui.end_row();

            if *use_wkt {
                ui.label(strings::IMPORT_CSV_COL_WKT);
                draw_column_combo(ui, "csv_wkt_col", wkt_col, &info.headers);
                ui.end_row();
            } else {
                ui.label(strings::IMPORT_CSV_COL_LON);
                draw_column_combo(ui, "csv_lon_col", lon_col, &info.headers);
                ui.end_row();

                ui.label(strings::IMPORT_CSV_COL_LAT);
                draw_column_combo(ui, "csv_lat_col", lat_col, &info.headers);
                ui.end_row();

                ui.label("");
                ui.checkbox(decimal_comma, strings::IMPORT_CSV_DECIMAL_COMMA);
                ui.end_row();
            }
        });

    if refresh {
        match inspect_csv(&info.path, Some(*encoding), Some(*delimiter)) {
            Ok(refreshed) => {
                *info = refreshed;
                *err_out = None;
            }
            Err(e) => *err_out = Some(e.to_string()),
        }
    }

    ui.add_space(6.0);
    ui.label(RichText::new(strings::IMPORT_CRS_LABEL).strong());
    crs.show_ui(ui, "csv_crs_combo");

    if !info.headers.is_empty() {
        ui.add_space(6.0);
        draw_preview_table(
            ui,
            palette,
            "csv_preview",
            &info.headers,
            &info.preview_rows,
        );
    }
}

fn draw_column_combo(ui: &mut egui::Ui, id: &str, selected: &mut usize, headers: &[String]) {
    let label = headers
        .get(*selected)
        .cloned()
        .unwrap_or_else(|| format!("Coluna {}", *selected + 1));
    ComboBox::from_id_salt(id)
        .selected_text(label)
        .show_ui(ui, |ui| {
            for (idx, h) in headers.iter().enumerate() {
                ui.selectable_value(selected, idx, format!("{}: {h}", idx + 1));
            }
        });
}

fn draw_preview_table(
    ui: &mut egui::Ui,
    palette: &Palette,
    id_salt: &str,
    columns: &[String],
    rows: &[Vec<String>],
) {
    ui.label(RichText::new(strings::IMPORT_PREVIEW_LABEL).strong());
    Frame::new()
        .fill(palette.faint)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(6))
        .show(ui, |ui| {
            ScrollArea::horizontal().max_height(130.0).show(ui, |ui| {
                Grid::new(id_salt)
                    .striped(true)
                    .spacing(vec2(10.0, 4.0))
                    .show(ui, |ui| {
                        for col in columns.iter().take(8) {
                            ui.label(RichText::new(col).small().strong());
                        }
                        ui.end_row();

                        for row in rows.iter().take(6) {
                            for cell in row.iter().take(8) {
                                let clipped = if cell.chars().count() > 28 {
                                    let head: String = cell.chars().take(27).collect();
                                    format!("{head}…")
                                } else {
                                    cell.clone()
                                };
                                ui.label(RichText::new(clipped).small());
                            }
                            ui.end_row();
                        }
                    });
            });
        });
}
