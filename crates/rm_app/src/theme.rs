//! Tema visual do `RustMaps`, inspirado no `GeoLibre` (paleta "zinc" do shadcn/ui).
//!
//! Os estilos escuro e claro são registrados no `egui::Context` de uma vez;
//! trocar de tema é apenas mudar a preferência ativa.

use egui::{
    Color32, CornerRadius, CursorIcon, FontFamily, FontId, Margin, Stroke, TextStyle, Theme, vec2,
};
use serde::{Deserialize, Serialize};

/// Modo de cor da interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

impl ThemeMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Dark => "Escuro",
            Self::Light => "Claro",
        }
    }

    pub const fn toggled(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        }
    }

    const fn egui_theme(self) -> Theme {
        match self {
            Self::Dark => Theme::Dark,
            Self::Light => Theme::Light,
        }
    }
}

/// Cor de destaque (mesmas opções do `GeoLibre`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Accent {
    #[default]
    Blue,
    Violet,
    Emerald,
    Rose,
    Amber,
}

impl Accent {
    pub const ALL: [Self; 5] = [
        Self::Blue,
        Self::Violet,
        Self::Emerald,
        Self::Rose,
        Self::Amber,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Blue => "Azul",
            Self::Violet => "Violeta",
            Self::Emerald => "Esmeralda",
            Self::Rose => "Rosa",
            Self::Amber => "Âmbar",
        }
    }

    /// Tons Tailwind: 500 no tema escuro, 600 no claro (melhor contraste).
    pub const fn color(self, mode: ThemeMode) -> Color32 {
        match (self, mode) {
            (Self::Blue, ThemeMode::Dark) => Color32::from_rgb(0x3b, 0x82, 0xf6),
            (Self::Blue, ThemeMode::Light) => Color32::from_rgb(0x25, 0x63, 0xeb),
            (Self::Violet, ThemeMode::Dark) => Color32::from_rgb(0x8b, 0x5c, 0xf6),
            (Self::Violet, ThemeMode::Light) => Color32::from_rgb(0x7c, 0x3a, 0xed),
            (Self::Emerald, ThemeMode::Dark) => Color32::from_rgb(0x10, 0xb9, 0x81),
            (Self::Emerald, ThemeMode::Light) => Color32::from_rgb(0x05, 0x96, 0x69),
            (Self::Rose, ThemeMode::Dark) => Color32::from_rgb(0xf4, 0x3f, 0x5e),
            (Self::Rose, ThemeMode::Light) => Color32::from_rgb(0xe1, 0x1d, 0x48),
            (Self::Amber, ThemeMode::Dark) => Color32::from_rgb(0xf5, 0x9e, 0x0b),
            (Self::Amber, ThemeMode::Light) => Color32::from_rgb(0xd9, 0x77, 0x06),
        }
    }
}

/// Cores semânticas usadas pela interface e pelo mapa.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub panel: Color32,
    pub faint: Color32,
    pub input_bg: Color32,
    pub border: Color32,
    pub border_strong: Color32,
    pub hover: Color32,
    pub active: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub map_bg: Color32,
    pub map_outside: Color32,
    pub map_grid: Color32,
    pub map_grid_major: Color32,
    pub map_overlay_bg: Color32,
}

impl Palette {
    pub const fn new(mode: ThemeMode, accent: Accent) -> Self {
        let accent = accent.color(mode);
        match mode {
            ThemeMode::Dark => Self {
                panel: Color32::from_rgb(0x18, 0x18, 0x1b), // zinc-900
                faint: Color32::from_rgb(0x1f, 0x1f, 0x23),
                input_bg: Color32::from_rgb(0x09, 0x09, 0x0b), // zinc-950
                border: Color32::from_rgb(0x27, 0x27, 0x2a),   // zinc-800
                border_strong: Color32::from_rgb(0x3f, 0x3f, 0x46), // zinc-700
                hover: Color32::from_rgb(0x27, 0x27, 0x2a),
                active: Color32::from_rgb(0x3f, 0x3f, 0x46),
                text: Color32::from_rgb(0xfa, 0xfa, 0xfa), // zinc-50
                muted: Color32::from_rgb(0xa1, 0xa1, 0xaa), // zinc-400
                accent,
                map_bg: Color32::from_rgb(0x0b, 0x12, 0x20),
                map_outside: Color32::from_rgb(0x06, 0x09, 0x10),
                map_grid: Color32::from_rgba_premultiplied(0x2a, 0x34, 0x46, 0xff),
                map_grid_major: Color32::from_rgb(0x47, 0x55, 0x69),
                map_overlay_bg: Color32::from_rgba_premultiplied(0x16, 0x16, 0x19, 0xe6),
            },
            ThemeMode::Light => Self {
                panel: Color32::from_rgb(0xff, 0xff, 0xff),
                faint: Color32::from_rgb(0xf4, 0xf4, 0xf5), // zinc-100
                input_bg: Color32::from_rgb(0xff, 0xff, 0xff),
                border: Color32::from_rgb(0xe4, 0xe4, 0xe7), // zinc-200
                border_strong: Color32::from_rgb(0xd4, 0xd4, 0xd8), // zinc-300
                hover: Color32::from_rgb(0xf4, 0xf4, 0xf5),
                active: Color32::from_rgb(0xe4, 0xe4, 0xe7),
                text: Color32::from_rgb(0x09, 0x09, 0x0b), // zinc-950
                muted: Color32::from_rgb(0x71, 0x71, 0x7a), // zinc-500
                accent,
                map_bg: Color32::from_rgb(0xdb, 0xe7, 0xf3),
                map_outside: Color32::from_rgb(0xc7, 0xd4, 0xe2),
                map_grid: Color32::from_rgb(0xb6, 0xc6, 0xd8),
                map_grid_major: Color32::from_rgb(0x7f, 0x93, 0xab),
                map_overlay_bg: Color32::from_rgba_premultiplied(0xf2, 0xf2, 0xf2, 0xf2),
            },
        }
    }
}

/// Registra fontes (texto padrão + ícones Phosphor). Chamar uma vez na inicialização.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    ctx.set_fonts(fonts);
}

/// Registra os estilos escuro e claro com a cor de destaque e ativa o modo escolhido.
pub fn apply(ctx: &egui::Context, mode: ThemeMode, accent: Accent) {
    for m in [ThemeMode::Dark, ThemeMode::Light] {
        let palette = Palette::new(m, accent);
        ctx.style_mut_of(m.egui_theme(), |style| configure_style(style, m, &palette));
    }
    ctx.set_theme(mode.egui_theme());
}

fn configure_style(style: &mut egui::Style, mode: ThemeMode, p: &Palette) {
    // Tipografia
    style.text_styles = [
        (
            TextStyle::Heading,
            FontId::new(17.0, FontFamily::Proportional),
        ),
        (TextStyle::Body, FontId::new(13.5, FontFamily::Proportional)),
        (
            TextStyle::Button,
            FontId::new(13.5, FontFamily::Proportional),
        ),
        (
            TextStyle::Small,
            FontId::new(11.0, FontFamily::Proportional),
        ),
        (
            TextStyle::Monospace,
            FontId::new(12.5, FontFamily::Monospace),
        ),
    ]
    .into();

    // Espaçamentos
    let s = &mut style.spacing;
    s.item_spacing = vec2(8.0, 6.0);
    s.button_padding = vec2(8.0, 4.0);
    s.interact_size.y = 24.0;
    s.indent = 16.0;
    s.menu_margin = Margin::same(6);
    s.window_margin = Margin::same(12);

    // Cores
    let v = &mut style.visuals;
    *v = match mode {
        ThemeMode::Dark => egui::Visuals::dark(),
        ThemeMode::Light => egui::Visuals::light(),
    };
    v.panel_fill = p.panel;
    v.window_fill = p.panel;
    v.faint_bg_color = p.faint;
    v.extreme_bg_color = p.input_bg;
    v.window_stroke = Stroke::new(1.0, p.border);
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = CornerRadius::same(8);
    v.hyperlink_color = p.accent;
    v.weak_text_color = Some(p.muted);
    v.selection.bg_fill = p.accent.gamma_multiply(0.30);
    v.selection.stroke = Stroke::new(1.0, p.text);
    v.interact_cursor = Some(CursorIcon::PointingHand);
    v.collapsing_header_frame = false;
    v.indent_has_left_vline = true;

    let radius = CornerRadius::same(6);
    let w = &mut v.widgets;

    w.noninteractive.bg_fill = p.panel;
    w.noninteractive.weak_bg_fill = p.panel;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    w.noninteractive.corner_radius = radius;

    w.inactive.bg_fill = p.faint;
    w.inactive.weak_bg_fill = p.faint;
    w.inactive.bg_stroke = Stroke::new(1.0, p.border);
    w.inactive.fg_stroke = Stroke::new(1.0, p.text);
    w.inactive.corner_radius = radius;

    w.hovered.bg_fill = p.hover;
    w.hovered.weak_bg_fill = p.hover;
    w.hovered.bg_stroke = Stroke::new(1.0, p.border_strong);
    w.hovered.fg_stroke = Stroke::new(1.0, p.text);
    w.hovered.corner_radius = radius;
    w.hovered.expansion = 0.0;

    w.active.bg_fill = p.active;
    w.active.weak_bg_fill = p.active;
    w.active.bg_stroke = Stroke::new(1.0, p.accent);
    w.active.fg_stroke = Stroke::new(1.0, p.text);
    w.active.corner_radius = radius;
    w.active.expansion = 0.0;

    w.open = w.hovered;
}
