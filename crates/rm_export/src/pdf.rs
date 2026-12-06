//! Escritor nativo de PDF 1.4 híbrido (imagem JPEG + vetores e texto `WinAnsi` PT-BR).

use crate::ExportError;
use crate::layout::{CartographicLayout, LegendEntry, MapExportOptions, RectPx, ThemePalette};
use image::codecs::jpeg::JpegEncoder;
use image::{ExtendedColorType, RgbaImage};
use rm_core::GeometryKind;
use rm_render::Camera2D;
use std::io::Write as _;

const PT_PER_PX: f64 = 72.0 / 96.0;
const PDF_JPEG_QUALITY: u8 = 92;

/// Gera um documento PDF 1.4 híbrido contendo o mapa em JPEG (`/DCTDecode`) e todos os
/// elementos cartográficos (molduras, legenda, barra de escala, seta de norte e textos PT-BR)
/// em operadores vetoriais e texto `/WinAnsiEncoding`.
pub fn render_hybrid_pdf(
    map_rgba: &RgbaImage,
    camera: &Camera2D,
    opts: &MapExportOptions,
) -> Result<Vec<u8>, ExportError> {
    if map_rgba.width() == 0 || map_rgba.height() == 0 {
        return Err(ExportError::InvalidDimensions {
            width: map_rgba.width(),
            height: map_rgba.height(),
        });
    }

    let layout = CartographicLayout::compute(map_rgba, camera, opts);
    let palette = ThemePalette::for_dark(opts.dark_theme);
    let jpeg_bytes = encode_map_jpeg(map_rgba, palette.canvas_bg)?;
    let content_stream = build_content_stream(&layout, opts, &palette);

    Ok(assemble_pdf_document(
        f64::from(layout.width) * PT_PER_PX,
        f64::from(layout.height) * PT_PER_PX,
        map_rgba.width(),
        map_rgba.height(),
        &jpeg_bytes,
        &content_stream,
    ))
}

fn encode_map_jpeg(map_rgba: &RgbaImage, bg: [u8; 4]) -> Result<Vec<u8>, ExportError> {
    let mut rgb =
        Vec::with_capacity((map_rgba.width() as usize) * (map_rgba.height() as usize) * 3);
    for px in map_rgba.pixels() {
        let [r, g, b, a] = px.0;
        if a == 255 {
            rgb.extend_from_slice(&[r, g, b]);
        } else {
            let alpha = f32::from(a) / 255.0;
            let inv = 1.0 - alpha;
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            {
                rgb.push((f32::from(r) * alpha + f32::from(bg[0]) * inv).round() as u8);
                rgb.push((f32::from(g) * alpha + f32::from(bg[1]) * inv).round() as u8);
                rgb.push((f32::from(b) * alpha + f32::from(bg[2]) * inv).round() as u8);
            }
        }
    }

    let mut jpeg = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut jpeg, PDF_JPEG_QUALITY);
    encoder.encode(
        &rgb,
        map_rgba.width(),
        map_rgba.height(),
        ExtendedColorType::Rgb8,
    )?;
    Ok(jpeg)
}

fn build_content_stream(
    layout: &CartographicLayout,
    opts: &MapExportOptions,
    palette: &ThemePalette,
) -> Vec<u8> {
    let page_w = f64::from(layout.width) * PT_PER_PX;
    let page_h = f64::from(layout.height) * PT_PER_PX;
    let mut pdf = PdfStream::new(page_h);

    // Fundo da página.
    pdf.set_fill_rgba(palette.canvas_bg, palette.canvas_bg);
    pdf.fill_rect_pt(0.0, 0.0, page_w, page_h);

    if layout.has_header {
        emit_header(&mut pdf, layout, opts, palette);
    }

    // Imagem do mapa embutida dentro da moldura.
    emit_map_image(&mut pdf, layout.map_rect, palette);

    if opts.include_scale_bar {
        emit_scale_bar(&mut pdf, layout, palette);
    }
    if opts.include_north_arrow {
        emit_north_arrow(&mut pdf, layout, palette);
    }
    if let Some(legend_rect) = layout.legend_rect {
        emit_legend_panel(&mut pdf, legend_rect, &opts.legend_entries, palette);
    }
    if layout.has_footer {
        emit_footer(&mut pdf, layout, palette);
    }

    pdf.buf
}

fn emit_header(
    pdf: &mut PdfStream,
    layout: &CartographicLayout,
    opts: &MapExportOptions,
    palette: &ThemePalette,
) {
    let x = f64::from(layout.pad) * PT_PER_PX;
    let mut y = f64::from(layout.header_y);
    if !opts.title.trim().is_empty() {
        pdf.set_fill_rgba(palette.text_primary, palette.canvas_bg);
        pdf.draw_text_px(true, 20.0, x, y, opts.title.trim());
        y += 26.0;
    }
    if !opts.subtitle.trim().is_empty() {
        pdf.set_fill_rgba(palette.text_secondary, palette.canvas_bg);
        pdf.draw_text_px(false, 13.0, x, y, opts.subtitle.trim());
    }
}

fn emit_map_image(pdf: &mut PdfStream, rect: RectPx, palette: &ThemePalette) {
    let (rx, ry, rw, rh) = pdf.rect_px_to_pt(rect);
    let _ = writeln!(
        pdf.buf,
        "q {rw:.2} 0 0 {rh:.2} {rx:.2} {ry:.2} cm /Im0 Do Q"
    );
    pdf.set_stroke_rgba(palette.border, palette.canvas_bg);
    pdf.stroke_rect_pt(rx, ry, rw, rh, 1.2);
}

fn emit_scale_bar(pdf: &mut PdfStream, layout: &CartographicLayout, palette: &ThemePalette) {
    let bar_w_px = f64::from(layout.scale_bar_px.max(40.0));
    let lbl_w_px = estimate_text_width_px(&layout.scale_label, 12.0);
    let badge_width = bar_w_px.max(lbl_w_px) + 20.0;
    let badge_height = 36.0;
    let origin_x = f64::from(layout.map_rect.x + 12);
    let origin_y =
        f64::from(layout.map_rect.y) + f64::from(layout.map_rect.h) - badge_height - 12.0;

    let bx = origin_x * PT_PER_PX;
    let by = pdf.page_h - (origin_y + badge_height) * PT_PER_PX;
    let bw = badge_width * PT_PER_PX;
    let bh = badge_height * PT_PER_PX;

    pdf.set_fill_rgba(palette.badge_bg, palette.canvas_bg);
    pdf.fill_rect_pt(bx, by, bw, bh);
    pdf.set_stroke_rgba(palette.border, palette.canvas_bg);
    pdf.stroke_rect_pt(bx, by, bw, bh, 0.75);

    pdf.set_fill_rgba(palette.text_primary, palette.badge_bg);
    let text_x = (origin_x + (badge_width - lbl_w_px) * 0.5) * PT_PER_PX;
    pdf.draw_text_px(true, 11.5, text_x, origin_y + 5.0, &layout.scale_label);

    let bar_x = (origin_x + (badge_width - bar_w_px) * 0.5) * PT_PER_PX;
    let bar_y = pdf.page_h - (origin_y + 28.0) * PT_PER_PX;
    let bar_w = bar_w_px * PT_PER_PX;
    let bar_h = 6.0 * PT_PER_PX;
    let seg_w = bar_w / 4.0;
    for idx in 0..4 {
        let color = if idx % 2 == 0 {
            palette.text_primary
        } else {
            palette.panel_bg
        };
        pdf.set_fill_rgba(color, palette.badge_bg);
        pdf.fill_rect_pt(bar_x + f64::from(idx) * seg_w, bar_y, seg_w, bar_h);
    }
    pdf.set_stroke_rgba(palette.text_primary, palette.badge_bg);
    pdf.stroke_rect_pt(bar_x, bar_y, bar_w, bar_h, 0.75);
}

fn emit_north_arrow(pdf: &mut PdfStream, layout: &CartographicLayout, palette: &ThemePalette) {
    let radius_px = 22.0;
    let center_x = f64::from(layout.map_rect.x + layout.map_rect.w) - 36.0;
    let center_y = f64::from(layout.map_rect.y) + 36.0;
    let cx = center_x * PT_PER_PX;
    let cy = pdf.page_h - center_y * PT_PER_PX;
    let r_pt = radius_px * PT_PER_PX;

    pdf.set_fill_rgba(palette.badge_bg, palette.canvas_bg);
    pdf.circle_pt(cx, cy, r_pt, true, false);
    pdf.set_stroke_rgba(palette.border, palette.canvas_bg);
    pdf.circle_pt(cx, cy, r_pt, false, true);

    let (sin_b, cos_b) = layout.bearing_rad.sin_cos();
    let rot_pt = |lx_px: f64, ly_px: f64| -> (f64, f64) {
        let sx = center_x + lx_px * cos_b - ly_px * sin_b;
        let sy = center_y + lx_px * sin_b + ly_px * cos_b;
        (sx * PT_PER_PX, pdf.page_h - sy * PT_PER_PX)
    };

    let tip = rot_pt(0.0, -14.0);
    let left = rot_pt(-6.5, 9.0);
    let notch = rot_pt(0.0, 4.0);
    let right = rot_pt(6.5, 9.0);

    pdf.set_fill_rgba(palette.accent, palette.badge_bg);
    pdf.fill_polygon_pt(&[tip, notch, right]);
    pdf.set_fill_rgba(palette.text_primary, palette.badge_bg);
    pdf.fill_polygon_pt(&[tip, left, notch]);

    pdf.set_fill_rgba(palette.text_primary, palette.canvas_bg);
    let n_w = estimate_text_width_px("N", 11.0);
    pdf.draw_text_px(
        true,
        11.0,
        (center_x - n_w * 0.5) * PT_PER_PX,
        center_y + radius_px + 3.0,
        "N",
    );
}

fn emit_legend_panel(
    pdf: &mut PdfStream,
    rect: RectPx,
    entries: &[LegendEntry],
    palette: &ThemePalette,
) {
    let (rx, ry, rw, rh) = pdf.rect_px_to_pt(rect);
    pdf.set_fill_rgba(palette.panel_bg, palette.canvas_bg);
    pdf.fill_rect_pt(rx, ry, rw, rh);
    pdf.set_stroke_rgba(palette.border, palette.canvas_bg);
    pdf.stroke_rect_pt(rx, ry, rw, rh, 0.85);

    let pad_x = f64::from(rect.x + 10) * PT_PER_PX;
    let mut cur_y_px = f64::from(rect.y + 10);
    pdf.set_fill_rgba(palette.text_primary, palette.panel_bg);
    pdf.draw_text_px(true, 13.5, pad_x, cur_y_px, "Legenda");
    cur_y_px += 22.0;

    let div_y = pdf.page_h - cur_y_px * PT_PER_PX;
    pdf.set_stroke_rgba(palette.border, palette.panel_bg);
    pdf.draw_line_pt(
        pad_x,
        div_y,
        f64::from(rect.x + rect.w.saturating_sub(10)) * PT_PER_PX,
        div_y,
        0.75,
    );
    cur_y_px += 8.0;

    let max_y_px = f64::from(rect.y + rect.h) - 18.0;
    for entry in entries {
        if cur_y_px > max_y_px {
            break;
        }
        if entry.is_group_header {
            pdf.set_fill_rgba(palette.text_primary, palette.panel_bg);
            pdf.draw_text_px(true, 11.5, pad_x, cur_y_px + 2.0, &entry.label);
        } else {
            emit_legend_swatch(pdf, f64::from(rect.x + 12), cur_y_px + 1.0, entry, palette);
            pdf.set_fill_rgba(palette.text_secondary, palette.panel_bg);
            pdf.draw_text_px(
                false,
                11.0,
                f64::from(rect.x + 36) * PT_PER_PX,
                cur_y_px + 2.0,
                &entry.label,
            );
        }
        cur_y_px += 20.0;
    }
}

fn emit_legend_swatch(
    pdf: &mut PdfStream,
    swatch_x: f64,
    swatch_y: f64,
    entry: &LegendEntry,
    palette: &ThemePalette,
) {
    match entry.kind {
        GeometryKind::Point => {
            let cx = (swatch_x + 8.0) * PT_PER_PX;
            let cy = pdf.page_h - (swatch_y + 7.0) * PT_PER_PX;
            let rad = 5.0 * PT_PER_PX;
            pdf.set_fill_rgba(entry.point.0, palette.panel_bg);
            pdf.circle_pt(cx, cy, rad, true, false);
            pdf.set_stroke_rgba(entry.stroke.0, palette.panel_bg);
            pdf.circle_pt(cx, cy, rad, false, true);
        }
        GeometryKind::Line => {
            let y_pt = pdf.page_h - (swatch_y + 7.0) * PT_PER_PX;
            pdf.set_stroke_rgba(entry.stroke.0, palette.panel_bg);
            pdf.draw_line_pt(
                (swatch_x + 1.0) * PT_PER_PX,
                y_pt,
                (swatch_x + 15.0) * PT_PER_PX,
                y_pt,
                2.0,
            );
        }
        GeometryKind::Polygon | GeometryKind::Mixed => {
            let rx = (swatch_x + 1.0) * PT_PER_PX;
            let ry = pdf.page_h - (swatch_y + 12.0) * PT_PER_PX;
            let rw = 15.0 * PT_PER_PX;
            let rh = 11.0 * PT_PER_PX;
            pdf.set_fill_rgba(entry.fill.0, palette.panel_bg);
            pdf.fill_rect_pt(rx, ry, rw, rh);
            pdf.set_stroke_rgba(entry.stroke.0, palette.panel_bg);
            pdf.stroke_rect_pt(rx, ry, rw, rh, 0.8);
        }
    }
}

fn emit_footer(pdf: &mut PdfStream, layout: &CartographicLayout, palette: &ThemePalette) {
    let left_x = f64::from(layout.pad) * PT_PER_PX;
    let y_px = f64::from(layout.footer_y);

    if !layout.coords_line.is_empty() {
        pdf.set_fill_rgba(palette.text_primary, palette.canvas_bg);
        pdf.draw_text_px(false, 11.0, left_x, y_px, &layout.coords_line);
        pdf.set_fill_rgba(palette.text_secondary, palette.canvas_bg);
        pdf.draw_text_px(false, 10.0, left_x, y_px + 15.0, &layout.bounds_line);
    }

    if !layout.attribution_line.is_empty() {
        let attr_w = estimate_text_width_px(&layout.attribution_line, 11.0);
        let right_x = (f64::from(layout.width.saturating_sub(layout.pad)) - attr_w) * PT_PER_PX;
        pdf.set_fill_rgba(palette.text_secondary, palette.canvas_bg);
        pdf.draw_text_px(
            false,
            11.0,
            right_x.max(left_x),
            y_px + 6.0,
            &layout.attribution_line,
        );
    }
}

fn estimate_text_width_px(text: &str, font_px: f32) -> f64 {
    f64::from(crate::font::measure_text(text, font_px).0) * 0.85
}

struct PdfStream {
    buf: Vec<u8>,
    page_h: f64,
}

impl PdfStream {
    fn new(page_h: f64) -> Self {
        Self {
            buf: Vec::with_capacity(4096),
            page_h,
        }
    }

    fn rect_px_to_pt(&self, rect: RectPx) -> (f64, f64, f64, f64) {
        let rx = f64::from(rect.x) * PT_PER_PX;
        let ry = self.page_h - f64::from(rect.y + rect.h) * PT_PER_PX;
        let rw = f64::from(rect.w) * PT_PER_PX;
        let rh = f64::from(rect.h) * PT_PER_PX;
        (rx, ry, rw, rh)
    }

    fn set_fill_rgba(&mut self, rgba: [u8; 4], bg: [u8; 4]) {
        let (r, g, b) = blend_rgb_f64(rgba, bg);
        let _ = writeln!(self.buf, "{r:.3} {g:.3} {b:.3} rg");
    }

    fn set_stroke_rgba(&mut self, rgba: [u8; 4], bg: [u8; 4]) {
        let (r, g, b) = blend_rgb_f64(rgba, bg);
        let _ = writeln!(self.buf, "{r:.3} {g:.3} {b:.3} RG");
    }

    fn fill_rect_pt(&mut self, x: f64, y: f64, w: f64, h: f64) {
        let _ = writeln!(self.buf, "{x:.2} {y:.2} {w:.2} {h:.2} re f");
    }

    fn stroke_rect_pt(&mut self, x: f64, y: f64, w: f64, h: f64, line_w: f64) {
        let _ = writeln!(self.buf, "{line_w:.2} w {x:.2} {y:.2} {w:.2} {h:.2} re S");
    }

    fn draw_line_pt(&mut self, x0: f64, y0: f64, x1: f64, y1: f64, line_w: f64) {
        let _ = writeln!(
            self.buf,
            "{line_w:.2} w {x0:.2} {y0:.2} m {x1:.2} {y1:.2} l S"
        );
    }

    fn fill_polygon_pt(&mut self, pts: &[(f64, f64)]) {
        let Some((first, rest)) = pts.split_first() else {
            return;
        };
        let _ = write!(self.buf, "{:.2} {:.2} m ", first.0, first.1);
        for pt in rest {
            let _ = write!(self.buf, "{:.2} {:.2} l ", pt.0, pt.1);
        }
        let _ = writeln!(self.buf, "h f");
    }

    fn circle_pt(&mut self, cx: f64, cy: f64, r: f64, fill: bool, stroke: bool) {
        let k = 0.552_284_75 * r;
        let _ = writeln!(self.buf, "{:.2} {:.2} m", cx + r, cy);
        let _ = writeln!(
            self.buf,
            "{:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c",
            cx + r,
            cy + k,
            cx + k,
            cy + r,
            cx,
            cy + r
        );
        let _ = writeln!(
            self.buf,
            "{:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c",
            cx - k,
            cy + r,
            cx - r,
            cy + k,
            cx - r,
            cy
        );
        let _ = writeln!(
            self.buf,
            "{:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c",
            cx - r,
            cy - k,
            cx - k,
            cy - r,
            cx,
            cy - r
        );
        let _ = writeln!(
            self.buf,
            "{:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c",
            cx + k,
            cy - r,
            cx + r,
            cy - k,
            cx + r,
            cy
        );
        match (fill, stroke) {
            (true, true) => {
                let _ = writeln!(self.buf, "B");
            }
            (true, false) => {
                let _ = writeln!(self.buf, "f");
            }
            (false, true) => {
                let _ = writeln!(self.buf, "0.90 w S");
            }
            (false, false) => {}
        }
    }

    fn draw_text_px(&mut self, bold: bool, font_px: f64, x_pt: f64, y_top_px: f64, text: &str) {
        let font_tag = if bold { "/F2" } else { "/F1" };
        let pt_size = font_px * PT_PER_PX;
        let y_baseline = self.page_h - (y_top_px + font_px * 0.85) * PT_PER_PX;
        let _ = write!(
            self.buf,
            "BT {font_tag} {pt_size:.2} Tf {x_pt:.2} {y_baseline:.2} Td ("
        );
        push_winansi_escaped(&mut self.buf, text);
        let _ = writeln!(self.buf, ") Tj ET");
    }
}

fn blend_rgb_f64(rgba: [u8; 4], bg: [u8; 4]) -> (f64, f64, f64) {
    let a = f64::from(rgba[3]) / 255.0;
    let inv = 1.0 - a;
    let r = (f64::from(rgba[0]) * a + f64::from(bg[0]) * inv) / 255.0;
    let g = (f64::from(rgba[1]) * a + f64::from(bg[1]) * inv) / 255.0;
    let b = (f64::from(rgba[2]) * a + f64::from(bg[2]) * inv) / 255.0;
    (r, g, b)
}

/// Converte texto UTF-8 para bytes `WinAnsi` (CP1252) escapando parênteses e barra invertida do PDF.
#[must_use]
pub fn utf8_to_winansi(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    push_winansi_escaped(&mut out, text);
    out
}

fn push_winansi_escaped(out: &mut Vec<u8>, text: &str) {
    for ch in text.chars() {
        let byte = char_to_cp1252(ch);
        match byte {
            b'(' | b')' | b'\\' => {
                out.push(b'\\');
                out.push(byte);
            }
            _ => out.push(byte),
        }
    }
}

fn char_to_cp1252(ch: char) -> u8 {
    match ch {
        '\u{0020}'..='\u{007E}' | '\u{00A0}'..='\u{00FF}' => ch as u8,
        '•' => 0x95,
        '–' => 0x96,
        '—' => 0x97,
        '€' => 0x80,
        '…' => 0x85,
        '‘' => 0x91,
        '’' => 0x92,
        '“' => 0x93,
        '”' => 0x94,
        '™' => 0x99,
        _ => b'?',
    }
}

fn assemble_pdf_document(
    page_width: f64,
    page_height: f64,
    img_w: u32,
    img_h: u32,
    jpeg_bytes: &[u8],
    content_stream: &[u8],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(jpeg_bytes.len() + content_stream.len() + 1024);
    out.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");

    let mut offsets = [0usize; 8];

    // 1: Catalog
    offsets[1] = out.len();
    out.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");

    // 2: Pages
    offsets[2] = out.len();
    out.extend_from_slice(b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n");

    // 3: Page
    offsets[3] = out.len();
    let _ = writeln!(
        out,
        "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {page_width:.2} {page_height:.2}] \
         /Resources << /Font << /F1 4 0 R /F2 5 0 R >> /XObject << /Im0 6 0 R >> >> \
         /Contents 7 0 R >>\nendobj"
    );

    // 4: Helvetica
    offsets[4] = out.len();
    out.extend_from_slice(
        b"4 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica \
          /Encoding /WinAnsiEncoding >>\nendobj\n",
    );

    // 5: Helvetica-Bold
    offsets[5] = out.len();
    out.extend_from_slice(
        b"5 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold \
          /Encoding /WinAnsiEncoding >>\nendobj\n",
    );

    // 6: Image XObject (/DCTDecode)
    offsets[6] = out.len();
    let _ = writeln!(
        out,
        "6 0 obj\n<< /Type /XObject /Subtype /Image /Width {img_w} /Height {img_h} \
         /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>\nstream",
        jpeg_bytes.len()
    );
    out.extend_from_slice(jpeg_bytes);
    out.extend_from_slice(b"\nendstream\nendobj\n");

    // 7: Content stream
    offsets[7] = out.len();
    let _ = writeln!(
        out,
        "7 0 obj\n<< /Length {} >>\nstream",
        content_stream.len()
    );
    out.extend_from_slice(content_stream);
    out.extend_from_slice(b"\nendstream\nendobj\n");

    // Tabela xref com entradas exatas de 10 dígitos (20 bytes por linha).
    let xref_offset = out.len();
    let _ = writeln!(out, "xref\n0 {}", offsets.len());
    out.extend_from_slice(b"0000000000 65535 f \n");
    for &offset in &offsets[1..] {
        let _ = writeln!(out, "{offset:010} 00000 n ");
    }

    let _ = writeln!(
        out,
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF",
        offsets.len()
    );

    out
}
