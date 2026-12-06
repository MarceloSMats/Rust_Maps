//! Renderizador de texto bitmap puro-Rust sobre `RgbaImage` com suporte a ASCII e Latin-1 PT-BR.

use image::{Rgba, RgbaImage};

const GLYPH_COLS: usize = 5;
const GLYPH_ROWS: usize = 11;
const ADVANCE_COLS: f32 = 6.0;
const BASE_CAP_TO_CELL_H: f32 = 11.0;

#[derive(Debug, Clone, Copy)]
enum Diacritic {
    None,
    Acute,
    Grave,
    Circumflex,
    Tilde,
    Diaeresis,
    Cedilla,
}

/// Mede a largura e altura aproximadas em pixels de `text` no tamanho `font_px`.
#[must_use]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
pub fn measure_text(text: &str, font_px: f32) -> (u32, u32) {
    let scale = (font_px / 9.0).max(0.75);
    let chars = text.chars().count();
    let width = if chars == 0 {
        0
    } else {
        ((chars as f32 * ADVANCE_COLS - 1.0) * scale)
            .ceil()
            .max(1.0) as u32
    };
    let height = (BASE_CAP_TO_CELL_H * scale).ceil().max(1.0) as u32;
    (width, height)
}

/// Desenha `text` com canto superior esquerdo em `(x, y)` e cor `color` (alpha-blended).
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
pub fn draw_text(img: &mut RgbaImage, x: i32, y: i32, text: &str, font_px: f32, color: [u8; 4]) {
    if text.is_empty() || color[3] == 0 {
        return;
    }
    let scale = (font_px / 9.0).max(0.75);
    let cell_w = ((GLYPH_COLS as f32) * scale).ceil().max(1.0) as i32;
    let cell_h = (BASE_CAP_TO_CELL_H * scale).ceil().max(1.0) as i32;

    for (idx, ch) in text.chars().enumerate() {
        let gx = x + ((idx as f32) * ADVANCE_COLS * scale).round() as i32;
        let bitmap = rasterize_glyph(ch);
        draw_scaled_glyph(img, gx, y, cell_w, cell_h, scale, &bitmap, color);
    }
}

/// Desenha `text` centralizado horizontalmente em `center_x` com topo em `y`.
#[allow(clippy::cast_possible_wrap)]
pub fn draw_text_centered(
    img: &mut RgbaImage,
    center_x: i32,
    y: i32,
    text: &str,
    font_px: f32,
    color: [u8; 4],
) {
    let (w, _) = measure_text(text, font_px);
    draw_text(img, center_x - (w as i32) / 2, y, text, font_px, color);
}

/// Desenha `text` alinhado à direita em `right_x` com topo em `y`.
#[allow(clippy::cast_possible_wrap)]
pub fn draw_text_right(
    img: &mut RgbaImage,
    right_x: i32,
    y: i32,
    text: &str,
    font_px: f32,
    color: [u8; 4],
) {
    let (w, _) = measure_text(text, font_px);
    draw_text(img, right_x - (w as i32), y, text, font_px, color);
}

#[allow(
    clippy::too_many_arguments,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
fn draw_scaled_glyph(
    img: &mut RgbaImage,
    gx: i32,
    gy: i32,
    cell_w: i32,
    cell_h: i32,
    scale: f32,
    bitmap: &[u8; GLYPH_ROWS],
    color: [u8; 4],
) {
    let img_w = img.width().cast_signed();
    let img_h = img.height().cast_signed();

    for dy in 0..cell_h {
        let py = gy + dy;
        if py < 0 || py >= img_h {
            continue;
        }
        let src_y = ((dy as f32) + 0.5) / scale;
        let row = (src_y.floor() as isize)
            .clamp(0, GLYPH_ROWS.cast_signed() - 1)
            .cast_unsigned();

        for dx in 0..cell_w {
            let px = gx + dx;
            if px < 0 || px >= img_w {
                continue;
            }
            let src_x = ((dx as f32) + 0.5) / scale;
            let col = (src_x.floor() as isize)
                .clamp(0, GLYPH_COLS.cast_signed() - 1)
                .cast_unsigned();

            let bit = (bitmap[row] >> (4 - col)) & 1;
            if bit == 1 {
                blend_pixel(img, px as u32, py as u32, color);
            }
        }
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn blend_pixel(img: &mut RgbaImage, x: u32, y: u32, src: [u8; 4]) {
    let a = f32::from(src[3]) / 255.0;
    if a >= 0.999 {
        img.put_pixel(x, y, Rgba(src));
        return;
    }
    let dst = img.get_pixel(x, y).0;
    let inv = 1.0 - a;
    let out = [
        (f32::from(src[0]) * a + f32::from(dst[0]) * inv).round() as u8,
        (f32::from(src[1]) * a + f32::from(dst[1]) * inv).round() as u8,
        (f32::from(src[2]) * a + f32::from(dst[2]) * inv).round() as u8,
        255,
    ];
    img.put_pixel(x, y, Rgba(out));
}

fn rasterize_glyph(ch: char) -> [u8; GLYPH_ROWS] {
    if let Some(special) = special_glyph(ch) {
        return special;
    }

    let (base, diacritic, uppercase_accent) = decompose_latin1(ch);
    let mut grid = [0u8; GLYPH_ROWS];

    if let Some(descender) = descender_5x7(base) {
        for (i, &bits) in descender.iter().enumerate() {
            grid[4 + i] = bits;
        }
    } else {
        let raw = ascii_5x7(base);
        for (i, &bits) in raw.iter().enumerate() {
            grid[2 + i] = bits;
        }
    }

    apply_diacritic(&mut grid, diacritic, uppercase_accent);
    grid
}

fn apply_diacritic(grid: &mut [u8; GLYPH_ROWS], diacritic: Diacritic, uppercase_accent: bool) {
    let top = if uppercase_accent { 0 } else { 2 };
    match diacritic {
        Diacritic::None => {}
        Diacritic::Acute => {
            grid[top] |= 0b00010;
            grid[top + 1] |= 0b00100;
        }
        Diacritic::Grave => {
            grid[top] |= 0b01000;
            grid[top + 1] |= 0b00100;
        }
        Diacritic::Circumflex => {
            grid[top] |= 0b00100;
            grid[top + 1] |= 0b01010;
        }
        Diacritic::Tilde => {
            grid[top] |= 0b01101;
            grid[top + 1] |= 0b10110;
        }
        Diacritic::Diaeresis => {
            grid[top + 1] |= 0b01010;
        }
        Diacritic::Cedilla => {
            grid[9] |= 0b00100;
            grid[10] |= 0b01100;
        }
    }
}

fn decompose_latin1(ch: char) -> (char, Diacritic, bool) {
    match ch {
        'á' => ('a', Diacritic::Acute, false),
        'à' => ('a', Diacritic::Grave, false),
        'â' => ('a', Diacritic::Circumflex, false),
        'ã' | 'å' => ('a', Diacritic::Tilde, false),
        'ä' => ('a', Diacritic::Diaeresis, false),
        'é' => ('e', Diacritic::Acute, false),
        'è' => ('e', Diacritic::Grave, false),
        'ê' => ('e', Diacritic::Circumflex, false),
        'ë' => ('e', Diacritic::Diaeresis, false),
        'í' => ('\x01', Diacritic::Acute, false),
        'ì' => ('\x01', Diacritic::Grave, false),
        'î' => ('\x01', Diacritic::Circumflex, false),
        'ï' => ('\x01', Diacritic::Diaeresis, false),
        'ó' => ('o', Diacritic::Acute, false),
        'ò' => ('o', Diacritic::Grave, false),
        'ô' => ('o', Diacritic::Circumflex, false),
        'õ' => ('o', Diacritic::Tilde, false),
        'ö' => ('o', Diacritic::Diaeresis, false),
        'ú' => ('u', Diacritic::Acute, false),
        'ù' => ('u', Diacritic::Grave, false),
        'û' => ('u', Diacritic::Circumflex, false),
        'ü' => ('u', Diacritic::Diaeresis, false),
        'ç' => ('c', Diacritic::Cedilla, false),
        'ñ' => ('n', Diacritic::Tilde, false),
        'Á' => ('A', Diacritic::Acute, true),
        'À' => ('A', Diacritic::Grave, true),
        'Â' => ('A', Diacritic::Circumflex, true),
        'Ã' | 'Å' => ('A', Diacritic::Tilde, true),
        'Ä' => ('A', Diacritic::Diaeresis, true),
        'É' => ('E', Diacritic::Acute, true),
        'È' => ('E', Diacritic::Grave, true),
        'Ê' => ('E', Diacritic::Circumflex, true),
        'Ë' => ('E', Diacritic::Diaeresis, true),
        'Í' => ('I', Diacritic::Acute, true),
        'Ì' => ('I', Diacritic::Grave, true),
        'Î' => ('I', Diacritic::Circumflex, true),
        'Ï' => ('I', Diacritic::Diaeresis, true),
        'Ó' => ('O', Diacritic::Acute, true),
        'Ò' => ('O', Diacritic::Grave, true),
        'Ô' => ('O', Diacritic::Circumflex, true),
        'Õ' => ('O', Diacritic::Tilde, true),
        'Ö' => ('O', Diacritic::Diaeresis, true),
        'Ú' => ('U', Diacritic::Acute, true),
        'Ù' => ('U', Diacritic::Grave, true),
        'Û' => ('U', Diacritic::Circumflex, true),
        'Ü' => ('U', Diacritic::Diaeresis, true),
        'Ç' => ('C', Diacritic::Cedilla, true),
        'Ñ' => ('N', Diacritic::Tilde, true),
        _ => (ch, Diacritic::None, false),
    }
}

fn special_glyph(ch: char) -> Option<[u8; GLYPH_ROWS]> {
    match ch {
        '°' => Some([0, 0, 0b01100, 0b10010, 0b10010, 0b01100, 0, 0, 0, 0, 0]),
        '²' => Some([
            0, 0, 0b01100, 0b10010, 0b00100, 0b01000, 0b11110, 0, 0, 0, 0,
        ]),
        '³' => Some([
            0, 0, 0b11100, 0b00010, 0b01100, 0b00010, 0b11100, 0, 0, 0, 0,
        ]),
        '•' => Some([0, 0, 0, 0, 0b00100, 0b01110, 0b00100, 0, 0, 0, 0]),
        '–' => Some([0, 0, 0, 0, 0, 0b01110, 0, 0, 0, 0, 0]),
        '—' => Some([0, 0, 0, 0, 0, 0b11111, 0, 0, 0, 0, 0]),
        'ª' => Some([
            0, 0, 0b01110, 0b00010, 0b01110, 0b10010, 0b01111, 0, 0, 0, 0,
        ]),
        'º' => Some([
            0, 0, 0b01110, 0b10010, 0b10010, 0b01110, 0b11111, 0, 0, 0, 0,
        ]),
        _ => None,
    }
}

fn descender_5x7(ch: char) -> Option<[u8; 7]> {
    match ch {
        'g' => Some([
            0b01111, 0b10001, 0b10001, 0b01111, 0b00001, 0b10001, 0b01110,
        ]),
        'j' => Some([
            0b00010, 0b00000, 0b00110, 0b00010, 0b00010, 0b10010, 0b01100,
        ]),
        'p' => Some([
            0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000,
        ]),
        'q' => Some([
            0b01111, 0b10001, 0b10001, 0b01111, 0b00001, 0b00001, 0b00001,
        ]),
        'y' => Some([
            0b10001, 0b10001, 0b10001, 0b01111, 0b00001, 0b10001, 0b01110,
        ]),
        _ => None,
    }
}

fn ascii_5x7(ch: char) -> [u8; 7] {
    if let Some(upper_or_digit) = upper_digit_5x7(ch) {
        return upper_or_digit;
    }
    if let Some(lower) = lower_5x7(ch) {
        return lower;
    }
    punct_5x7(ch)
}

fn upper_digit_5x7(ch: char) -> Option<[u8; 7]> {
    let rows = match ch {
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        '3' => [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        _ => return None,
    };
    Some(rows)
}

fn lower_5x7(ch: char) -> Option<[u8; 7]> {
    let rows = match ch {
        '\x01' => [0x00, 0x00, 0x0C, 0x04, 0x04, 0x04, 0x0E], // i sem pingo
        'a' => [0x00, 0x00, 0x0E, 0x01, 0x0F, 0x11, 0x0F],
        'b' => [0x10, 0x10, 0x1E, 0x11, 0x11, 0x11, 0x1E],
        'c' => [0x00, 0x00, 0x0E, 0x10, 0x10, 0x10, 0x0E],
        'd' => [0x01, 0x01, 0x0F, 0x11, 0x11, 0x11, 0x0F],
        'e' => [0x00, 0x00, 0x0E, 0x11, 0x1F, 0x10, 0x0E],
        'f' => [0x06, 0x08, 0x1E, 0x08, 0x08, 0x08, 0x08],
        'h' => [0x10, 0x10, 0x1E, 0x11, 0x11, 0x11, 0x11],
        'i' => [0x04, 0x00, 0x0C, 0x04, 0x04, 0x04, 0x0E],
        'k' => [0x10, 0x10, 0x12, 0x14, 0x18, 0x14, 0x12],
        'l' => [0x0C, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'm' => [0x00, 0x00, 0x1A, 0x15, 0x15, 0x11, 0x11],
        'n' => [0x00, 0x00, 0x1E, 0x11, 0x11, 0x11, 0x11],
        'o' => [0x00, 0x00, 0x0E, 0x11, 0x11, 0x11, 0x0E],
        'r' => [0x00, 0x00, 0x16, 0x18, 0x10, 0x10, 0x10],
        's' => [0x00, 0x00, 0x0F, 0x10, 0x0E, 0x01, 0x1E],
        't' => [0x08, 0x08, 0x1E, 0x08, 0x08, 0x09, 0x06],
        'u' => [0x00, 0x00, 0x11, 0x11, 0x11, 0x13, 0x0D],
        'v' => [0x00, 0x00, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'w' => [0x00, 0x00, 0x11, 0x11, 0x15, 0x15, 0x0A],
        'x' => [0x00, 0x00, 0x11, 0x0A, 0x04, 0x0A, 0x11],
        'z' => [0x00, 0x00, 0x1F, 0x02, 0x04, 0x08, 0x1F],
        _ => return None,
    };
    Some(rows)
}

fn punct_5x7(ch: char) -> [u8; 7] {
    match ch {
        ' ' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
        '!' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x04],
        '"' => [0x0A, 0x0A, 0x00, 0x00, 0x00, 0x00, 0x00],
        '#' => [0x0A, 0x1F, 0x0A, 0x0A, 0x1F, 0x0A, 0x00],
        '$' => [0x04, 0x0F, 0x14, 0x0E, 0x05, 0x1E, 0x04],
        '%' => [0x19, 0x1A, 0x02, 0x04, 0x0B, 0x13, 0x00],
        '&' => [0x0C, 0x12, 0x14, 0x08, 0x15, 0x12, 0x0D],
        '\'' => [0x04, 0x04, 0x08, 0x00, 0x00, 0x00, 0x00],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        '*' => [0x04, 0x15, 0x0E, 0x1F, 0x0E, 0x15, 0x04],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        ',' => [0x00, 0x00, 0x00, 0x00, 0x04, 0x04, 0x08],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        ':' => [0x00, 0x0C, 0x0C, 0x00, 0x0C, 0x0C, 0x00],
        ';' => [0x00, 0x04, 0x04, 0x00, 0x04, 0x04, 0x08],
        '<' => [0x02, 0x04, 0x08, 0x10, 0x08, 0x04, 0x02],
        '=' => [0x00, 0x00, 0x1F, 0x00, 0x1F, 0x00, 0x00],
        '>' => [0x08, 0x04, 0x02, 0x01, 0x02, 0x04, 0x08],
        '?' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x00, 0x04],
        '@' => [0x0E, 0x11, 0x17, 0x15, 0x17, 0x10, 0x0E],
        '[' => [0x0E, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0E],
        '\\' => [0x10, 0x08, 0x08, 0x04, 0x02, 0x02, 0x01],
        ']' => [0x0E, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0E],
        '^' => [0x04, 0x0A, 0x11, 0x00, 0x00, 0x00, 0x00],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
        '`' => [0x08, 0x04, 0x02, 0x00, 0x00, 0x00, 0x00],
        '{' => [0x02, 0x04, 0x04, 0x08, 0x04, 0x04, 0x02],
        '|' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        '}' => [0x08, 0x04, 0x04, 0x02, 0x04, 0x04, 0x08],
        '~' => [0x00, 0x0D, 0x16, 0x00, 0x00, 0x00, 0x00],
        _ => [0x1F, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1F],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fonte_desenha_ascii_e_acentos_ptbr() {
        let mut img = RgbaImage::from_pixel(320, 40, Rgba([255, 255, 255, 255]));
        let texto = "Região São Paulo: 23°45'00\" • 10 km² – m³ — ÇÁÉÍÓÚ";
        draw_text(&mut img, 4, 8, texto, 14.0, [10, 20, 30, 255]);

        let (w, h) = measure_text(texto, 14.0);
        assert!(w > 100 && h >= 14);

        let dark_pixels = img
            .pixels()
            .filter(|px| px[0] < 100 && px[1] < 100 && px[2] < 100)
            .count();
        assert!(dark_pixels > 150, "poucos pixels desenhados: {dark_pixels}");
    }
}
