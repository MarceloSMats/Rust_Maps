//! Quadro de estilo flutuante (Seção 8).
//!
//! Janela `egui::Window` ancorada à direita, arrastável e com botão de fechar,
//! que expõe edição de estilo da camada, simbologia temática e rótulos,
//! seguindo a seleção atual.

use crate::settings::AlqueireKind;
use crate::strings;
use crate::theme::Palette;
use egui::{Align, Align2, CornerRadius, Frame, Margin, RichText, Stroke, Vec2, Window};
use egui_phosphor::regular as icons;
use rm_core::ColorRgba;
use rm_core::{CommandHistory, FeatureId, LayerId, WorkspaceCommand, WorkspaceState};

/// Estado do quadro de estilo flutuante.
#[allow(dead_code)]
#[derive(Debug, Default)]
pub struct StylePanelState {
    /// Se `Some`, o quadro está aberto para esta camada.
    pub open_layer: Option<LayerId>,
    /// Se verdadeiro, o quadro mostra edição para as feições selecionadas
    /// em vez de toda a camada.
    pub editing_selection: bool,
}

#[allow(dead_code)]
impl StylePanelState {
    /// Abre o quadro para a camada `layer_id`.
    pub fn open_for_layer(&mut self, layer_id: LayerId) {
        self.open_layer = Some(layer_id);
        self.editing_selection = false;
    }

    /// Abre o quadro para as feições selecionadas da camada `layer_id`.
    pub fn open_for_selection(&mut self, layer_id: LayerId) {
        self.open_layer = Some(layer_id);
        self.editing_selection = true;
    }

    /// Fecha o quadro.
    pub fn close(&mut self) {
        self.open_layer = None;
        self.editing_selection = false;
    }

    /// Retorna `true` se o quadro está aberto.
    pub fn is_open(&self) -> bool {
        self.open_layer.is_some()
    }

    /// Retorna a camada alvo, se aberta.
    pub fn layer_id(&self) -> Option<LayerId> {
        self.open_layer
    }

    /// Retorna `true` se está editando a seleção (não a camada inteira).
    pub fn is_editing_selection(&self) -> bool {
        self.editing_selection
    }
}

/// Resultado da interação com o quadro de estilo.
#[derive(Debug, Default)]
pub struct StylePanelAction {
    pub request_close: bool,
}

/// Desenha o quadro de estilo flutuante.
///
/// Deve ser chamado a cada frame com `ctx`. Retorna `true` se o usuário
/// solicitou fechar o quadro.
#[allow(clippy::too_many_arguments)]
pub fn draw_style_panel(
    ctx: &egui::Context,
    palette: &Palette,
    state: &mut StylePanelState,
    workspace: &mut WorkspaceState,
    history: &mut CommandHistory,
    _alqueire: AlqueireKind,
    places_selected_features: &[(LayerId, FeatureId)],
) -> StylePanelAction {
    let mut action = StylePanelAction::default();

    let Some(layer_id) = state.layer_id() else {
        return action;
    };

    let Some(layer) = workspace.layers.get(&layer_id).cloned() else {
        state.close();
        return action;
    };

    let selected_count = places_selected_features
        .iter()
        .filter(|(lid, _)| *lid == layer_id)
        .count();
    let editing_selection = state.is_editing_selection() && selected_count > 0;

    let header_text = if editing_selection {
        format!(
            "{} {}",
            strings::STYLE_PANEL_HEADER_SELECTED,
            selected_count
        )
    } else {
        strings::STYLE_PANEL_HEADER_LAYER.to_owned()
    };

    let mut open = true;
    Window::new(format!("{} {}", icons::PALETTE, strings::STYLE_PANEL_TITLE))
        .open(&mut open)
        .resizable(true)
        .collapsible(false)
        .default_width(340.0)
        .anchor(Align2::RIGHT_CENTER, Vec2::new(14.0, 0.0))
        .show(ctx, |ui| {
            ui.set_max_width(340.0);

            // Cabeçalho com modo de edição e botão fechar.
            ui.horizontal(|ui| {
                ui.label(RichText::new(&header_text).small().strong());
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    if ui.button(strings::STYLE_PANEL_CLOSE).clicked() {
                        action.request_close = true;
                    }
                });
            });
            ui.separator();

            // Toggle: edição em seleção vs toda a camada.
            if layer.features.len() > 1 {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Aplicar a:").small());
                    if ui.selectable_label(editing_selection, "Seleção").clicked()
                        && selected_count > 0
                    {
                        state.editing_selection = true;
                    }
                    if ui.selectable_label(!editing_selection, "Camada").clicked() {
                        state.editing_selection = false;
                    }
                });
                ui.add_space(6.0);
            }

            // Estilo da camada (opacidade, traço, preenchimento, ponto).
            draw_layer_style_card(ui, palette, workspace, history, layer_id);

            ui.add_space(8.0);

            // Simbologia temática e rótulos (delega para symbology_ui).
            crate::symbology_ui::draw_layer_symbology_and_labels(
                ui, palette, workspace, history, layer_id,
            );

            // Se editando seleção, aplicar estilo apenas às selecionadas.
            if editing_selection {
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(4.0);
                draw_selection_style_apply(
                    ui,
                    palette,
                    workspace,
                    history,
                    layer_id,
                    places_selected_features,
                );
            }
        });

    if !open {
        state.close();
    }

    action
}

/// Desenha o card de estilo da camada (opacidade, cores, tamanho).
fn draw_layer_style_card(
    ui: &mut egui::Ui,
    palette: &Palette,
    workspace: &mut WorkspaceState,
    history: &mut CommandHistory,
    layer_id: LayerId,
) {
    let Some(layer) = workspace.layers.get(&layer_id).cloned() else {
        return;
    };

    Frame::new()
        .fill(palette.faint)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.label(RichText::new(strings::STYLE_PANEL_TITLE).small().strong());
            ui.add_space(4.0);

            let mut opacity = layer.opacity;
            let slider = ui.horizontal(|ui| {
                ui.label(RichText::new(strings::LAYERS_OPACITY).small());
                ui.add(egui::Slider::new(&mut opacity, 0.0..=1.0).show_value(false))
            });
            if slider.inner.changed()
                && let Some(l) = workspace.layers.get_mut(&layer_id)
            {
                l.opacity = opacity;
            }
            if slider.inner.drag_stopped() {
                history.execute(
                    WorkspaceCommand::SetLayerOpacity {
                        layer_id,
                        old_opacity: layer.opacity,
                        new_opacity: opacity,
                    },
                    workspace,
                );
            }

            ui.add_space(4.0);
            let mut new_style = layer.style;
            let mut style_changed = false;
            ui.horizontal(|ui| {
                ui.label(RichText::new(strings::PLACES_STROKE).small());
                style_changed |= edit_rgba_color(ui, &mut new_style.stroke_color);
                ui.label(RichText::new(strings::PLACES_FILL).small());
                style_changed |= edit_rgba_color(ui, &mut new_style.fill_color);
                ui.label(RichText::new(strings::PLACES_POINT).small());
                style_changed |= edit_rgba_color(ui, &mut new_style.point_color);
            });
            if style_changed {
                history.execute(
                    WorkspaceCommand::SetLayerStyle {
                        layer_id,
                        old_style: layer.style,
                        new_style,
                    },
                    workspace,
                );
            }
        });
}

/// Aplica o estilo da primeira feição selecionada a todas as selecionadas.
fn draw_selection_style_apply(
    ui: &mut egui::Ui,
    palette: &Palette,
    workspace: &mut WorkspaceState,
    history: &mut CommandHistory,
    layer_id: LayerId,
    places_selected_features: &[(LayerId, FeatureId)],
) {
    let selected_in_layer: Vec<FeatureId> = places_selected_features
        .iter()
        .filter(|(lid, _)| *lid == layer_id)
        .map(|(_, fid)| *fid)
        .collect();

    if selected_in_layer.is_empty() {
        return;
    }

    // Pega o estilo da primeira feição selecionada.
    let Some(first_fid) = selected_in_layer.first() else {
        return;
    };
    let style = workspace
        .layers
        .get(&layer_id)
        .and_then(|l| l.features.iter().find(|f| f.id == *first_fid))
        .and_then(|f| f.style_override);

    let Some(style) = style else {
        ui.label(
            RichText::new("Selecione uma feição com estilo próprio para aplicar.")
                .small()
                .color(palette.muted),
        );
        return;
    };

    ui.label(RichText::new("Estilo da seleção:").small().strong());
    ui.add_space(4.0);

    ui.horizontal(|ui| {
        ui.label(RichText::new(strings::PLACES_STROKE).small());
        show_color_swatch(ui, style.stroke_color);
        ui.label(RichText::new(strings::PLACES_FILL).small());
        show_color_swatch(ui, style.fill_color);
        ui.label(RichText::new(strings::PLACES_POINT).small());
        show_color_swatch(ui, style.point_color);
    });

    if ui
        .button("Aplicar estilo a todas as selecionadas")
        .clicked()
        && let Some(layer_mut) = workspace.layers.get_mut(&layer_id)
    {
        for fid in &selected_in_layer {
            if let Some(feat) = layer_mut.features.iter_mut().find(|f| f.id == *fid) {
                feat.style_override = Some(style);
            }
        }
        layer_mut.bump_revision();
        history.mark_dirty();
    }
}

/// Exibe uma amostra de cor somente-leitura.
fn show_color_swatch(ui: &mut egui::Ui, color: ColorRgba) {
    let mut arr = color_to_array(color);
    if ui.color_edit_button_rgba_unmultiplied(&mut arr).changed() {
        // somente leitura na pré-visualização rápida
    }
}

/// Converte `ColorRgba` para `[f32; 4]` normalizado.
fn color_to_array(color: ColorRgba) -> [f32; 4] {
    [
        f32::from(color.0[0]) / 255.0,
        f32::from(color.0[1]) / 255.0,
        f32::from(color.0[2]) / 255.0,
        f32::from(color.0[3]) / 255.0,
    ]
}

/// Converte `[f32; 4]` normalizado para `ColorRgba`.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn array_to_color(arr: [f32; 4]) -> ColorRgba {
    ColorRgba([
        (arr[0].clamp(0.0, 1.0) * 255.0) as u8,
        (arr[1].clamp(0.0, 1.0) * 255.0) as u8,
        (arr[2].clamp(0.0, 1.0) * 255.0) as u8,
        (arr[3].clamp(0.0, 1.0) * 255.0) as u8,
    ])
}

/// Editor de cor somente-leitura (exibe a cor sem permitir edição).
fn edit_rgba_color(ui: &mut egui::Ui, color: &mut ColorRgba) -> bool {
    let mut arr = color_to_array(*color);
    if ui.color_edit_button_rgba_unmultiplied(&mut arr).changed() {
        *color = array_to_color(arr);
        true
    } else {
        false
    }
}
