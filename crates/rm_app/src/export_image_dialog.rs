//! Diálogo de exportação cartográfica do mapa para `PNG`, `JPEG` e `PDF` híbrido.

use crate::strings;
use egui::{
    Align, CornerRadius, DragValue, Frame, Grid, Layout, Margin, RichText, Slider, Stroke,
    TextEdit, Window, vec2,
};
use egui_phosphor::regular as icons;
use image::RgbaImage;
use rm_core::{LayerId, VectorLayer, WorkspaceState};
use rm_crs::CoordFormat;
use rm_export::{
    ExportImageFormat, MapExportOptions, build_legend_entries, export_map_to_file,
    render_cpu_fallback_map,
};
use rm_render::{
    Camera, Camera2D, FrameScene, LayerDrawSpec, TileRenderer, VectorRenderer, VectorScene,
    render_composite_offscreen,
};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

const MIN_DIM_PX: u32 = 320;
const MAX_DIM_PX: u32 = 4096;
const MIN_DIM_F32: f32 = 320.0;
const MAX_DIM_F32: f32 = 4096.0;

/// Presets de escala de saída em relação ao viewport atual.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExportResolutionPreset {
    #[default]
    Scale1x,
    Scale2x,
    Scale4x,
    Custom,
}

impl ExportResolutionPreset {
    /// Lista ordenada de presets exibidos na interface.
    pub const ALL: [Self; 4] = [Self::Scale1x, Self::Scale2x, Self::Scale4x, Self::Custom];

    /// Rótulo em PT-BR.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Scale1x => strings::EXPORT_IMG_SCALE_1X,
            Self::Scale2x => strings::EXPORT_IMG_SCALE_2X,
            Self::Scale4x => strings::EXPORT_IMG_SCALE_4X,
            Self::Custom => strings::EXPORT_IMG_SCALE_CUSTOM,
        }
    }

    const fn multiplier(self) -> Option<f32> {
        match self {
            Self::Scale1x => Some(1.0),
            Self::Scale2x => Some(2.0),
            Self::Scale4x => Some(4.0),
            Self::Custom => None,
        }
    }
}

/// Contexto da cena atual necessário para renderizar e exportar o mapa.
pub struct MapExportContext<'a> {
    pub camera: &'a Camera2D,
    pub workspace: &'a WorkspaceState,
    pub layers_snapshot: &'a HashMap<LayerId, Arc<VectorLayer>>,
    pub tile_layers: &'a [LayerDrawSpec],
    pub attributions: &'a [String],
    pub coord_format: CoordFormat,
    pub wgpu_render_state: Option<&'a eframe::egui_wgpu::RenderState>,
}

/// Estado do diálogo de exportação de imagem e `PDF`.
#[derive(Debug, Clone)]
#[allow(clippy::struct_excessive_bools)]
pub struct ExportImageDialog {
    pub open: bool,
    pub format: ExportImageFormat,
    pub jpeg_quality: u8,
    pub preset: ExportResolutionPreset,
    pub width_px: u32,
    pub height_px: u32,
    pub title: String,
    pub subtitle: String,
    pub include_legend: bool,
    pub include_scale_bar: bool,
    pub include_north_arrow: bool,
    pub include_coords: bool,
    pub include_attribution: bool,
    pub light_print_theme: bool,
    pub status_message: Option<(String, bool)>,
    last_viewport_px: [f32; 2],
}

impl Default for ExportImageDialog {
    fn default() -> Self {
        Self {
            open: false,
            format: ExportImageFormat::Png,
            jpeg_quality: 90,
            preset: ExportResolutionPreset::Scale1x,
            width_px: 1280,
            height_px: 800,
            title: strings::EXPORT_IMG_DEFAULT_TITLE.to_owned(),
            subtitle: String::new(),
            include_legend: true,
            include_scale_bar: true,
            include_north_arrow: true,
            include_coords: true,
            include_attribution: true,
            light_print_theme: true,
            status_message: None,
            last_viewport_px: [1280.0, 800.0],
        }
    }
}

impl ExportImageDialog {
    /// Abre o diálogo atualizando as dimensões base a partir do viewport atual.
    pub fn open_dialog(&mut self, viewport_px: [f32; 2]) {
        self.open = true;
        self.status_message = None;
        self.last_viewport_px = [
            viewport_px[0].max(MIN_DIM_F32),
            viewport_px[1].max(MIN_DIM_F32),
        ];
        self.apply_resolution_preset();
    }

    /// Renderiza o mapa offscreen (ou via fallback CPU) e exporta para `path`.
    #[allow(clippy::cast_precision_loss)]
    pub fn render_and_export_to_path(
        &mut self,
        path: &Path,
        ctx: &MapExportContext<'_>,
    ) -> Result<(), String> {
        if !(MIN_DIM_PX..=MAX_DIM_PX).contains(&self.width_px)
            || !(MIN_DIM_PX..=MAX_DIM_PX).contains(&self.height_px)
        {
            let msg = strings::EXPORT_IMG_ERR_DIMS.to_owned();
            self.status_message = Some((msg.clone(), true));
            return Err(msg);
        }

        let viewport_w = f64::from(ctx.camera.viewport_size_px()[0]).max(1.0);
        let mut export_cam = ctx.camera.clone();
        export_cam.set_viewport_size(self.width_px as f32, self.height_px as f32);
        let zoom_delta = (f64::from(self.width_px) / viewport_w).log2();
        export_cam.zoom =
            (export_cam.zoom + zoom_delta).clamp(rm_render::MIN_ZOOM, rm_render::MAX_ZOOM);

        let map_rgba = self.render_map_image(&export_cam, ctx);
        let opts = MapExportOptions {
            title: self.title.trim().to_owned(),
            subtitle: self.subtitle.trim().to_owned(),
            width_px: self.width_px,
            height_px: self.height_px,
            include_legend: self.include_legend,
            include_scale_bar: self.include_scale_bar,
            include_north_arrow: self.include_north_arrow,
            include_coords: self.include_coords,
            include_attribution: self.include_attribution,
            coord_format: ctx.coord_format,
            dark_theme: !self.light_print_theme,
            attributions: ctx.attributions.to_vec(),
            legend_entries: build_legend_entries(ctx.workspace),
        };

        let resolved_fmt = match self.format {
            ExportImageFormat::Png => ExportImageFormat::Png,
            ExportImageFormat::Jpeg { .. } => ExportImageFormat::Jpeg {
                quality: self.jpeg_quality.clamp(60, 100),
            },
            ExportImageFormat::Pdf => ExportImageFormat::Pdf,
        };

        match export_map_to_file(path, resolved_fmt, &map_rgba, &export_cam, &opts) {
            Ok(()) => {
                let msg = format!("{} '{}'.", strings::EXPORT_IMG_SUCCESS, path.display());
                self.status_message = Some((msg, false));
                Ok(())
            }
            Err(err) => {
                let msg = err.to_string();
                self.status_message = Some((msg.clone(), true));
                Err(msg)
            }
        }
    }

    /// Renderiza a janela modal/flutuante de exportação de imagem e `PDF`.
    pub fn show(&mut self, ctx: &egui::Context, export_ctx: &MapExportContext<'_>) {
        let mut open = self.open;
        if !open {
            return;
        }

        let mut close_clicked = false;
        Window::new(format!("{} {}", icons::IMAGE, strings::EXPORT_IMG_TITLE))
            .id(egui::Id::unique("rm_export_image_dialog_win"))
            .open(&mut open)
            .resizable(true)
            .collapsible(false)
            .default_width(480.0)
            .show(ctx, |ui| {
                self.draw_format_and_resolution(ui);
                ui.add_space(8.0);
                self.draw_layout_options(ui);

                if let Some((msg, is_error)) = &self.status_message {
                    ui.add_space(8.0);
                    let color = if *is_error {
                        ui.visuals().error_fg_color
                    } else {
                        ui.visuals().selection.stroke.color
                    };
                    ui.label(RichText::new(msg).small().color(color));
                }

                ui.add_space(10.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .button(format!(
                            "{} {}",
                            icons::FLOPPY_DISK,
                            strings::EXPORT_IMG_SAVE_BTN
                        ))
                        .clicked()
                    {
                        self.pick_and_export(export_ctx);
                    }
                    if ui.button(strings::CLOSE).clicked() {
                        close_clicked = true;
                    }
                });
            });

        self.open = open && !close_clicked;
    }

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn apply_resolution_preset(&mut self) {
        if let Some(mult) = self.preset.multiplier() {
            let next_w = (self.last_viewport_px[0] * mult)
                .round()
                .clamp(MIN_DIM_F32, MAX_DIM_F32) as u32;
            let next_h = (self.last_viewport_px[1] * mult)
                .round()
                .clamp(MIN_DIM_F32, MAX_DIM_F32) as u32;
            self.width_px = next_w;
            self.height_px = next_h;
        }
    }

    fn render_map_image(&self, export_cam: &Camera2D, ctx: &MapExportContext<'_>) -> RgbaImage {
        let (bg_u8, bg_f32) = if self.light_print_theme {
            ([240, 244, 248, 255], [0.941, 0.957, 0.973, 1.0])
        } else {
            ([15, 23, 42, 255], [0.059, 0.090, 0.165, 1.0])
        };

        if let Some(rs) = ctx.wgpu_render_state {
            let tile_scene = FrameScene {
                camera: export_cam.clone(),
                background_rgba: bg_f32,
                layers: ctx.tile_layers.to_vec(),
            };
            let vector_scene = VectorScene {
                camera: export_cam.clone(),
                visible_layers: ctx.workspace.ordered_visible_layers(),
                selected: vec![],
            };

            let mut renderer = rs.renderer.write();
            let tile_res = renderer.callback_resources.remove::<TileRenderer>();
            let vector_res = renderer.callback_resources.remove::<VectorRenderer>();
            let offscreen_pixels = match (tile_res, vector_res) {
                (Some(mut tile_renderer), Some(mut vector_renderer)) => {
                    let pixels = render_composite_offscreen(
                        &rs.device,
                        &rs.queue,
                        &mut tile_renderer,
                        &mut vector_renderer,
                        self.width_px,
                        self.height_px,
                        &tile_scene,
                        ctx.layers_snapshot,
                        &vector_scene,
                    );
                    renderer.callback_resources.insert(tile_renderer);
                    renderer.callback_resources.insert(vector_renderer);
                    Some(pixels)
                }
                (tile_opt, vec_opt) => {
                    if let Some(tile_r) = tile_opt {
                        renderer.callback_resources.insert(tile_r);
                    }
                    if let Some(vec_r) = vec_opt {
                        renderer.callback_resources.insert(vec_r);
                    }
                    None
                }
            };

            if let Some(pixels) = offscreen_pixels
                && let Some(img) = RgbaImage::from_raw(self.width_px, self.height_px, pixels)
            {
                return img;
            }
        }

        render_cpu_fallback_map(
            self.width_px,
            self.height_px,
            export_cam,
            ctx.workspace,
            bg_u8,
        )
    }

    fn draw_format_and_resolution(&mut self, ui: &mut egui::Ui) {
        Grid::new("export_img_fmt_grid")
            .num_columns(2)
            .spacing(vec2(12.0, 8.0))
            .show(ui, |ui| {
                ui.label(strings::EXPORT_IMG_FORMAT);
                ui.horizontal(|ui| {
                    let is_png = matches!(self.format, ExportImageFormat::Png);
                    if ui.radio(is_png, strings::EXPORT_IMG_FMT_PNG).clicked() {
                        self.format = ExportImageFormat::Png;
                    }
                    let is_jpg = matches!(self.format, ExportImageFormat::Jpeg { .. });
                    if ui.radio(is_jpg, strings::EXPORT_IMG_FMT_JPG).clicked() {
                        self.format = ExportImageFormat::Jpeg {
                            quality: self.jpeg_quality,
                        };
                    }
                    let is_pdf = matches!(self.format, ExportImageFormat::Pdf);
                    if ui.radio(is_pdf, strings::EXPORT_IMG_FMT_PDF).clicked() {
                        self.format = ExportImageFormat::Pdf;
                    }
                });
                ui.end_row();

                if matches!(self.format, ExportImageFormat::Jpeg { .. }) {
                    ui.label(strings::EXPORT_IMG_QUALITY);
                    if ui
                        .add(Slider::new(&mut self.jpeg_quality, 60..=100).suffix("%"))
                        .changed()
                    {
                        self.format = ExportImageFormat::Jpeg {
                            quality: self.jpeg_quality,
                        };
                    }
                    ui.end_row();
                }

                ui.label(strings::EXPORT_IMG_SCALE);
                ui.horizontal(|ui| {
                    for preset in ExportResolutionPreset::ALL {
                        if ui
                            .radio_value(&mut self.preset, preset, preset.label())
                            .clicked()
                        {
                            self.apply_resolution_preset();
                        }
                    }
                });
                ui.end_row();

                ui.label(strings::EXPORT_IMG_WIDTH);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            DragValue::new(&mut self.width_px)
                                .range(MIN_DIM_PX..=MAX_DIM_PX)
                                .speed(8.0)
                                .suffix(" px"),
                        )
                        .changed()
                    {
                        self.preset = ExportResolutionPreset::Custom;
                    }
                    ui.label(strings::EXPORT_IMG_HEIGHT);
                    if ui
                        .add(
                            DragValue::new(&mut self.height_px)
                                .range(MIN_DIM_PX..=MAX_DIM_PX)
                                .speed(8.0)
                                .suffix(" px"),
                        )
                        .changed()
                    {
                        self.preset = ExportResolutionPreset::Custom;
                    }
                });
                ui.end_row();
            });

        ui.add_space(4.0);
        Frame::new()
            .fill(ui.visuals().faint_bg_color)
            .stroke(Stroke::new(
                1.0,
                ui.visuals().widgets.noninteractive.bg_stroke.color,
            ))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(8, 5))
            .show(ui, |ui| {
                ui.label(
                    RichText::new(format!(
                        "{}: {} × {} px ({})",
                        strings::EXPORT_IMG_PREVIEW_DIMS,
                        self.width_px,
                        self.height_px,
                        self.format_extension().to_ascii_uppercase()
                    ))
                    .small()
                    .monospace(),
                );
            });
    }

    fn draw_layout_options(&mut self, ui: &mut egui::Ui) {
        Grid::new("export_img_title_grid")
            .num_columns(2)
            .spacing(vec2(12.0, 6.0))
            .show(ui, |ui| {
                ui.label(strings::EXPORT_IMG_MAP_TITLE);
                ui.add(TextEdit::singleline(&mut self.title).desired_width(300.0));
                ui.end_row();

                ui.label(strings::EXPORT_IMG_MAP_SUBTITLE);
                ui.add(TextEdit::singleline(&mut self.subtitle).desired_width(300.0));
                ui.end_row();
            });

        ui.add_space(6.0);
        ui.label(
            RichText::new(strings::EXPORT_IMG_LAYOUT_SECTION)
                .small()
                .strong(),
        );
        ui.columns(2, |cols| {
            cols[0].checkbox(&mut self.include_legend, strings::EXPORT_IMG_OPT_LEGEND);
            cols[0].checkbox(
                &mut self.include_scale_bar,
                strings::EXPORT_IMG_OPT_SCALE_BAR,
            );
            cols[0].checkbox(&mut self.include_north_arrow, strings::EXPORT_IMG_OPT_NORTH);
            cols[1].checkbox(&mut self.include_coords, strings::EXPORT_IMG_OPT_COORDS);
            cols[1].checkbox(
                &mut self.include_attribution,
                strings::EXPORT_IMG_OPT_ATTRIBUTION,
            );
            cols[1].checkbox(
                &mut self.light_print_theme,
                strings::EXPORT_IMG_OPT_LIGHT_PRINT,
            );
        });
    }

    fn format_extension(&self) -> &'static str {
        match self.format {
            ExportImageFormat::Png => "png",
            ExportImageFormat::Jpeg { .. } => "jpg",
            ExportImageFormat::Pdf => "pdf",
        }
    }

    fn pick_and_export(&mut self, export_ctx: &MapExportContext<'_>) {
        let ext = self.format_extension();
        let default_name = format!("mapa_rustmaps.{ext}");
        let filter_label = match self.format {
            ExportImageFormat::Png => "Imagem PNG (.png)",
            ExportImageFormat::Jpeg { .. } => "Imagem JPEG (.jpg)",
            ExportImageFormat::Pdf => "Documento PDF (.pdf)",
        };
        let Some(mut path) = rfd::FileDialog::new()
            .set_file_name(&default_name)
            .add_filter(filter_label, &[ext])
            .save_file()
        else {
            return;
        };
        if path.extension().is_none() {
            path.set_extension(ext);
        }
        let _ = self.render_and_export_to_path(&path, export_ctx);
    }
}
