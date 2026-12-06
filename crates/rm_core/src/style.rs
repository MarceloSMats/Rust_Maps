//! Estilos de renderização para camadas e feições vetoriais.

use serde::{Deserialize, Serialize};

/// Cor RGBA (8 bits por canal, espaço sRGB).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ColorRgba(pub [u8; 4]);

impl ColorRgba {
    pub const TRANSPARENT: Self = Self([0, 0, 0, 0]);
    pub const WHITE: Self = Self([255, 255, 255, 255]);

    #[must_use]
    pub const fn from_rgb(r: u8, g: u8, b: u8) -> Self {
        Self([r, g, b, 255])
    }

    #[must_use]
    pub const fn from_rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self([r, g, b, a])
    }

    #[must_use]
    pub const fn with_alpha(self, alpha: u8) -> Self {
        Self([self.0[0], self.0[1], self.0[2], alpha])
    }

    /// Converte para `[r, g, b, a]` normalizado em `[0.0, 1.0]`.
    #[must_use]
    pub fn to_normalized_f32(self) -> [f32; 4] {
        [
            f32::from(self.0[0]) / 255.0,
            f32::from(self.0[1]) / 255.0,
            f32::from(self.0[2]) / 255.0,
            f32::from(self.0[3]) / 255.0,
        ]
    }
}

/// Estilo visual aplicado a pontos, linhas e polígonos de uma camada.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LayerStyle {
    pub stroke_color: ColorRgba,
    pub stroke_width_px: f32,
    pub fill_color: ColorRgba,
    pub point_color: ColorRgba,
    pub point_radius_px: f32,
    pub point_stroke_color: ColorRgba,
}

impl Default for LayerStyle {
    fn default() -> Self {
        Self::preset_for_index(0)
    }
}

impl LayerStyle {
    /// Gera uma paleta contrastante para novas camadas criadas em sequência.
    #[must_use]
    pub const fn preset_for_index(index: usize) -> Self {
        const PALETTE: [(ColorRgba, ColorRgba); 6] = [
            (
                ColorRgba::from_rgb(59, 130, 246),
                ColorRgba::from_rgba(59, 130, 246, 90),
            ), // Azul
            (
                ColorRgba::from_rgb(16, 185, 129),
                ColorRgba::from_rgba(16, 185, 129, 90),
            ), // Esmeralda
            (
                ColorRgba::from_rgb(245, 158, 11),
                ColorRgba::from_rgba(245, 158, 11, 90),
            ), // Âmbar
            (
                ColorRgba::from_rgb(244, 63, 94),
                ColorRgba::from_rgba(244, 63, 94, 90),
            ), // Rosa
            (
                ColorRgba::from_rgb(139, 92, 246),
                ColorRgba::from_rgba(139, 92, 246, 90),
            ), // Violeta
            (
                ColorRgba::from_rgb(6, 182, 212),
                ColorRgba::from_rgba(6, 182, 212, 90),
            ), // Ciano
        ];
        let (stroke, fill) = PALETTE[index % PALETTE.len()];
        Self {
            stroke_color: stroke,
            stroke_width_px: 2.2,
            fill_color: fill,
            point_color: stroke,
            point_radius_px: 6.0,
            point_stroke_color: ColorRgba::WHITE,
        }
    }
}
