//! Layout cartográfico, legenda automática e renderizador CPU fallback.

use crate::font::{draw_text, draw_text_centered, draw_text_right, measure_text};
use geo_types::{Coord, Geometry, LineString, Polygon};
use image::imageops::FilterType;
use image::{Rgba, RgbaImage};
use rm_core::{ColorRgba, GeometryKind, Symbology, WorkspaceState};
use rm_crs::{CoordFormat, LonLat, format_lonlat};
use rm_render::{Camera, Camera2D};
use serde::{Deserialize, Serialize};

/// Formatos de saída suportados pela exportação cartográfica.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExportImageFormat {
    Png,
    Jpeg { quality: u8 },
    Pdf,
}

/// Entrada individual da legenda do mapa.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LegendEntry {
    pub label: String,
    pub fill: ColorRgba,
    pub stroke: ColorRgba,
    pub point: ColorRgba,
    pub kind: GeometryKind,
    pub is_group_header: bool,
}

/// Opções de composição cartográfica do mapa exportado.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct MapExportOptions {
    pub title: String,
    pub subtitle: String,
    pub width_px: u32,
    pub height_px: u32,
    pub include_legend: bool,
    pub include_scale_bar: bool,
    pub include_north_arrow: bool,
    pub include_coords: bool,
    pub include_attribution: bool,
    pub coord_format: CoordFormat,
    pub dark_theme: bool,
    pub attributions: Vec<String>,
    pub legend_entries: Vec<LegendEntry>,
}

impl Default for MapExportOptions {
    fn default() -> Self {
        Self {
            title: "Mapa".to_owned(),
            subtitle: String::new(),
            width_px: 1920,
            height_px: 1080,
            include_legend: true,
            include_scale_bar: true,
            include_north_arrow: true,
            include_coords: true,
            include_attribution: true,
            coord_format: CoordFormat::DecimalDegrees,
            dark_theme: false,
            attributions: vec!["RustMaps".to_owned()],
            legend_entries: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct RectPx {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ThemePalette {
    pub canvas_bg: [u8; 4],
    pub panel_bg: [u8; 4],
    pub border: [u8; 4],
    pub text_primary: [u8; 4],
    pub text_secondary: [u8; 4],
    pub badge_bg: [u8; 4],
    pub accent: [u8; 4],
}

impl ThemePalette {
    #[must_use]
    pub const fn for_dark(dark: bool) -> Self {
        if dark {
            Self {
                canvas_bg: [15, 23, 42, 255],
                panel_bg: [24, 34, 56, 255],
                border: [71, 85, 105, 255],
                text_primary: [241, 245, 249, 255],
                text_secondary: [148, 163, 184, 255],
                badge_bg: [15, 23, 42, 220],
                accent: [56, 189, 248, 255],
            }
        } else {
            Self {
                canvas_bg: [248, 250, 252, 255],
                panel_bg: [255, 255, 255, 255],
                border: [148, 163, 184, 255],
                text_primary: [15, 23, 42, 255],
                text_secondary: [71, 85, 105, 255],
                badge_bg: [255, 255, 255, 228],
                accent: [37, 99, 235, 255],
            }
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct CartographicLayout {
    pub width: u32,
    pub height: u32,
    pub pad: u32,
    pub map_rect: RectPx,
    pub legend_rect: Option<RectPx>,
    pub scale_label: String,
    pub scale_bar_px: f32,
    pub bearing_rad: f64,
    pub coords_line: String,
    pub bounds_line: String,
    pub attribution_line: String,
    pub has_header: bool,
    pub has_footer: bool,
    pub header_y: u32,
    pub footer_y: u32,
}

impl CartographicLayout {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    pub fn compute(map_rgba: &RgbaImage, camera: &Camera2D, opts: &MapExportOptions) -> Self {
        let width = if opts.width_px > 0 {
            opts.width_px.max(320)
        } else {
            map_rgba.width().max(320)
        };
        let height = if opts.height_px > 0 {
            opts.height_px.max(240)
        } else {
            map_rgba.height().max(240)
        };
        let pad = (width.min(height) / 40).clamp(12, 28);

        let has_title = !opts.title.trim().is_empty();
        let has_subtitle = !opts.subtitle.trim().is_empty();
        let has_header = has_title || has_subtitle;
        let header_h = match (has_title, has_subtitle) {
            (false, false) => 0,
            (true, false) | (false, true) => 38,
            (true, true) => 58,
        };

        let attribution_line = build_attribution_line(opts);
        let has_footer = opts.include_coords || !attribution_line.is_empty();
        let footer_h = if has_footer { 42 } else { 0 };

        let content_top = pad + header_h;
        let content_h = height.saturating_sub(content_top + pad + footer_h).max(80);
        let (map_rect, legend_rect) =
            compute_map_and_legend_rects(width, pad, content_top, content_h, opts);

        let (scale_label, raw_bar_px) = camera.nice_scale_bar();
        let vp_w = camera.viewport_size_px()[0].max(1.0);
        let ratio = (map_rect.w as f32) / vp_w;
        let max_bar = (map_rect.w as f32 * 0.35).max(48.0);
        let scale_bar_px = (raw_bar_px * ratio).clamp(40.0, max_bar);

        let (coords_line, bounds_line) = if opts.include_coords {
            let center_s = format_lonlat(camera.center, opts.coord_format);
            let (min_lon, max_lon, min_lat, max_lat) = camera.visible_lonlat_bounds();
            let sw = format_lonlat(LonLat::new(min_lon, min_lat), opts.coord_format);
            let ne = format_lonlat(LonLat::new(max_lon, max_lat), opts.coord_format);
            (
                format!("Centro: {center_s}  •  WGS 84"),
                format!("Limites: {sw}  –  {ne}"),
            )
        } else {
            (String::new(), String::new())
        };

        Self {
            width,
            height,
            pad,
            map_rect,
            legend_rect,
            scale_label,
            scale_bar_px,
            bearing_rad: camera.bearing_rad(),
            coords_line,
            bounds_line,
            attribution_line,
            has_header,
            has_footer,
            header_y: pad,
            footer_y: content_top + content_h + 10,
        }
    }
}

fn build_attribution_line(opts: &MapExportOptions) -> String {
    if !opts.include_attribution {
        return String::new();
    }
    let joined = opts
        .attributions
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" • ");
    if joined.is_empty() {
        "RustMaps".to_owned()
    } else {
        joined
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn compute_map_and_legend_rects(
    width: u32,
    pad: u32,
    content_top: u32,
    content_h: u32,
    opts: &MapExportOptions,
) -> (RectPx, Option<RectPx>) {
    let show_legend = opts.include_legend && !opts.legend_entries.is_empty();
    if show_legend && width >= 560 {
        let gap = 14u32;
        let legend_w = (f64::from(width) * 0.24).clamp(170.0, 290.0) as u32;
        let map_w = width.saturating_sub(pad * 2 + gap + legend_w).max(160);
        return (
            RectPx {
                x: pad,
                y: content_top,
                w: map_w,
                h: content_h,
            },
            Some(RectPx {
                x: pad + map_w + gap,
                y: content_top,
                w: legend_w,
                h: content_h,
            }),
        );
    }

    let map_w = width.saturating_sub(pad * 2).max(160);
    let inner_legend = if show_legend {
        let lw = (map_w / 3).clamp(130, 220);
        let entry_count = u32::try_from(opts.legend_entries.len()).unwrap_or(u32::MAX);
        let lh = entry_count
            .saturating_mul(22)
            .saturating_add(36)
            .min(content_h / 2);
        Some(RectPx {
            x: pad + map_w.saturating_sub(lw + 12),
            y: content_top + content_h.saturating_sub(lh + 12),
            w: lw,
            h: lh,
        })
    } else {
        None
    };
    (
        RectPx {
            x: pad,
            y: content_top,
            w: map_w,
            h: content_h,
        },
        inner_legend,
    )
}

/// Extrai as entradas de legenda das camadas visíveis do workspace (ordem topo-para-base).
#[must_use]
pub fn build_legend_entries(workspace: &WorkspaceState) -> Vec<LegendEntry> {
    let mut entries = Vec::new();
    for (layer_id, _opacity) in workspace.ordered_visible_layers().into_iter().rev() {
        let Some(layer) = workspace.layers.get(&layer_id) else {
            continue;
        };
        let kind = layer.geometry_kind();
        match &layer.symbology {
            Symbology::Single => entries.push(LegendEntry {
                label: layer.name.clone(),
                fill: layer.style.fill_color,
                stroke: layer.style.stroke_color,
                point: layer.style.point_color,
                kind,
                is_group_header: false,
            }),
            Symbology::Categorized { categories, .. } => {
                entries.push(LegendEntry {
                    label: layer.name.clone(),
                    fill: layer.style.fill_color,
                    stroke: layer.style.stroke_color,
                    point: layer.style.point_color,
                    kind,
                    is_group_header: true,
                });
                for cat in categories.iter().filter(|c| c.visible) {
                    entries.push(LegendEntry {
                        label: cat.label.clone(),
                        fill: cat.style.fill_color,
                        stroke: cat.style.stroke_color,
                        point: cat.style.point_color,
                        kind,
                        is_group_header: false,
                    });
                }
            }
            Symbology::Graduated { classes, .. } => {
                entries.push(LegendEntry {
                    label: layer.name.clone(),
                    fill: layer.style.fill_color,
                    stroke: layer.style.stroke_color,
                    point: layer.style.point_color,
                    kind,
                    is_group_header: true,
                });
                for cls in classes.iter().filter(|c| c.visible) {
                    entries.push(LegendEntry {
                        label: cls.label.clone(),
                        fill: cls.style.fill_color,
                        stroke: cls.style.stroke_color,
                        point: cls.style.point_color,
                        kind,
                        is_group_header: false,
                    });
                }
            }
        }
    }
    entries
}

/// Renderiza um mapa vetorial na CPU para uso em ambiente headless/testes sem GPU.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn render_cpu_fallback_map(
    width: u32,
    height: u32,
    camera: &Camera2D,
    workspace: &WorkspaceState,
    bg_rgba: [u8; 4],
) -> RgbaImage {
    let w = width.max(1);
    let h = height.max(1);
    let mut img = RgbaImage::from_pixel(w, h, Rgba(bg_rgba));
    draw_subtle_grid(&mut img, bg_rgba);

    let mut cam = camera.clone();
    cam.set_viewport_size(w as f32, h as f32);

    for (layer_id, opacity) in workspace.ordered_visible_layers() {
        let Some(layer) = workspace.layers.get(&layer_id) else {
            continue;
        };
        let alpha_mul = opacity.clamp(0.0, 1.0);
        for feat in &layer.features {
            if !layer.is_feature_visible(feat) {
                continue;
            }
            let style = layer.resolve_feature_style(feat);
            let fill = scale_alpha(style.fill_color.0, alpha_mul);
            let stroke = scale_alpha(style.stroke_color.0, alpha_mul);
            let pt_fill = scale_alpha(style.point_color.0, alpha_mul);
            let pt_stroke = scale_alpha(style.point_stroke_color.0, alpha_mul);
            draw_cpu_geometry(
                &mut img,
                &cam,
                &feat.geometry,
                fill,
                stroke,
                style.stroke_width_px.max(1.0),
                pt_fill,
                pt_stroke,
                style.point_radius_px.max(2.0),
            );
        }
    }
    img
}

/// Compõe a imagem cartográfica final com moldura, título, legenda, barra de escala,
/// seta de norte e rodapé de coordenadas/atribuição.
#[must_use]
pub fn compose_cartographic_image(
    map_rgba: &RgbaImage,
    camera: &Camera2D,
    opts: &MapExportOptions,
) -> RgbaImage {
    let layout = CartographicLayout::compute(map_rgba, camera, opts);
    let palette = ThemePalette::for_dark(opts.dark_theme);
    let mut canvas = RgbaImage::from_pixel(layout.width, layout.height, Rgba(palette.canvas_bg));

    if layout.has_header {
        draw_header(&mut canvas, &layout, opts, &palette);
    }

    draw_map_viewport(&mut canvas, map_rgba, &layout, &palette);

    if opts.include_scale_bar {
        draw_scale_bar_overlay(&mut canvas, &layout, &palette);
    }
    if opts.include_north_arrow {
        draw_north_arrow_overlay(&mut canvas, &layout, &palette);
    }
    if let Some(legend_rect) = layout.legend_rect {
        draw_legend_panel(&mut canvas, legend_rect, &opts.legend_entries, &palette);
    }
    if layout.has_footer {
        draw_footer(&mut canvas, &layout, &palette);
    }

    canvas
}

#[allow(clippy::cast_possible_wrap)]
fn draw_header(
    canvas: &mut RgbaImage,
    layout: &CartographicLayout,
    opts: &MapExportOptions,
    palette: &ThemePalette,
) {
    let pad = layout.pad as i32;
    let mut y = layout.header_y as i32;
    if !opts.title.trim().is_empty() {
        draw_text(
            canvas,
            pad,
            y,
            opts.title.trim(),
            20.0,
            palette.text_primary,
        );
        y += 26;
    }
    if !opts.subtitle.trim().is_empty() {
        draw_text(
            canvas,
            pad,
            y,
            opts.subtitle.trim(),
            13.0,
            palette.text_secondary,
        );
    }
}

fn draw_map_viewport(
    canvas: &mut RgbaImage,
    map_rgba: &RgbaImage,
    layout: &CartographicLayout,
    palette: &ThemePalette,
) {
    let rect = layout.map_rect;
    let resized = if map_rgba.width() == rect.w && map_rgba.height() == rect.h {
        None
    } else {
        Some(image::imageops::resize(
            map_rgba,
            rect.w,
            rect.h,
            FilterType::Triangle,
        ))
    };
    let src = resized.as_ref().unwrap_or(map_rgba);
    for sy in 0..rect.h {
        for sx in 0..rect.w {
            let px = *src.get_pixel(sx, sy);
            canvas.put_pixel(rect.x + sx, rect.y + sy, px);
        }
    }
    stroke_rect(canvas, rect, 2, palette.border);
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap
)]
fn draw_scale_bar_overlay(
    canvas: &mut RgbaImage,
    layout: &CartographicLayout,
    palette: &ThemePalette,
) {
    let bar_w = layout.scale_bar_px.round().max(40.0) as u32;
    let (lbl_w, _) = measure_text(&layout.scale_label, 12.0);
    let badge_w = bar_w.max(lbl_w) + 20;
    let badge_h = 36u32;
    let bx = layout.map_rect.x + 12;
    let by = layout
        .map_rect
        .y
        .saturating_add(layout.map_rect.h.saturating_sub(badge_h + 12));
    let badge = RectPx {
        x: bx,
        y: by,
        w: badge_w,
        h: badge_h,
    };
    fill_rect_blend(canvas, badge, palette.badge_bg);
    stroke_rect(canvas, badge, 1, palette.border);

    draw_text_centered(
        canvas,
        (bx + badge_w / 2) as i32,
        (by + 5) as i32,
        &layout.scale_label,
        12.0,
        palette.text_primary,
    );

    let bar_x = bx + (badge_w - bar_w) / 2;
    let bar_y = by + 22;
    let segs = 4u32;
    let seg_w = (bar_w / segs).max(1);
    for idx in 0..segs {
        let sx = bar_x + idx * seg_w;
        let sw = if idx + 1 == segs {
            bar_x + bar_w - sx
        } else {
            seg_w
        };
        let color = if idx % 2 == 0 {
            palette.text_primary
        } else {
            palette.panel_bg
        };
        fill_rect_blend(
            canvas,
            RectPx {
                x: sx,
                y: bar_y,
                w: sw,
                h: 6,
            },
            color,
        );
    }
    stroke_rect(
        canvas,
        RectPx {
            x: bar_x,
            y: bar_y,
            w: bar_w,
            h: 6,
        },
        1,
        palette.text_primary,
    );
}

#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap
)]
fn draw_north_arrow_overlay(
    canvas: &mut RgbaImage,
    layout: &CartographicLayout,
    palette: &ThemePalette,
) {
    let radius = 22.0_f32;
    let cx = (layout.map_rect.x + layout.map_rect.w).saturating_sub(36) as f32;
    let cy = (layout.map_rect.y + 36) as f32;

    draw_filled_circle(canvas, cx, cy, radius, palette.badge_bg);
    draw_circle_outline(canvas, cx, cy, radius, 1.5, palette.border);

    let (sin_b, cos_b) = (layout.bearing_rad as f32).sin_cos();
    let rot = |lx: f32, ly: f32| -> (f32, f32) {
        (cx + lx * cos_b - ly * sin_b, cy + lx * sin_b + ly * cos_b)
    };

    let tip = rot(0.0, -14.0);
    let left = rot(-6.5, 9.0);
    let notch = rot(0.0, 4.0);
    let right = rot(6.5, 9.0);

    // Metade direita em destaque, esquerda em tom secundário.
    fill_triangle(canvas, tip, notch, right, palette.accent);
    fill_triangle(canvas, tip, left, notch, palette.text_primary);

    draw_text_centered(
        canvas,
        cx.round() as i32,
        (cy + radius + 3.0).round() as i32,
        "N",
        11.0,
        palette.text_primary,
    );
}

#[allow(clippy::cast_possible_wrap)]
fn draw_legend_panel(
    canvas: &mut RgbaImage,
    rect: RectPx,
    entries: &[LegendEntry],
    palette: &ThemePalette,
) {
    fill_rect_blend(canvas, rect, palette.panel_bg);
    stroke_rect(canvas, rect, 1, palette.border);

    let pad_x = (rect.x + 10) as i32;
    let mut cur_y = (rect.y + 10) as i32;
    draw_text(canvas, pad_x, cur_y, "Legenda", 14.0, palette.text_primary);
    cur_y += 22;

    fill_rect_blend(
        canvas,
        RectPx {
            x: rect.x + 10,
            y: cur_y.cast_unsigned(),
            w: rect.w.saturating_sub(20),
            h: 1,
        },
        palette.border,
    );
    cur_y += 8;

    let max_y = (rect.y + rect.h).saturating_sub(18) as i32;
    for entry in entries {
        if cur_y > max_y {
            break;
        }
        if entry.is_group_header {
            draw_text(
                canvas,
                pad_x,
                cur_y + 2,
                &entry.label,
                12.0,
                palette.text_primary,
            );
            cur_y += 20;
        } else {
            draw_legend_swatch(canvas, rect.x + 12, cur_y.cast_unsigned() + 1, entry);
            draw_text(
                canvas,
                (rect.x + 36) as i32,
                cur_y + 2,
                &entry.label,
                11.0,
                palette.text_secondary,
            );
            cur_y += 20;
        }
    }
}

#[allow(clippy::cast_precision_loss)]
fn draw_legend_swatch(canvas: &mut RgbaImage, sx: u32, sy: u32, entry: &LegendEntry) {
    match entry.kind {
        GeometryKind::Point => {
            let cx = sx as f32 + 8.0;
            let cy = sy as f32 + 7.0;
            draw_filled_circle(canvas, cx, cy, 5.0, entry.point.0);
            draw_circle_outline(canvas, cx, cy, 5.0, 1.2, entry.stroke.0);
        }
        GeometryKind::Line => {
            let y_mid = sy as f32 + 7.0;
            draw_thick_segment(
                canvas,
                [sx as f32 + 1.0, y_mid],
                [sx as f32 + 15.0, y_mid],
                2.5,
                entry.stroke.0,
            );
        }
        GeometryKind::Polygon | GeometryKind::Mixed => {
            let box_rect = RectPx {
                x: sx + 1,
                y: sy + 1,
                w: 15,
                h: 11,
            };
            fill_rect_blend(canvas, box_rect, entry.fill.0);
            stroke_rect(canvas, box_rect, 1, entry.stroke.0);
        }
    }
}

#[allow(clippy::cast_possible_wrap)]
fn draw_footer(canvas: &mut RgbaImage, layout: &CartographicLayout, palette: &ThemePalette) {
    let left_x = layout.pad as i32;
    let right_x = (layout.width.saturating_sub(layout.pad)) as i32;
    let y = layout.footer_y as i32;

    if !layout.coords_line.is_empty() {
        draw_text(
            canvas,
            left_x,
            y,
            &layout.coords_line,
            11.0,
            palette.text_primary,
        );
        draw_text(
            canvas,
            left_x,
            y + 15,
            &layout.bounds_line,
            10.5,
            palette.text_secondary,
        );
    }

    if !layout.attribution_line.is_empty() {
        draw_text_right(
            canvas,
            right_x,
            y + 6,
            &layout.attribution_line,
            11.0,
            palette.text_secondary,
        );
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn scale_alpha(rgba: [u8; 4], factor: f32) -> [u8; 4] {
    [
        rgba[0],
        rgba[1],
        rgba[2],
        (f32::from(rgba[3]) * factor).round().clamp(0.0, 255.0) as u8,
    ]
}

fn draw_subtle_grid(img: &mut RgbaImage, bg: [u8; 4]) {
    let luma = (u16::from(bg[0]) + u16::from(bg[1]) + u16::from(bg[2])) / 3;
    let line_color = if luma > 128 {
        [
            bg[0].saturating_sub(18),
            bg[1].saturating_sub(18),
            bg[2].saturating_sub(18),
            255,
        ]
    } else {
        [
            bg[0].saturating_add(18),
            bg[1].saturating_add(18),
            bg[2].saturating_add(18),
            255,
        ]
    };
    let step = 64u32;
    for x in (step..img.width()).step_by(step as usize) {
        for y in 0..img.height() {
            img.put_pixel(x, y, Rgba(line_color));
        }
    }
    for y in (step..img.height()).step_by(step as usize) {
        for x in 0..img.width() {
            img.put_pixel(x, y, Rgba(line_color));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_cpu_geometry(
    img: &mut RgbaImage,
    cam: &Camera2D,
    geom: &Geometry<f64>,
    fill: [u8; 4],
    stroke: [u8; 4],
    stroke_w: f32,
    pt_fill: [u8; 4],
    pt_stroke: [u8; 4],
    pt_radius: f32,
) {
    match geom {
        Geometry::Point(pt) => {
            let pos = cam.lonlat_to_local_px(LonLat::new(pt.x(), pt.y()));
            draw_filled_circle(img, pos[0], pos[1], pt_radius, pt_fill);
            draw_circle_outline(img, pos[0], pos[1], pt_radius, 1.5, pt_stroke);
        }
        Geometry::MultiPoint(mp) => {
            for pt in &mp.0 {
                let pos = cam.lonlat_to_local_px(LonLat::new(pt.x(), pt.y()));
                draw_filled_circle(img, pos[0], pos[1], pt_radius, pt_fill);
                draw_circle_outline(img, pos[0], pos[1], pt_radius, 1.5, pt_stroke);
            }
        }
        Geometry::Line(line) => {
            let p0 = cam.lonlat_to_local_px(LonLat::new(line.start.x, line.start.y));
            let p1 = cam.lonlat_to_local_px(LonLat::new(line.end.x, line.end.y));
            draw_thick_segment(img, p0, p1, stroke_w, stroke);
        }
        Geometry::LineString(ls) => draw_cpu_linestring(img, cam, ls, stroke, stroke_w),
        Geometry::MultiLineString(mls) => {
            for ls in &mls.0 {
                draw_cpu_linestring(img, cam, ls, stroke, stroke_w);
            }
        }
        Geometry::Polygon(poly) => draw_cpu_polygon(img, cam, poly, fill, stroke, stroke_w),
        Geometry::MultiPolygon(mp) => {
            for poly in &mp.0 {
                draw_cpu_polygon(img, cam, poly, fill, stroke, stroke_w);
            }
        }
        Geometry::Rect(r) => draw_cpu_polygon(img, cam, &r.to_polygon(), fill, stroke, stroke_w),
        Geometry::Triangle(t) => {
            draw_cpu_polygon(img, cam, &t.to_polygon(), fill, stroke, stroke_w);
        }
        Geometry::GeometryCollection(gc) => {
            for sub in &gc.0 {
                draw_cpu_geometry(
                    img, cam, sub, fill, stroke, stroke_w, pt_fill, pt_stroke, pt_radius,
                );
            }
        }
    }
}

fn draw_cpu_linestring(
    img: &mut RgbaImage,
    cam: &Camera2D,
    ls: &LineString<f64>,
    stroke: [u8; 4],
    stroke_w: f32,
) {
    for seg in ls.0.windows(2) {
        let p0 = cam.lonlat_to_local_px(LonLat::new(seg[0].x, seg[0].y));
        let p1 = cam.lonlat_to_local_px(LonLat::new(seg[1].x, seg[1].y));
        draw_thick_segment(img, p0, p1, stroke_w, stroke);
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss
)]
fn draw_cpu_polygon(
    img: &mut RgbaImage,
    cam: &Camera2D,
    poly: &Polygon<f64>,
    fill: [u8; 4],
    stroke: [u8; 4],
    stroke_w: f32,
) {
    let to_px = |c: &Coord<f64>| cam.lonlat_to_local_px(LonLat::new(c.x, c.y));
    let mut rings: Vec<Vec<[f32; 2]>> = Vec::with_capacity(1 + poly.interiors().len());
    rings.push(poly.exterior().0.iter().map(to_px).collect());
    for hole in poly.interiors() {
        rings.push(hole.0.iter().map(to_px).collect());
    }

    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for pt in rings.iter().flatten() {
        min_y = min_y.min(pt[1]);
        max_y = max_y.max(pt[1]);
    }
    let y0 = (min_y.floor() as i32).max(0);
    let y1 = (max_y.ceil() as i32).min(img.height() as i32 - 1);
    let img_w = img.width() as i32;

    if fill[3] > 0 && y0 <= y1 {
        let mut xs = Vec::new();
        for py in y0..=y1 {
            let scan_y = py as f32 + 0.5;
            xs.clear();
            for ring in &rings {
                for edge in ring.windows(2) {
                    let (ax, ay) = (edge[0][0], edge[0][1]);
                    let (bx, by) = (edge[1][0], edge[1][1]);
                    if (ay <= scan_y && by > scan_y) || (by <= scan_y && ay > scan_y) {
                        let t = (scan_y - ay) / (by - ay);
                        xs.push(ax + t * (bx - ax));
                    }
                }
            }
            xs.sort_by(f32::total_cmp);
            for pair in xs.as_chunks::<2>().0 {
                let x_start = (pair[0].ceil() as i32).max(0);
                let x_end = (pair[1].floor() as i32).min(img_w - 1);
                for px in x_start..=x_end {
                    blend_pixel(img, px as u32, py as u32, fill);
                }
            }
        }
    }

    draw_cpu_linestring(img, cam, poly.exterior(), stroke, stroke_w);
    for hole in poly.interiors() {
        draw_cpu_linestring(img, cam, hole, stroke, stroke_w);
    }
}

fn fill_rect_blend(img: &mut RgbaImage, rect: RectPx, color: [u8; 4]) {
    if color[3] == 0 {
        return;
    }
    let x_end = rect.x.saturating_add(rect.w).min(img.width());
    let y_end = rect.y.saturating_add(rect.h).min(img.height());
    for y in rect.y..y_end {
        for x in rect.x..x_end {
            blend_pixel(img, x, y, color);
        }
    }
}

fn stroke_rect(img: &mut RgbaImage, rect: RectPx, thickness: u32, color: [u8; 4]) {
    if thickness == 0 || rect.w == 0 || rect.h == 0 {
        return;
    }
    let t = thickness.min(rect.w).min(rect.h);
    fill_rect_blend(
        img,
        RectPx {
            x: rect.x,
            y: rect.y,
            w: rect.w,
            h: t,
        },
        color,
    );
    fill_rect_blend(
        img,
        RectPx {
            x: rect.x,
            y: rect.y + rect.h - t,
            w: rect.w,
            h: t,
        },
        color,
    );
    fill_rect_blend(
        img,
        RectPx {
            x: rect.x,
            y: rect.y,
            w: t,
            h: rect.h,
        },
        color,
    );
    fill_rect_blend(
        img,
        RectPx {
            x: rect.x + rect.w - t,
            y: rect.y,
            w: t,
            h: rect.h,
        },
        color,
    );
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss
)]
fn draw_thick_segment(img: &mut RgbaImage, a: [f32; 2], b: [f32; 2], width: f32, color: [u8; 4]) {
    if color[3] == 0 {
        return;
    }
    let half = (width * 0.5).max(0.5);
    let pad = half + 1.5;
    let min_x = (a[0].min(b[0]) - pad).floor().max(0.0) as i32;
    let max_x = (a[0].max(b[0]) + pad)
        .ceil()
        .min((img.width() as i32 - 1) as f32) as i32;
    let min_y = (a[1].min(b[1]) - pad).floor().max(0.0) as i32;
    let max_y = (a[1].max(b[1]) + pad)
        .ceil()
        .min((img.height() as i32 - 1) as f32) as i32;

    let abx = b[0] - a[0];
    let aby = b[1] - a[1];
    let len_sq = abx * abx + aby * aby;

    for py in min_y..=max_y {
        let fy = py as f32 + 0.5;
        for px in min_x..=max_x {
            let fx = px as f32 + 0.5;
            let t = if len_sq <= 1e-6 {
                0.0
            } else {
                (((fx - a[0]) * abx + (fy - a[1]) * aby) / len_sq).clamp(0.0, 1.0)
            };
            let proj_x = a[0] + t * abx;
            let proj_y = a[1] + t * aby;
            let dist = (fx - proj_x).hypot(fy - proj_y);
            if dist <= half + 0.75 {
                let cov = (half + 0.75 - dist).clamp(0.0, 1.0);
                let col = scale_alpha(color, cov);
                blend_pixel(img, px as u32, py as u32, col);
            }
        }
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss
)]
fn draw_filled_circle(img: &mut RgbaImage, cx: f32, cy: f32, radius: f32, color: [u8; 4]) {
    if color[3] == 0 {
        return;
    }
    let min_x = (cx - radius - 1.5).floor().max(0.0) as i32;
    let max_x = (cx + radius + 1.5)
        .ceil()
        .min((img.width() as i32 - 1) as f32) as i32;
    let min_y = (cy - radius - 1.5).floor().max(0.0) as i32;
    let max_y = (cy + radius + 1.5)
        .ceil()
        .min((img.height() as i32 - 1) as f32) as i32;

    for py in min_y..=max_y {
        let dy = (py as f32 + 0.5) - cy;
        for px in min_x..=max_x {
            let dx = (px as f32 + 0.5) - cx;
            let dist = dx.hypot(dy);
            if dist <= radius + 0.75 {
                let cov = (radius + 0.75 - dist).clamp(0.0, 1.0);
                blend_pixel(img, px as u32, py as u32, scale_alpha(color, cov));
            }
        }
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss
)]
fn draw_circle_outline(
    img: &mut RgbaImage,
    cx: f32,
    cy: f32,
    radius: f32,
    width: f32,
    color: [u8; 4],
) {
    if color[3] == 0 {
        return;
    }
    let half = (width * 0.5).max(0.5);
    let outer = radius + half + 1.0;
    let min_x = (cx - outer).floor().max(0.0) as i32;
    let max_x = (cx + outer).ceil().min((img.width() as i32 - 1) as f32) as i32;
    let min_y = (cy - outer).floor().max(0.0) as i32;
    let max_y = (cy + outer).ceil().min((img.height() as i32 - 1) as f32) as i32;

    for py in min_y..=max_y {
        let dy = (py as f32 + 0.5) - cy;
        for px in min_x..=max_x {
            let dx = (px as f32 + 0.5) - cx;
            let diff = (dx.hypot(dy) - radius).abs();
            if diff <= half + 0.75 {
                let cov = (half + 0.75 - diff).clamp(0.0, 1.0);
                blend_pixel(img, px as u32, py as u32, scale_alpha(color, cov));
            }
        }
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss
)]
fn fill_triangle(
    img: &mut RgbaImage,
    p0: (f32, f32),
    p1: (f32, f32),
    p2: (f32, f32),
    color: [u8; 4],
) {
    let min_x = p0.0.min(p1.0).min(p2.0).floor().max(0.0) as i32;
    let max_x =
        p0.0.max(p1.0)
            .max(p2.0)
            .ceil()
            .min((img.width() as i32 - 1) as f32) as i32;
    let min_y = p0.1.min(p1.1).min(p2.1).floor().max(0.0) as i32;
    let max_y =
        p0.1.max(p1.1)
            .max(p2.1)
            .ceil()
            .min((img.height() as i32 - 1) as f32) as i32;

    let area = edge_fn(p0, p1, p2);
    if area.abs() <= 1e-6 {
        return;
    }
    let sign = area.signum();

    for py in min_y..=max_y {
        let fy = py as f32 + 0.5;
        for px in min_x..=max_x {
            let pt = (px as f32 + 0.5, fy);
            if edge_fn(p0, p1, pt) * sign >= 0.0
                && edge_fn(p1, p2, pt) * sign >= 0.0
                && edge_fn(p2, p0, pt) * sign >= 0.0
            {
                blend_pixel(img, px as u32, py as u32, color);
            }
        }
    }
}

fn edge_fn(a: (f32, f32), b: (f32, f32), c: (f32, f32)) -> f32 {
    (c.0 - a.0) * (b.1 - a.1) - (c.1 - a.1) * (b.0 - a.0)
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn blend_pixel(img: &mut RgbaImage, x: u32, y: u32, src: [u8; 4]) {
    if src[3] == 0 {
        return;
    }
    if src[3] == 255 {
        img.put_pixel(x, y, Rgba(src));
        return;
    }
    let alpha = f32::from(src[3]) / 255.0;
    let inv = 1.0 - alpha;
    let dst = img.get_pixel(x, y).0;
    let out = [
        (f32::from(src[0]) * alpha + f32::from(dst[0]) * inv).round() as u8,
        (f32::from(src[1]) * alpha + f32::from(dst[1]) * inv).round() as u8,
        (f32::from(src[2]) * alpha + f32::from(dst[2]) * inv).round() as u8,
        255,
    ];
    img.put_pixel(x, y, Rgba(out));
}
