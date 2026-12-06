//! Conversor bidirecional de coordenadas entre sistemas de referência (`SRC`) e atalho "Ir para".

use crate::parse_coord::parse_coord_query;
use crate::strings;
use egui::{
    Align, ComboBox, CornerRadius, Frame, Grid, Key, Layout, Margin, RichText, Stroke, TextEdit,
    Window, vec2,
};
use egui_phosphor::regular as icons;
use geo_types::Coord;
use rm_crs::{
    COMMON_CRS_PRESETS, CoordFormat, CrsSpec, LonLat, Reprojector, format_lonlat, lookup_epsg,
    sirgas2000_utm_epsg, utm_zone_for_lonlat, wgs84_utm_epsg,
};

/// Ação solicitada pelo diálogo de conversão de coordenadas para a janela principal.
#[derive(Debug, Clone, PartialEq)]
pub enum CoordConverterAction {
    None,
    FlyTo {
        lonlat: LonLat,
        zoom: f64,
    },
    CreatePlacemark {
        name: String,
        lonlat: LonLat,
        description: String,
    },
}

/// Resultado consolidado de uma conversão de coordenadas.
#[derive(Debug, Clone, PartialEq)]
pub struct ConvertedCoordResult {
    pub wgs84: LonLat,
    pub target_x: f64,
    pub target_y: f64,
    pub target_is_geographic: bool,
    pub target_formatted: String,
    pub dd_summary: String,
    pub dms_summary: String,
    pub sirgas_utm_summary: Option<String>,
    pub wgs84_utm_summary: String,
}

/// Estado do diálogo flutuante **Conversor de Coordenadas / Ir para**.
#[derive(Debug, Clone)]
pub struct CoordConverterDialog {
    pub open: bool,
    pub free_text: String,
    pub x_text: String,
    pub y_text: String,
    pub source_spec: CrsSpec,
    pub target_spec: CrsSpec,
    source_custom_epsg: String,
    target_custom_epsg: String,
    last_result: Option<ConvertedCoordResult>,
    status_message: Option<(String, bool)>,
}

impl Default for CoordConverterDialog {
    fn default() -> Self {
        Self {
            open: false,
            free_text: String::new(),
            x_text: "-47.882500".to_owned(),
            y_text: "-15.794200".to_owned(),
            source_spec: CrsSpec::wgs84(),
            target_spec: CrsSpec::Epsg(31983),
            source_custom_epsg: String::new(),
            target_custom_epsg: String::new(),
            last_result: None,
            status_message: None,
        }
    }
}

impl CoordConverterDialog {
    /// Abre o diálogo preenchendo as coordenadas com `center` (`WGS 84`).
    pub fn open(&mut self, center: LonLat) {
        self.open = true;
        self.apply_map_center(center);
    }

    /// Preenche os campos de entrada usando a coordenada `center` (`WGS 84`) convertida para `source_spec`.
    pub fn apply_map_center(&mut self, center: LonLat) {
        self.status_message = None;
        self.set_xy_from_wgs84(center);
        if let Err(err) = self.convert_current() {
            self.status_message = Some((err, true));
        }
    }

    /// Interpreta `free_text` (`DD`, `GMS` ou `UTM`), atualiza `x_text`/`y_text` em `source_spec` e converte.
    pub fn parse_free_text(&mut self) -> Result<ConvertedCoordResult, String> {
        let Some(parsed) = parse_coord_query(&self.free_text) else {
            let msg = strings::CONVERTER_ERR_INVALID_TEXT.to_owned();
            self.status_message = Some((msg.clone(), true));
            return Err(msg);
        };
        self.set_xy_from_wgs84(parsed.lonlat);
        self.convert_current()
    }

    /// Converte os campos `x_text`/`y_text` de `source_spec` para `target_spec` e calcula os resumos.
    pub fn convert_current(&mut self) -> Result<ConvertedCoordResult, String> {
        if let Err(msg) = validate_custom_epsg_text(&self.source_custom_epsg) {
            self.status_message = Some((msg.clone(), true));
            return Err(msg);
        }
        if let Err(msg) = validate_custom_epsg_text(&self.target_custom_epsg) {
            self.status_message = Some((msg.clone(), true));
            return Err(msg);
        }

        let Some(x_val) = parse_scalar_input(&self.x_text) else {
            let msg = strings::CONVERTER_ERR_INVALID_XY.to_owned();
            self.status_message = Some((msg.clone(), true));
            return Err(msg);
        };
        let Some(y_val) = parse_scalar_input(&self.y_text) else {
            let msg = strings::CONVERTER_ERR_INVALID_XY.to_owned();
            self.status_message = Some((msg.clone(), true));
            return Err(msg);
        };

        let result = compute_conversion(&self.source_spec, &self.target_spec, x_val, y_val)?;
        self.last_result = Some(result.clone());
        self.status_message = None;
        Ok(result)
    }

    /// Renderiza o diálogo modal/flutuante; retorna uma [`CoordConverterAction`] quando acionado pelo usuário.
    pub fn show(&mut self, ctx: &egui::Context, map_center: LonLat) -> CoordConverterAction {
        let mut open = self.open;
        if !open {
            return CoordConverterAction::None;
        }

        let mut action = CoordConverterAction::None;

        Window::new(format!(
            "{} {}",
            icons::COMPASS_TOOL,
            strings::CONVERTER_TITLE
        ))
        .id(egui::Id::unique("rm_coord_converter_win"))
        .open(&mut open)
        .resizable(true)
        .collapsible(false)
        .default_width(500.0)
        .show(ctx, |ui| {
            self.draw_free_text_bar(ui);
            ui.add_space(6.0);
            self.draw_crs_and_inputs(ui, map_center);
            ui.add_space(8.0);
            self.draw_status_line(ui);
            self.draw_result_section(ui, ctx, &mut action);
        });

        self.open = open;
        action
    }

    fn set_xy_from_wgs84(&mut self, ll: LonLat) {
        let src_geo = is_geographic_crs(&self.source_spec);
        let projected = Reprojector::from_wgs84(&self.source_spec).and_then(|rep| {
            rep.transform_coord(Coord {
                x: ll.lon,
                y: ll.lat,
            })
        });
        let (x_val, y_val, geo) = if let Ok(pt) = projected {
            (pt.x, pt.y, src_geo)
        } else {
            self.source_spec = CrsSpec::wgs84();
            self.source_custom_epsg.clear();
            (ll.lon, ll.lat, true)
        };
        if geo {
            self.x_text = format!("{x_val:.6}");
            self.y_text = format!("{y_val:.6}");
        } else {
            self.x_text = format!("{x_val:.2}");
            self.y_text = format!("{y_val:.2}");
        }
    }

    fn draw_free_text_bar(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new(strings::CONVERTER_FREE_TEXT).small().strong());
        ui.horizontal(|ui| {
            let input_w = (ui.available_width() - 96.0).max(120.0);
            let edit = ui.add_sized(
                vec2(input_w, 26.0),
                TextEdit::singleline(&mut self.free_text)
                    .hint_text(strings::CONVERTER_FREE_TEXT_HINT),
            );
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let clicked = ui
                .add_sized(
                    vec2(88.0, 26.0),
                    egui::Button::new(strings::CONVERTER_PARSE_TEXT),
                )
                .clicked();
            if enter || clicked {
                let _ = self.parse_free_text();
            }
        });
    }

    fn draw_crs_and_inputs(&mut self, ui: &mut egui::Ui, map_center: LonLat) {
        let mut trigger_convert = self.draw_crs_toolbar(ui, map_center);
        ui.add_space(6.0);
        trigger_convert |= self.draw_crs_grid(ui);
        ui.add_space(6.0);

        ui.horizontal(|ui| {
            if ui
                .button(format!("{} {}", icons::PLAY, strings::CONVERTER_CONVERT))
                .clicked()
            {
                trigger_convert = true;
            }
            ui.label(
                RichText::new(format!(
                    "{} → {}",
                    self.source_spec.display_label(),
                    self.target_spec.display_label()
                ))
                .small()
                .color(ui.visuals().weak_text_color()),
            );
        });

        if trigger_convert {
            let _ = self.convert_current();
        }
    }

    fn draw_crs_toolbar(&mut self, ui: &mut egui::Ui, map_center: LonLat) -> bool {
        let mut trigger_convert = false;
        ui.horizontal_wrapped(|ui| {
            if ui
                .button(format!(
                    "{} {}",
                    icons::CROSSHAIR,
                    strings::CONVERTER_USE_MAP_CENTER
                ))
                .clicked()
            {
                self.apply_map_center(map_center);
            }
            if ui
                .button(format!(
                    "{} {}",
                    icons::ARROWS_LEFT_RIGHT,
                    strings::CONVERTER_SWAP_CRS
                ))
                .clicked()
            {
                std::mem::swap(&mut self.source_spec, &mut self.target_spec);
                std::mem::swap(&mut self.source_custom_epsg, &mut self.target_custom_epsg);
                if let Some(res) = &self.last_result {
                    if is_geographic_crs(&self.source_spec) {
                        self.x_text = format!("{:.6}", res.target_x);
                        self.y_text = format!("{:.6}", res.target_y);
                    } else {
                        self.x_text = format!("{:.2}", res.target_x);
                        self.y_text = format!("{:.2}", res.target_y);
                    }
                }
                trigger_convert = true;
            }
        });
        trigger_convert
    }

    fn draw_crs_grid(&mut self, ui: &mut egui::Ui) -> bool {
        let mut trigger_convert = false;
        Grid::new("rm_coord_conv_grid")
            .num_columns(2)
            .spacing(vec2(10.0, 6.0))
            .show(ui, |ui| {
                ui.label(
                    RichText::new(strings::CONVERTER_SOURCE_CRS)
                        .small()
                        .strong(),
                );
                ui.vertical(|ui| {
                    if draw_crs_picker(
                        ui,
                        "rm_conv_src_crs",
                        &mut self.source_spec,
                        &mut self.source_custom_epsg,
                    ) {
                        trigger_convert = true;
                    }
                });
                ui.end_row();

                ui.label(RichText::new(strings::CONVERTER_X_LON).small());
                let x_resp = ui.add(TextEdit::singleline(&mut self.x_text).desired_width(220.0));
                if x_resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    trigger_convert = true;
                }
                ui.end_row();

                ui.label(RichText::new(strings::CONVERTER_Y_LAT).small());
                let y_resp = ui.add(TextEdit::singleline(&mut self.y_text).desired_width(220.0));
                if y_resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    trigger_convert = true;
                }
                ui.end_row();

                ui.label(
                    RichText::new(strings::CONVERTER_TARGET_CRS)
                        .small()
                        .strong(),
                );
                ui.vertical(|ui| {
                    if draw_crs_picker(
                        ui,
                        "rm_conv_dst_crs",
                        &mut self.target_spec,
                        &mut self.target_custom_epsg,
                    ) {
                        trigger_convert = true;
                    }
                });
                ui.end_row();
            });
        trigger_convert
    }

    fn draw_status_line(&self, ui: &mut egui::Ui) {
        if let Some((msg, is_error)) = &self.status_message {
            let color = if *is_error {
                ui.visuals().error_fg_color
            } else {
                ui.visuals().selection.stroke.color
            };
            ui.label(RichText::new(msg).small().color(color));
            ui.add_space(4.0);
        }
    }

    fn draw_result_section(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        action: &mut CoordConverterAction,
    ) {
        let Some(res) = self.last_result.clone() else {
            return;
        };

        Frame::new()
            .fill(ui.visuals().faint_bg_color)
            .stroke(Stroke::new(
                1.0,
                ui.visuals().widgets.noninteractive.bg_stroke.color,
            ))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(strings::CONVERTER_RESULT).small().strong());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .small_button(format!("{} {}", icons::COPY, strings::CONVERTER_COPY))
                            .clicked()
                        {
                            ctx.copy_text(res.target_formatted.clone());
                            self.status_message =
                                Some((strings::CONVERTER_COPIED.to_owned(), false));
                        }
                    });
                });

                draw_target_coords_line(ui, &res);
                ui.add_space(6.0);
                ui.separator();
                ui.add_space(4.0);
                draw_summary_grid(ui, &res);
                ui.add_space(8.0);
                draw_result_actions(ui, &self.target_spec, &res, action);
            });
    }
}

fn draw_target_coords_line(ui: &mut egui::Ui, res: &ConvertedCoordResult) {
    let text = if res.target_is_geographic {
        format!("Lon: {:.6}°   Lat: {:.6}°", res.target_x, res.target_y)
    } else {
        format!(
            "E (X): {:.2} m   N (Y): {:.2} m",
            res.target_x, res.target_y
        )
    };
    ui.label(RichText::new(text).monospace());
}

fn draw_summary_grid(ui: &mut egui::Ui, res: &ConvertedCoordResult) {
    let muted = ui.visuals().weak_text_color();
    ui.label(RichText::new(strings::CONVERTER_SUMMARY).small().strong());
    Grid::new("rm_conv_summary_grid")
        .num_columns(2)
        .spacing(vec2(10.0, 3.0))
        .show(ui, |ui| {
            ui.label(
                RichText::new(strings::CONVERTER_SUMMARY_WGS84_DD)
                    .small()
                    .color(muted),
            );
            ui.label(RichText::new(&res.dd_summary).monospace().small());
            ui.end_row();

            ui.label(
                RichText::new(strings::CONVERTER_SUMMARY_WGS84_DMS)
                    .small()
                    .color(muted),
            );
            ui.label(RichText::new(&res.dms_summary).monospace().small());
            ui.end_row();

            ui.label(
                RichText::new(strings::CONVERTER_SUMMARY_SIRGAS_UTM)
                    .small()
                    .color(muted),
            );
            let sirgas_txt = res
                .sirgas_utm_summary
                .as_deref()
                .unwrap_or(strings::CONVERTER_SIRGAS_OUT_OF_RANGE);
            ui.label(RichText::new(sirgas_txt).monospace().small());
            ui.end_row();

            ui.label(
                RichText::new(strings::CONVERTER_SUMMARY_WGS84_UTM)
                    .small()
                    .color(muted),
            );
            ui.label(RichText::new(&res.wgs84_utm_summary).monospace().small());
            ui.end_row();
        });
}

fn draw_result_actions(
    ui: &mut egui::Ui,
    target_spec: &CrsSpec,
    res: &ConvertedCoordResult,
    action: &mut CoordConverterAction,
) {
    ui.horizontal_wrapped(|ui| {
        if ui
            .button(format!(
                "{} {}",
                icons::NAVIGATION_ARROW,
                strings::CONVERTER_GOTO
            ))
            .clicked()
        {
            *action = CoordConverterAction::FlyTo {
                lonlat: res.wgs84,
                zoom: 15.0,
            };
        }
        if ui
            .button(format!(
                "{} {}",
                icons::MAP_PIN,
                strings::CONVERTER_CREATE_PLACEMARK
            ))
            .clicked()
        {
            let desc = build_placemark_description(target_spec, res);
            *action = CoordConverterAction::CreatePlacemark {
                name: res.dd_summary.clone(),
                lonlat: res.wgs84,
                description: desc,
            };
        }
    });
}

fn draw_crs_picker(
    ui: &mut egui::Ui,
    id_salt: &str,
    spec: &mut CrsSpec,
    custom_epsg_text: &mut String,
) -> bool {
    let mut changed = false;
    let selected_label = spec.display_label();
    let current_epsg = match spec {
        CrsSpec::Epsg(code) => Some(*code),
        CrsSpec::Proj4(_) => None,
    };

    ComboBox::from_id_salt(id_salt)
        .width(340.0)
        .selected_text(selected_label)
        .show_ui(ui, |ui| {
            for preset in COMMON_CRS_PRESETS {
                let is_sel =
                    current_epsg == Some(preset.epsg) && custom_epsg_text.trim().is_empty();
                if ui.selectable_label(is_sel, preset.name).clicked() {
                    *spec = CrsSpec::Epsg(preset.epsg);
                    custom_epsg_text.clear();
                    changed = true;
                }
            }
        });

    ui.horizontal(|ui| {
        ui.label(RichText::new(strings::IMPORT_CRS_CUSTOM_EPSG).small());
        let resp = ui.add(
            TextEdit::singleline(custom_epsg_text)
                .desired_width(84.0)
                .hint_text("ex.: 31983"),
        );
        if resp.changed() {
            let trimmed = custom_epsg_text.trim();
            if let Ok(code) = trimmed.parse::<u16>()
                && lookup_epsg(code).is_some()
            {
                *spec = CrsSpec::Epsg(code);
                changed = true;
            } else if trimmed.is_empty() {
                changed = true;
            }
        }
    });

    changed
}

fn validate_custom_epsg_text(raw: &str) -> Result<(), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let code = trimmed
        .parse::<u16>()
        .map_err(|_| strings::CONVERTER_ERR_INVALID_EPSG.to_owned())?;
    if lookup_epsg(code).is_none() {
        return Err(strings::CONVERTER_ERR_INVALID_EPSG.to_owned());
    }
    Ok(())
}

fn parse_scalar_input(raw: &str) -> Option<f64> {
    let trimmed = raw
        .trim()
        .trim_end_matches('°')
        .trim_end_matches(['m', 'M'])
        .trim();
    if trimmed.is_empty() {
        return None;
    }
    let normalized = trimmed.replace(',', ".");
    let val = normalized.parse::<f64>().ok()?;
    val.is_finite().then_some(val)
}

fn is_geographic_crs(spec: &CrsSpec) -> bool {
    match spec {
        CrsSpec::Epsg(4326 | 4674 | 4618) => true,
        _ => spec
            .to_proj4()
            .is_ok_and(|def| def.contains("+proj=longlat") || def.contains("+proj=latlong")),
    }
}

fn compute_conversion(
    source_spec: &CrsSpec,
    target_spec: &CrsSpec,
    x_val: f64,
    y_val: f64,
) -> Result<ConvertedCoordResult, String> {
    let to_wgs = Reprojector::to_wgs84(source_spec).map_err(|e| e.to_string())?;
    let wgs_pt = to_wgs
        .transform_coord(Coord { x: x_val, y: y_val })
        .map_err(|e| e.to_string())?;

    if !(-180.0..=180.0).contains(&wgs_pt.x) || !(-90.0..=90.0).contains(&wgs_pt.y) {
        return Err(strings::CONVERTER_ERR_INVALID_XY.to_owned());
    }

    let wgs84 = LonLat::new(wgs_pt.x, wgs_pt.y);
    let between = Reprojector::between(source_spec, target_spec).map_err(|e| e.to_string())?;
    let target_pt = between
        .transform_coord(Coord { x: x_val, y: y_val })
        .map_err(|e| e.to_string())?;

    let target_is_geographic = is_geographic_crs(target_spec);
    let target_formatted = if target_is_geographic {
        format!("{:.6}, {:.6}", target_pt.y, target_pt.x)
    } else {
        format!("{:.2}, {:.2}", target_pt.x, target_pt.y)
    };

    let dd_summary = format_lonlat(wgs84, CoordFormat::DecimalDegrees);
    let dms_summary = format_lonlat(wgs84, CoordFormat::Dms);
    let wgs_utm_epsg = wgs84_utm_epsg(wgs84);
    let wgs84_utm_summary = format_utm_for_epsg(wgs84, wgs_utm_epsg)?;
    let sirgas_utm_summary =
        sirgas2000_utm_epsg(wgs84).and_then(|epsg| format_utm_for_epsg(wgs84, epsg).ok());

    Ok(ConvertedCoordResult {
        wgs84,
        target_x: target_pt.x,
        target_y: target_pt.y,
        target_is_geographic,
        target_formatted,
        dd_summary,
        dms_summary,
        sirgas_utm_summary,
        wgs84_utm_summary,
    })
}

fn format_utm_for_epsg(ll: LonLat, epsg: u16) -> Result<String, String> {
    let (zone, is_south) = utm_zone_for_lonlat(ll);
    let hemi = if is_south { 'S' } else { 'N' };
    let rep = Reprojector::from_wgs84(&CrsSpec::Epsg(epsg)).map_err(|e| e.to_string())?;
    let pt = rep
        .transform_coord(Coord {
            x: ll.lon,
            y: ll.lat,
        })
        .map_err(|e| e.to_string())?;
    Ok(format!(
        "{zone}{hemi}  E {:.2}  N {:.2}  (EPSG:{epsg})",
        pt.x, pt.y
    ))
}

fn build_placemark_description(target_spec: &CrsSpec, res: &ConvertedCoordResult) -> String {
    let sirgas_line = res
        .sirgas_utm_summary
        .as_deref()
        .unwrap_or(strings::CONVERTER_SIRGAS_OUT_OF_RANGE);
    format!(
        "{}\n{}: {}\n{}: {}\n{}: {}\n{} ({}): {}",
        strings::CONVERTER_PLACEMARK_DESC,
        strings::CONVERTER_SUMMARY_WGS84_DD,
        res.dd_summary,
        strings::CONVERTER_SUMMARY_WGS84_DMS,
        res.dms_summary,
        strings::CONVERTER_SUMMARY_SIRGAS_UTM,
        sirgas_line,
        strings::CONVERTER_RESULT,
        target_spec.display_label(),
        res.target_formatted,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converte_wgs84_para_sirgas_utm_e_volta() {
        let mut dlg = CoordConverterDialog::default();
        dlg.open(LonLat::new(-46.633_308, -23.550_520));
        let res = dlg
            .convert_current()
            .expect("deve converter para EPSG:31983");
        assert!(!res.target_is_geographic);
        assert!(
            res.sirgas_utm_summary
                .as_deref()
                .is_some_and(|s| s.contains("23S"))
        );
        assert!(res.wgs84_utm_summary.contains("32723"));
        assert!((res.target_x - 333_280.0).abs() < 500.0);
        assert!((res.target_y - 7_394_700.0).abs() < 500.0);

        // Ida e volta a partir de texto livre UTM
        dlg.free_text = "23S 333123 7394567".to_owned();
        let from_utm = dlg.parse_free_text().expect("deve interpretar UTM");
        assert!((from_utm.wgs84.lat - (-23.55)).abs() < 0.02);
        assert!((from_utm.wgs84.lon - (-46.63)).abs() < 0.02);
    }

    #[test]
    fn renderiza_dialogo_headless_sem_panico() {
        let ctx = egui::Context::default();
        let mut dlg = CoordConverterDialog::default();
        dlg.open(LonLat::new(-47.8825, -15.7942));

        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(800.0, 600.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            let _ = dlg.show(ui.ctx(), LonLat::new(-47.8825, -15.7942));
        });
        assert_ne!(out.shapes.len(), 0);
        out.textures_delta.clear();
    }
}
