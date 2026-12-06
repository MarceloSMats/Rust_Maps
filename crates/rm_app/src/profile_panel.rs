//! Painel interativo de perfil topográfico (distância × altitude) e exportação em `PNG`.

use crate::strings;
use crossbeam_channel::{Receiver, Sender};
use egui::{
    Align2, Color32, CornerRadius, FontId, Frame, Margin, Pos2, Rect, RichText, Sense, Shape,
    Stroke, StrokeKind, Window, pos2, vec2,
};
use egui_phosphor::regular as icons;
use rm_crs::LonLat;
use rm_geom::format_distance_pt;
use rm_raster::{
    ElevationProfile, ElevationSample, ElevationSourceKind, compute_profile_with_sampler,
    export_profile_png,
};
use rm_tiles::{DEFAULT_MAX_CACHE_BYTES, TerrariumProvider};
use std::path::{Path, PathBuf};

const PROFILE_SAMPLE_COUNT: usize = 128;

struct ProfileResultEvent {
    seq: u64,
    title: String,
    result: Result<ElevationProfile, String>,
}

/// Estado do cálculo assíncrono e visualização do perfil de elevação.
pub struct ElevationProfileState {
    pub open: bool,
    pub title: String,
    pub profile: Option<ElevationProfile>,
    pub status_message: Option<(String, bool)>,
    pub loading: bool,
    pub hovered_lonlat: Option<LonLat>,
    request_seq: u64,
    result_tx: Sender<ProfileResultEvent>,
    result_rx: Receiver<ProfileResultEvent>,
}

impl Default for ElevationProfileState {
    fn default() -> Self {
        let (result_tx, result_rx) = crossbeam_channel::unbounded();
        Self {
            open: false,
            title: String::new(),
            profile: None,
            status_message: None,
            loading: false,
            hovered_lonlat: None,
            request_seq: 0,
            result_tx,
            result_rx,
        }
    }
}

impl ElevationProfileState {
    /// Dispara o cálculo do perfil em thread dedicada, priorizando `GeoTIFF`s `DEM` locais
    /// com fallback automático para `AWS Terrarium` (cache `SQLite` e rede quando online).
    pub fn request_profile(
        &mut self,
        ctx: Option<&egui::Context>,
        title: String,
        coords: Vec<LonLat>,
        local_dem_paths: Vec<PathBuf>,
        allow_online: bool,
        cache_db_path: Option<PathBuf>,
    ) {
        self.request_seq = self.request_seq.wrapping_add(1);
        let seq = self.request_seq;
        self.open = true;
        self.title.clone_from(&title);
        self.profile = None;
        self.status_message = None;
        self.loading = true;
        self.hovered_lonlat = None;

        let tx = self.result_tx.clone();
        let ctx_clone = ctx.cloned();
        std::thread::spawn(move || {
            let result = compute_profile_sync(
                &coords,
                &local_dem_paths,
                allow_online,
                cache_db_path.as_deref(),
            );
            let _ = tx.send(ProfileResultEvent { seq, title, result });
            if let Some(egui_ctx) = ctx_clone {
                egui_ctx.request_repaint();
            }
        });
    }

    /// Calcula o perfil de forma síncrona (reutilizado por testes headless determinísticos).
    #[cfg(test)]
    pub fn compute_sync_for_test(
        &mut self,
        title: String,
        coords: &[LonLat],
        local_dem_paths: &[PathBuf],
        allow_online: bool,
        cache_db_path: Option<&Path>,
    ) -> Result<(), String> {
        self.request_seq = self.request_seq.wrapping_add(1);
        self.open = true;
        self.title = title;
        self.loading = false;
        self.hovered_lonlat = None;

        match compute_profile_sync(coords, local_dem_paths, allow_online, cache_db_path) {
            Ok(profile) => {
                self.profile = Some(profile);
                self.status_message = None;
                Ok(())
            }
            Err(err) => {
                self.profile = None;
                self.status_message = Some((err.clone(), true));
                Err(err)
            }
        }
    }

    /// Drena resultados concluídos da thread trabalhadora.
    pub fn poll(&mut self) {
        while let Ok(ev) = self.result_rx.try_recv() {
            if ev.seq != self.request_seq {
                continue;
            }
            self.loading = false;
            self.title = ev.title;
            match ev.result {
                Ok(profile) => {
                    self.profile = Some(profile);
                    self.status_message = None;
                }
                Err(err) => {
                    self.profile = None;
                    self.status_message = Some((err, true));
                }
            }
        }
    }

    /// Renderiza a janela do perfil de elevação e atualiza `hovered_lonlat`.
    pub fn show(&mut self, ctx: &egui::Context) {
        self.poll();
        self.hovered_lonlat = None;
        if !self.open {
            return;
        }

        let mut open = self.open;
        let mut hovered_ll = None;
        let mut next_status: Option<(String, bool)> = None;

        Window::new(format!(
            "{} {}",
            icons::MOUNTAINS,
            strings::ELEV_PROFILE_TITLE
        ))
        .open(&mut open)
        .default_size(vec2(640.0, 420.0))
        .min_width(440.0)
        .min_height(310.0)
        .resizable(true)
        .collapsible(true)
        .show(ctx, |ui| {
            self.draw_window_body(ui, &mut hovered_ll, &mut next_status);
        });

        self.open = open;
        if self.open {
            self.hovered_lonlat = hovered_ll;
        } else {
            self.hovered_lonlat = None;
        }
        if let Some(status) = next_status {
            self.status_message = Some(status);
        }
    }

    fn draw_window_body(
        &self,
        ui: &mut egui::Ui,
        hovered_ll: &mut Option<LonLat>,
        next_status: &mut Option<(String, bool)>,
    ) {
        if !self.title.is_empty() {
            ui.label(RichText::new(&self.title).strong());
            ui.add_space(4.0);
        }

        if self.loading {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(15.0));
                ui.label(strings::ELEV_LOADING);
            });
            return;
        }

        let Some(profile) = &self.profile else {
            if let Some((msg, is_err)) = &self.status_message {
                draw_status_label(ui, msg, *is_err);
            } else {
                ui.label(RichText::new(strings::ELEV_EMPTY).weak());
            }
            return;
        };

        draw_metrics_summary(ui, profile);
        ui.add_space(6.0);
        *hovered_ll = draw_profile_chart(ui, profile);
        ui.add_space(6.0);

        ui.horizontal(|ui| {
            if ui
                .button(format!(
                    "{} {}",
                    icons::DOWNLOAD_SIMPLE,
                    strings::ELEV_EXPORT_PNG
                ))
                .clicked()
            {
                *next_status = trigger_export_png(profile, &self.title);
            }
            if let Some((msg, is_err)) = &self.status_message {
                draw_status_label(ui, msg, *is_err);
            }
        });
    }
}

/// Calcula o perfil topográfico de forma síncrona reutilizando `GeoTIFF`s locais primeiro
/// e `TerrariumProvider` como fallback.
pub fn compute_profile_sync(
    coords: &[LonLat],
    local_dem_paths: &[PathBuf],
    allow_online: bool,
    cache_db_path: Option<&Path>,
) -> Result<ElevationProfile, String> {
    let mut provider =
        TerrariumProvider::new(cache_db_path, DEFAULT_MAX_CACHE_BYTES, allow_online, None)
            .or_else(|_| TerrariumProvider::new(None, DEFAULT_MAX_CACHE_BYTES, allow_online, None))
            .ok();

    compute_profile_with_sampler(coords, PROFILE_SAMPLE_COUNT, local_dem_paths, |ll| {
        let Some(prov) = provider.as_mut() else {
            return (None, ElevationSourceKind::Unavailable);
        };
        match prov.sample_elevation(ll) {
            Some((elev, true)) => (Some(elev), ElevationSourceKind::TerrariumCache),
            Some((elev, false)) => (Some(elev), ElevationSourceKind::TerrariumOnline),
            None => (None, ElevationSourceKind::Unavailable),
        }
    })
    .map_err(|err| err.to_string())
}

fn draw_status_label(ui: &mut egui::Ui, msg: &str, is_err: bool) {
    let color = if is_err {
        ui.visuals().error_fg_color
    } else {
        ui.visuals().hyperlink_color
    };
    ui.label(RichText::new(msg).small().color(color));
}

fn draw_metrics_summary(ui: &mut egui::Ui, profile: &ElevationProfile) {
    let min_str = profile.min_elev_m.map_or_else(
        || strings::ELEV_NO_DATA_VAL.to_owned(),
        |v| format!("{v:.1} m").replace('.', ","),
    );
    let max_str = profile.max_elev_m.map_or_else(
        || strings::ELEV_NO_DATA_VAL.to_owned(),
        |v| format!("{v:.1} m").replace('.', ","),
    );
    let ascent_str = format!("+{:.0} m", profile.total_ascent_m);
    let descent_str = format!("-{:.0} m", profile.total_descent_m);
    let max_slope_str = format!("{:.1}%", profile.max_slope_pct).replace('.', ",");
    let avg_slope_str = format!("{:.1}%", profile.avg_slope_pct).replace('.', ",");

    Frame::new()
        .fill(ui.visuals().faint_bg_color)
        .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                metric_chip(
                    ui,
                    strings::ELEV_TOTAL_DIST,
                    &format_distance_pt(profile.total_distance_m),
                );
                metric_chip(ui, strings::ELEV_MIN, &min_str);
                metric_chip(ui, strings::ELEV_MAX, &max_str);
                metric_chip(ui, strings::ELEV_ASCENT, &ascent_str);
                metric_chip(ui, strings::ELEV_DESCENT, &descent_str);
                metric_chip(ui, strings::ELEV_MAX_SLOPE, &max_slope_str);
                metric_chip(ui, strings::ELEV_AVG_SLOPE, &avg_slope_str);
            });
            ui.add_space(2.0);
            ui.label(
                RichText::new(format!(
                    "{}: {}",
                    strings::ELEV_SOURCE,
                    profile.source_summary
                ))
                .small()
                .weak(),
            );
        });
}

fn metric_chip(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.label(RichText::new(format!("{label}:")).small().weak());
        ui.label(RichText::new(value).small().strong().monospace());
    });
    ui.add_space(6.0);
}

#[allow(clippy::cast_precision_loss)]
fn draw_profile_chart(ui: &mut egui::Ui, profile: &ElevationProfile) -> Option<LonLat> {
    let avail_w = ui.available_width().max(320.0);
    let chart_h = (ui.available_height() - 36.0).clamp(170.0, 260.0);
    let (outer_rect, response) = ui.allocate_exact_size(vec2(avail_w, chart_h), Sense::hover());

    let painter = ui.painter_at(outer_rect);
    let dark = ui.visuals().dark_mode;
    let bg_color = if dark {
        Color32::from_rgb(17, 24, 39)
    } else {
        Color32::from_rgb(248, 250, 252)
    };
    let grid_color = if dark {
        Color32::from_rgba_unmultiplied(148, 163, 184, 42)
    } else {
        Color32::from_rgb(226, 232, 240)
    };
    let border_color = ui.visuals().widgets.noninteractive.bg_stroke.color;
    let label_color = ui.visuals().weak_text_color();

    painter.rect_filled(outer_rect, CornerRadius::same(6), bg_color);
    painter.rect_stroke(
        outer_rect,
        CornerRadius::same(6),
        Stroke::new(1.0, border_color),
        StrokeKind::Inside,
    );

    let plot_rect = Rect::from_min_max(
        pos2(outer_rect.left() + 58.0, outer_rect.top() + 14.0),
        pos2(outer_rect.right() - 16.0, outer_rect.bottom() - 24.0),
    );
    if !plot_rect.is_positive() {
        return None;
    }

    let (Some(min_e), Some(max_e)) = (profile.min_elev_m, profile.max_elev_m) else {
        painter.text(
            plot_rect.center(),
            Align2::CENTER_CENTER,
            strings::ELEV_EMPTY,
            FontId::proportional(13.0),
            label_color,
        );
        return None;
    };

    let (y_min, y_max) = pad_elevation_bounds(min_e, max_e);
    draw_chart_axes(
        &painter,
        plot_rect,
        profile.total_distance_m,
        y_min,
        y_max,
        grid_color,
        label_color,
    );
    draw_terrain_fill_and_line(&painter, plot_rect, profile, y_min, y_max, dark);

    let hover_pos = response.hover_pos().filter(|pos| plot_rect.contains(*pos));
    hover_pos
        .and_then(|pos| draw_hover_cursor(&painter, plot_rect, profile, y_min, y_max, pos, dark))
}

fn pad_elevation_bounds(min_e: f64, max_e: f64) -> (f64, f64) {
    let span = (max_e - min_e).max(10.0);
    let pad = span * 0.1;
    (min_e - pad, max_e + pad)
}

#[allow(clippy::cast_precision_loss)]
fn draw_chart_axes(
    painter: &egui::Painter,
    plot: Rect,
    total_dist_m: f64,
    y_min: f64,
    y_max: f64,
    grid_color: Color32,
    label_color: Color32,
) {
    let steps = 4u32;
    for idx in 0..=steps {
        let frac = f32::from(u16::try_from(idx).unwrap_or(0)) / (steps as f32);
        let y_pos = plot.bottom() - frac * plot.height();
        painter.line_segment(
            [pos2(plot.left(), y_pos), pos2(plot.right(), y_pos)],
            Stroke::new(1.0, grid_color),
        );
        let elev = y_min + f64::from(frac) * (y_max - y_min);
        painter.text(
            pos2(plot.left() - 6.0, y_pos),
            Align2::RIGHT_CENTER,
            format!("{elev:.0} m"),
            FontId::proportional(10.5),
            label_color,
        );

        let x_pos = plot.left() + frac * plot.width();
        painter.line_segment(
            [pos2(x_pos, plot.top()), pos2(x_pos, plot.bottom())],
            Stroke::new(1.0, grid_color),
        );
        let dist_m = f64::from(frac) * total_dist_m;
        painter.text(
            pos2(x_pos, plot.bottom() + 4.0),
            Align2::CENTER_TOP,
            format_distance_pt(dist_m),
            FontId::proportional(10.5),
            label_color,
        );
    }
}

#[allow(clippy::cast_possible_truncation)]
fn sample_to_plot_pos(
    sample: &ElevationSample,
    plot: Rect,
    dist_span: f64,
    y_min: f64,
    elev_span: f64,
) -> Option<Pos2> {
    let elev = sample.elevation_m.filter(|val| val.is_finite())?;
    let frac_x = (sample.distance_m / dist_span).clamp(0.0, 1.0) as f32;
    let frac_y = ((elev - y_min) / elev_span).clamp(0.0, 1.0) as f32;
    Some(pos2(
        plot.left() + frac_x * plot.width(),
        plot.bottom() - frac_y * plot.height(),
    ))
}

fn draw_terrain_fill_and_line(
    painter: &egui::Painter,
    plot: Rect,
    profile: &ElevationProfile,
    y_min: f64,
    y_max: f64,
    dark: bool,
) {
    let dist_span = profile.total_distance_m.max(1e-6);
    let elev_span = (y_max - y_min).max(1e-6);
    let fill_color = if dark {
        Color32::from_rgba_unmultiplied(34, 197, 94, 64)
    } else {
        Color32::from_rgba_unmultiplied(34, 197, 94, 82)
    };
    let line_color = if dark {
        Color32::from_rgb(74, 222, 128)
    } else {
        Color32::from_rgb(22, 101, 52)
    };

    let mapped: Vec<Option<Pos2>> = profile
        .samples
        .iter()
        .map(|s| sample_to_plot_pos(s, plot, dist_span, y_min, elev_span))
        .collect();

    for pair in mapped.windows(2) {
        if let (Some(p0), Some(p1)) = (pair[0], pair[1]) {
            let bot0 = pos2(p0.x, plot.bottom());
            let bot1 = pos2(p1.x, plot.bottom());
            painter.add(Shape::convex_polygon(
                vec![p0, p1, bot1, bot0],
                fill_color,
                Stroke::NONE,
            ));
        }
    }

    let mut run = Vec::new();
    for pos_opt in mapped {
        if let Some(pt) = pos_opt {
            run.push(pt);
        } else if run.len() >= 2 {
            painter.add(Shape::line(
                std::mem::take(&mut run),
                Stroke::new(2.0, line_color),
            ));
        } else {
            run.clear();
        }
    }
    if run.len() >= 2 {
        painter.add(Shape::line(run, Stroke::new(2.0, line_color)));
    }
}

#[allow(clippy::cast_possible_truncation)]
fn draw_hover_cursor(
    painter: &egui::Painter,
    plot: Rect,
    profile: &ElevationProfile,
    y_min: f64,
    y_max: f64,
    cursor_pos: Pos2,
    dark: bool,
) -> Option<LonLat> {
    if profile.samples.is_empty() {
        return None;
    }
    let frac_x = f64::from((cursor_pos.x - plot.left()) / plot.width().max(1.0)).clamp(0.0, 1.0);
    let target_dist = frac_x * profile.total_distance_m;

    let (best_idx, best_sample) = profile
        .samples
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            (a.distance_m - target_dist)
                .abs()
                .total_cmp(&(b.distance_m - target_dist).abs())
        })?;

    let dist_span = profile.total_distance_m.max(1e-6);
    let elev_span = (y_max - y_min).max(1e-6);
    let cursor_x =
        plot.left() + ((best_sample.distance_m / dist_span).clamp(0.0, 1.0) as f32) * plot.width();
    let cursor_color = Color32::from_rgb(245, 158, 11);

    painter.line_segment(
        [pos2(cursor_x, plot.top()), pos2(cursor_x, plot.bottom())],
        Stroke::new(1.25, cursor_color),
    );

    if let Some(pt) = sample_to_plot_pos(best_sample, plot, dist_span, y_min, elev_span) {
        painter.circle_filled(pt, 4.5, cursor_color);
        painter.circle_stroke(pt, 4.5, Stroke::new(1.5, Color32::WHITE));
    }

    let slope_pct = local_slope_pct(&profile.samples, best_idx);
    draw_hover_tooltip(painter, plot, cursor_x, best_sample, slope_pct, dark);

    Some(best_sample.lonlat)
}

fn local_slope_pct(samples: &[ElevationSample], idx: usize) -> Option<f64> {
    let curr = samples.get(idx)?;
    let curr_e = curr.elevation_m.filter(|v| v.is_finite())?;
    let prev = idx
        .checked_sub(1)
        .and_then(|i| samples.get(i))
        .and_then(|s| s.elevation_m.map(|e| (s.distance_m, e)));
    let next = samples
        .get(idx + 1)
        .and_then(|s| s.elevation_m.map(|e| (s.distance_m, e)));

    let (d0, e0, d1, e1) = match (prev, next) {
        (Some((pd, pe)), Some((nd, ne))) => (pd, pe, nd, ne),
        (Some((pd, pe)), None) => (pd, pe, curr.distance_m, curr_e),
        (None, Some((nd, ne))) => (curr.distance_m, curr_e, nd, ne),
        (None, None) => return None,
    };
    let delta_d = (d1 - d0).abs();
    (delta_d > 0.01).then(|| ((e1 - e0) / delta_d) * 100.0)
}

fn draw_hover_tooltip(
    painter: &egui::Painter,
    plot: Rect,
    cursor_x: f32,
    sample: &ElevationSample,
    slope_pct: Option<f64>,
    dark: bool,
) {
    let elev_str = sample.elevation_m.map_or_else(
        || strings::ELEV_NO_DATA_VAL.to_owned(),
        |v| format!("{v:.1} m").replace('.', ","),
    );
    let slope_str = slope_pct.map_or_else(
        || strings::ELEV_NO_DATA_VAL.to_owned(),
        |v| format!("{v:+.1}%").replace('.', ","),
    );
    let text = format!(
        "{}: {}\n{}: {elev_str}\n{}: {slope_str}",
        strings::ELEV_HOVER_DIST,
        format_distance_pt(sample.distance_m),
        strings::ELEV_HOVER_ELEV,
        strings::ELEV_HOVER_SLOPE,
    );

    let box_fill = if dark {
        Color32::from_rgba_unmultiplied(15, 23, 42, 235)
    } else {
        Color32::from_rgba_unmultiplied(255, 255, 255, 240)
    };
    let box_text = if dark {
        Color32::from_rgb(248, 250, 252)
    } else {
        Color32::from_rgb(15, 23, 42)
    };

    let box_w = 148.0;
    let box_h = 52.0;
    let box_x = if cursor_x + box_w + 10.0 <= plot.right() {
        cursor_x + 8.0
    } else {
        (cursor_x - box_w - 8.0).max(plot.left() + 4.0)
    };
    let box_rect = Rect::from_min_size(pos2(box_x, plot.top() + 6.0), vec2(box_w, box_h));

    painter.rect_filled(box_rect, CornerRadius::same(5), box_fill);
    painter.rect_stroke(
        box_rect,
        CornerRadius::same(5),
        Stroke::new(1.0, Color32::from_rgb(245, 158, 11)),
        StrokeKind::Inside,
    );
    painter.text(
        pos2(box_rect.left() + 7.0, box_rect.top() + 6.0),
        Align2::LEFT_TOP,
        text,
        FontId::proportional(11.0),
        box_text,
    );
}

fn trigger_export_png(profile: &ElevationProfile, title: &str) -> Option<(String, bool)> {
    let path = rfd::FileDialog::new()
        .add_filter("PNG", &["png"])
        .set_file_name("perfil_elevacao.png")
        .save_file()?;

    let chart_title = if title.is_empty() {
        strings::ELEV_PROFILE_TITLE
    } else {
        title
    };
    Some(
        match export_profile_png(&path, profile, chart_title, 1200, 520) {
            Ok(()) => (
                format!("{}: {}", strings::ELEV_EXPORT_OK, path.display()),
                false,
            ),
            Err(err) => (format!("{}: {err}", strings::ELEV_EXPORT_ERR), true),
        },
    )
}
