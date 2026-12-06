//! Amostragem geodésica de perfil topográfico, estatísticas de elevação e exportação em PNG.

use crate::geotiff::{GeoTiffDataset, RasterError};
use geographiclib_rs::{DirectGeodesic, Geodesic, InverseGeodesic};
use image::{ImageFormat, Rgba, RgbaImage};
use rm_crs::LonLat;
use rm_export::font::{draw_text, draw_text_centered, draw_text_right};
use rm_geom::format_distance_pt;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// Origem da cota altimétrica de uma amostra do perfil.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ElevationSourceKind {
    LocalDem(String),
    TerrariumCache,
    TerrariumOnline,
    Unavailable,
}

/// Ponto amostrado ao longo da linha do perfil topográfico.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ElevationSample {
    pub distance_m: f64,
    pub lonlat: LonLat,
    pub elevation_m: Option<f64>,
    pub source: ElevationSourceKind,
}

/// Perfil topográfico completo com estatísticas de relevo e resumo de fontes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ElevationProfile {
    pub samples: Vec<ElevationSample>,
    pub total_distance_m: f64,
    pub min_elev_m: Option<f64>,
    pub max_elev_m: Option<f64>,
    pub total_ascent_m: f64,
    pub total_descent_m: f64,
    pub max_slope_pct: f64,
    pub avg_slope_pct: f64,
    pub source_summary: String,
}

struct GeodesicSegment {
    start_dist_m: f64,
    end_dist_m: f64,
    length_m: f64,
    azimuth_deg: f64,
    start: LonLat,
}

/// Amostra `sample_count` pontos equidistantes ao longo dos arcos geodésicos (`WGS 84`) de `coords`.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn sample_geodesic_line(coords: &[LonLat], sample_count: usize) -> Vec<(f64, LonLat)> {
    if coords.is_empty() || sample_count == 0 {
        return Vec::new();
    }
    if coords.len() == 1 {
        return vec![(0.0, coords[0])];
    }

    let geod = Geodesic::wgs84();
    let mut segments = Vec::with_capacity(coords.len() - 1);
    let mut total_dist = 0.0_f64;

    for pair in coords.windows(2) {
        let (len_m, az1, _, _): (f64, f64, f64, f64) =
            geod.inverse(pair[0].lat, pair[0].lon, pair[1].lat, pair[1].lon);
        let seg_len = len_m.max(0.0);
        segments.push(GeodesicSegment {
            start_dist_m: total_dist,
            end_dist_m: total_dist + seg_len,
            length_m: seg_len,
            azimuth_deg: az1,
            start: pair[0],
        });
        total_dist += seg_len;
    }

    if sample_count == 1 || total_dist <= 1e-6 {
        return vec![(0.0, coords[0])];
    }

    let mut out = Vec::with_capacity(sample_count);
    let denom = (sample_count - 1) as f64;
    let mut seg_idx = 0usize;

    for idx in 0..sample_count {
        if idx == sample_count - 1 {
            out.push((total_dist, coords[coords.len() - 1]));
            break;
        }
        let target_d = total_dist * (idx as f64) / denom;
        while seg_idx + 1 < segments.len() && target_d > segments[seg_idx].end_dist_m {
            seg_idx += 1;
        }
        let seg = &segments[seg_idx];
        let local_d = (target_d - seg.start_dist_m).clamp(0.0, seg.length_m);
        let (lat, lon, _): (f64, f64, f64) =
            geod.direct(seg.start.lat, seg.start.lon, seg.azimuth_deg, local_d);
        out.push((target_d, LonLat::new(lon, lat)));
    }

    out
}

/// Calcula o perfil topográfico priorizando estritamente os `GeoTIFF`s locais antes do `fallback`.
pub fn compute_profile_with_sampler<F>(
    coords: &[LonLat],
    sample_count: usize,
    local_dems: &[PathBuf],
    mut fallback: F,
) -> Result<ElevationProfile, RasterError>
where
    F: FnMut(LonLat) -> (Option<f64>, ElevationSourceKind),
{
    if coords.len() < 2 {
        return Err(RasterError::EmptyGeometry(
            "São necessários ao menos 2 vértices para calcular um perfil topográfico".to_owned(),
        ));
    }

    let mut opened_dems = Vec::with_capacity(local_dems.len());
    for dem_path in local_dems {
        let ds = GeoTiffDataset::open(dem_path)?;
        let label = dem_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("DEM local")
            .to_owned();
        opened_dems.push((label, ds));
    }

    let points = sample_geodesic_line(coords, sample_count.max(2));
    let total_distance_m = points.last().map_or(0.0, |&(d, _)| d);
    let mut samples = Vec::with_capacity(points.len());

    for (distance_m, lonlat) in points {
        let mut resolved: Option<(f64, ElevationSourceKind)> = None;
        for (label, ds) in &mut opened_dems {
            if let Some(elev) = ds.sample_elevation_wgs84(lonlat) {
                resolved = Some((elev, ElevationSourceKind::LocalDem(label.clone())));
                break;
            }
        }

        let (elevation_m, source) = match resolved {
            Some((elev, src)) => (Some(elev), src),
            None => fallback(lonlat),
        };
        samples.push(ElevationSample {
            distance_m,
            lonlat,
            elevation_m,
            source,
        });
    }

    Ok(summarize_profile(samples, total_distance_m))
}

fn summarize_profile(samples: Vec<ElevationSample>, total_distance_m: f64) -> ElevationProfile {
    let mut min_elev = f64::INFINITY;
    let mut max_elev = f64::NEG_INFINITY;
    let mut total_ascent_m = 0.0_f64;
    let mut total_descent_m = 0.0_f64;
    let mut max_slope_pct = 0.0_f64;
    let mut prev_valid: Option<(f64, f64)> = None;

    for sample in &samples {
        if let Some(elev) = sample.elevation_m.filter(|e| e.is_finite()) {
            min_elev = min_elev.min(elev);
            max_elev = max_elev.max(elev);
            if let Some((prev_dist, prev_elev)) = prev_valid {
                let delta_e = elev - prev_elev;
                if delta_e > 0.0 {
                    total_ascent_m += delta_e;
                } else {
                    total_descent_m += -delta_e;
                }
                let delta_d = sample.distance_m - prev_dist;
                if delta_d > 0.01 {
                    let slope = (delta_e.abs() / delta_d) * 100.0;
                    max_slope_pct = max_slope_pct.max(slope);
                }
            }
            prev_valid = Some((sample.distance_m, elev));
        }
    }

    let min_elev_m = min_elev.is_finite().then_some(min_elev);
    let max_elev_m = max_elev.is_finite().then_some(max_elev);
    let avg_slope_pct = if total_distance_m > 0.01 {
        ((total_ascent_m + total_descent_m) / total_distance_m) * 100.0
    } else {
        0.0
    };
    let source_summary = build_source_summary(&samples);

    ElevationProfile {
        samples,
        total_distance_m,
        min_elev_m,
        max_elev_m,
        total_ascent_m,
        total_descent_m,
        max_slope_pct,
        avg_slope_pct,
        source_summary,
    }
}

fn build_source_summary(samples: &[ElevationSample]) -> String {
    let mut local_names = BTreeSet::new();
    let mut has_cache = false;
    let mut has_online = false;
    let mut has_valid = false;

    for sample in samples {
        if sample.elevation_m.is_none() {
            continue;
        }
        has_valid = true;
        match &sample.source {
            ElevationSourceKind::LocalDem(name) => {
                local_names.insert(name.clone());
            }
            ElevationSourceKind::TerrariumCache => has_cache = true,
            ElevationSourceKind::TerrariumOnline => has_online = true,
            ElevationSourceKind::Unavailable => {}
        }
    }

    if !has_valid {
        return "Sem dados altimétricos".to_owned();
    }

    let mut parts = Vec::new();
    if !local_names.is_empty() {
        let joined: Vec<String> = local_names.into_iter().collect();
        parts.push(format!("DEM local ({})", joined.join(", ")));
    }
    if has_cache {
        parts.push("Terrarium (cache)".to_owned());
    }
    if has_online {
        parts.push("Terrarium (online)".to_owned());
    }
    if parts.is_empty() {
        "Indisponível".to_owned()
    } else {
        parts.join(" + ")
    }
}

struct PlotRect {
    left: i32,
    top: i32,
    width: i32,
    height: i32,
}

/// Renderiza um gráfico `RgbaImage` nítido de distância × altitude com estatísticas em PT-BR.
#[must_use]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)]
pub fn render_profile_chart(
    profile: &ElevationProfile,
    title: &str,
    width: u32,
    height: u32,
) -> RgbaImage {
    let w = width.max(320);
    let h = height.max(200);
    let mut img = RgbaImage::from_pixel(w, h, Rgba([248, 250, 252, 255]));

    draw_text(&mut img, 20, 14, title, 18.0, [15, 23, 42, 255]);

    let plot = PlotRect {
        left: 72,
        top: 48,
        width: (w as i32 - 96).max(120),
        height: (h as i32 - 116).max(80),
    };

    fill_rect(&mut img, &plot, [255, 255, 255, 255]);
    draw_rect_border(&mut img, &plot, [203, 213, 225, 255]);

    if let (Some(min_e), Some(max_e)) = (profile.min_elev_m, profile.max_elev_m) {
        let (y_min, y_max) = pad_elevation_bounds(min_e, max_e);
        draw_chart_grid(&mut img, &plot, profile.total_distance_m, y_min, y_max);
        draw_terrain_series(&mut img, &plot, profile, y_min, y_max);
    } else {
        draw_text_centered(
            &mut img,
            plot.left + plot.width / 2,
            plot.top + plot.height / 2 - 8,
            "Sem amostras altimétricas disponíveis",
            14.0,
            [100, 116, 139, 255],
        );
    }

    draw_stats_footer(&mut img, profile, h as i32);
    img
}

/// Gera e salva o gráfico do perfil topográfico em um arquivo `PNG`.
pub fn export_profile_png(
    path: &Path,
    profile: &ElevationProfile,
    title: &str,
    width: u32,
    height: u32,
) -> Result<(), RasterError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|source| RasterError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    }
    let img = render_profile_chart(profile, title, width, height);
    img.save_with_format(path, ImageFormat::Png)?;
    Ok(())
}

fn pad_elevation_bounds(min_e: f64, max_e: f64) -> (f64, f64) {
    let span = (max_e - min_e).max(10.0);
    let pad = span * 0.1;
    (min_e - pad, max_e + pad)
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss
)]
fn draw_chart_grid(
    img: &mut RgbaImage,
    plot: &PlotRect,
    total_dist_m: f64,
    y_min: f64,
    y_max: f64,
) {
    let grid_color = [226, 232, 240, 255];
    let text_color = [71, 85, 105, 255];
    let h_steps = 4;
    for idx in 0..=h_steps {
        let frac = f64::from(idx) / f64::from(h_steps);
        let py = plot.top + ((1.0 - frac) * f64::from(plot.height)).round() as i32;
        draw_hline(img, plot.left, plot.left + plot.width, py, grid_color);
        let elev_val = y_min + frac * (y_max - y_min);
        let label = format!("{elev_val:.0} m");
        draw_text_right(img, plot.left - 8, py - 5, &label, 11.0, text_color);
    }

    let v_steps = 4;
    for idx in 0..=v_steps {
        let frac = f64::from(idx) / f64::from(v_steps);
        let px = plot.left + (frac * f64::from(plot.width)).round() as i32;
        draw_vline(img, px, plot.top, plot.top + plot.height, grid_color);
        let dist_val = frac * total_dist_m;
        let label = format_distance_pt(dist_val);
        draw_text_centered(
            img,
            px,
            plot.top + plot.height + 8,
            &label,
            11.0,
            text_color,
        );
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss
)]
fn draw_terrain_series(
    img: &mut RgbaImage,
    plot: &PlotRect,
    profile: &ElevationProfile,
    y_min: f64,
    y_max: f64,
) {
    let dist_span = profile.total_distance_m.max(1e-6);
    let elev_span = (y_max - y_min).max(1e-6);
    let bottom_y = plot.top + plot.height - 1;

    let mapped: Vec<Option<(i32, i32)>> = profile
        .samples
        .iter()
        .map(|s| {
            s.elevation_m.map(|elev| {
                let fx = (s.distance_m / dist_span).clamp(0.0, 1.0);
                let fy = ((elev - y_min) / elev_span).clamp(0.0, 1.0);
                let px = plot.left + (fx * f64::from(plot.width - 1)).round() as i32;
                let py = plot.top + ((1.0 - fy) * f64::from(plot.height - 1)).round() as i32;
                (px, py)
            })
        })
        .collect();

    for pair in mapped.windows(2) {
        if let (Some((x0, y0)), Some((x1, y1))) = (pair[0], pair[1]) {
            fill_trapezoid(img, x0, y0, x1, y1, bottom_y, [186, 230, 203, 185]);
        }
    }
    for pair in mapped.windows(2) {
        if let (Some((x0, y0)), Some((x1, y1))) = (pair[0], pair[1]) {
            draw_thick_line(img, x0, y0, x1, y1, [22, 101, 52, 255]);
        }
    }
}

fn draw_stats_footer(img: &mut RgbaImage, profile: &ElevationProfile, img_h: i32) {
    let stats_line = format!(
        "Distância: {} • Subida: +{:.0} m • Descida: -{:.0} m • Incl. máx.: {:.1}% • Média: {:.1}%",
        format_distance_pt(profile.total_distance_m),
        profile.total_ascent_m,
        profile.total_descent_m,
        profile.max_slope_pct,
        profile.avg_slope_pct,
    )
    .replace('.', ",");

    let source_line = format!("Fonte altimétrica: {}", profile.source_summary);
    draw_text(img, 20, img_h - 42, &stats_line, 12.0, [30, 41, 59, 255]);
    draw_text(
        img,
        20,
        img_h - 22,
        &source_line,
        11.0,
        [100, 116, 139, 255],
    );
}

#[allow(clippy::cast_sign_loss)]
fn fill_rect(img: &mut RgbaImage, rect: &PlotRect, color: [u8; 4]) {
    let x_end = (rect.left + rect.width).min(img.width().cast_signed());
    let y_end = (rect.top + rect.height).min(img.height().cast_signed());
    for py in rect.top.max(0)..y_end {
        for px in rect.left.max(0)..x_end {
            img.put_pixel(px as u32, py as u32, Rgba(color));
        }
    }
}

fn draw_rect_border(img: &mut RgbaImage, rect: &PlotRect, color: [u8; 4]) {
    draw_hline(img, rect.left, rect.left + rect.width, rect.top, color);
    draw_hline(
        img,
        rect.left,
        rect.left + rect.width,
        rect.top + rect.height,
        color,
    );
    draw_vline(img, rect.left, rect.top, rect.top + rect.height, color);
    draw_vline(
        img,
        rect.left + rect.width,
        rect.top,
        rect.top + rect.height,
        color,
    );
}

#[allow(clippy::cast_sign_loss)]
fn draw_hline(img: &mut RgbaImage, x0: i32, x1: i32, y: i32, color: [u8; 4]) {
    if y < 0 || y >= img.height().cast_signed() {
        return;
    }
    let start = x0.max(0);
    let end = x1.min(img.width().cast_signed() - 1);
    for px in start..=end {
        img.put_pixel(px as u32, y as u32, Rgba(color));
    }
}

#[allow(clippy::cast_sign_loss)]
fn draw_vline(img: &mut RgbaImage, x: i32, y0: i32, y1: i32, color: [u8; 4]) {
    if x < 0 || x >= img.width().cast_signed() {
        return;
    }
    let start = y0.max(0);
    let end = y1.min(img.height().cast_signed() - 1);
    for py in start..=end {
        img.put_pixel(x as u32, py as u32, Rgba(color));
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
fn fill_trapezoid(
    img: &mut RgbaImage,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    bottom_y: i32,
    color: [u8; 4],
) {
    let (sx, sy, ex, ey) = if x0 <= x1 {
        (x0, y0, x1, y1)
    } else {
        (x1, y1, x0, y0)
    };
    let span = f64::from((ex - sx).max(1));
    for px in sx..=ex {
        let t = (f64::from(px - sx) / span).clamp(0.0, 1.0);
        let top_y = (f64::from(sy) + t * f64::from(ey - sy)).round() as i32;
        for py in top_y..=bottom_y {
            blend_px(img, px, py, color);
        }
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
fn draw_thick_line(img: &mut RgbaImage, x0: i32, y0: i32, x1: i32, y1: i32, color: [u8; 4]) {
    let steps = (x1 - x0).abs().max((y1 - y0).abs()).max(1);
    for step in 0..=steps {
        let t = f64::from(step) / f64::from(steps);
        let cx = (f64::from(x0) + t * f64::from(x1 - x0)).round() as i32;
        let cy = (f64::from(y0) + t * f64::from(y1 - y0)).round() as i32;
        blend_px(img, cx, cy, color);
        blend_px(img, cx, cy - 1, color);
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn blend_px(img: &mut RgbaImage, x: i32, y: i32, src: [u8; 4]) {
    if x < 0 || y < 0 || x >= img.width().cast_signed() || y >= img.height().cast_signed() {
        return;
    }
    let ux = x as u32;
    let uy = y as u32;
    let alpha = f32::from(src[3]) / 255.0;
    if alpha >= 0.999 {
        img.put_pixel(ux, uy, Rgba(src));
        return;
    }
    let dst = img.get_pixel(ux, uy).0;
    let inv = 1.0 - alpha;
    img.put_pixel(
        ux,
        uy,
        Rgba([
            (f32::from(src[0]) * alpha + f32::from(dst[0]) * inv).round() as u8,
            (f32::from(src[1]) * alpha + f32::from(dst[1]) * inv).round() as u8,
            (f32::from(src[2]) * alpha + f32::from(dst[2]) * inv).round() as u8,
            255,
        ]),
    );
}
