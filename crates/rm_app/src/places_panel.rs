//! Painel "Meus Lugares": árvore de pastas/camadas, arrastar/soltar, estilos e seleção.

use crate::settings::AlqueireKind;
use crate::strings;
use crate::theme::Palette;
use egui::{Color32, CornerRadius, Frame, Key, Margin, RichText, Stroke, TextEdit};
use egui_phosphor::regular as icons;
use rm_core::{
    ColorRgba, CommandHistory, Feature, FeatureId, FeatureLabelOverride, GeometryKind, LayerId,
    NodeId, TreeNodeKind, VectorLayer, WorkspaceCommand, WorkspaceState,
};
use rm_geom::{format_area_pt, format_distance_pt, geodesic_geometry_metrics};

/// Ação solicitada pelo painel de lugares para o viewport/app executar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlacesAction {
    None,
    ZoomToLayer(LayerId),
    OpenImportDialog,
    OpenAttributeTable(LayerId),
    ExportNode(NodeId),
    OpenBalloon {
        layer_id: LayerId,
        feature_id: FeatureId,
    },
    StartVertexEdit {
        layer_id: LayerId,
        feature_id: FeatureId,
    },
    OpenElevationProfile {
        layer_id: LayerId,
        feature_id: FeatureId,
    },
    OpenStylePanel {
        layer_id: LayerId,
    },
}

/// Estado de interação do painel "Meus Lugares".
#[derive(Debug, Default)]
pub struct PlacesPanelState {
    pub selected_node: Option<NodeId>,
    pub renaming_node: Option<NodeId>,
    pub rename_buffer: String,
    pub rename_focus_pending: bool,
    pub selected_features: Vec<(LayerId, FeatureId)>,
    pub pending_delete: Option<NodeId>,
    feat_prop_target: Option<(LayerId, FeatureId)>,
    feat_name_buf: String,
    feat_desc_buf: String,
    opacity_drag_start: Option<(LayerId, f32)>,
}

impl PlacesPanelState {
    /// Inicia a renomeação inline para `node_id` carregando seu nome atual no buffer.
    pub fn start_rename(&mut self, node_id: NodeId, workspace: &WorkspaceState) {
        if let Some(name) = workspace.node_name(node_id) {
            self.renaming_node = Some(node_id);
            name.clone_into(&mut self.rename_buffer);
            self.rename_focus_pending = true;
        }
    }
}

/// Renderiza toda a aba "Lugares".
#[allow(clippy::collapsible_if, clippy::too_many_lines)]
pub fn show_places_tab(
    ui: &mut egui::Ui,
    palette: &Palette,
    state: &mut PlacesPanelState,
    workspace: &mut WorkspaceState,
    history: &mut CommandHistory,
    alqueire: AlqueireKind,
) -> PlacesAction {
    let modal_was_open = state.pending_delete.is_some();
    let mut action = draw_top_actions(ui, state, workspace, history);

    // Atalho F2 para renomear o nó selecionado.
    if let Some(node_id) = state.selected_node
        && state.renaming_node.is_none()
        && state.pending_delete.is_none()
        && !ui.ctx().egui_wants_keyboard_input()
        && ui.input(|i| {
            !i.modifiers.command && !i.modifiers.ctrl && !i.modifiers.alt && i.key_pressed(Key::F2)
        })
    {
        state.start_rename(node_id, workspace);
    }

    // Atalho Delete para excluir o nó selecionado (apenas fora de campos de texto).
    if let Some(node_id) = state.selected_node
        && state.renaming_node.is_none()
        && state.pending_delete.is_none()
        && !ui.ctx().egui_wants_keyboard_input()
        && ui.input(|i| {
            !i.modifiers.command
                && !i.modifiers.ctrl
                && !i.modifiers.alt
                && i.key_pressed(Key::Delete)
        })
    {
        delete_node(node_id, state, workspace, history);
    }

    ui.add_space(6.0);

    let mut dnd = DragDropState::default();
    draw_root_drop_header(ui, palette, workspace, &mut dnd);

    ui.add_space(4.0);

    if workspace.root_children.is_empty() {
        Frame::new()
            .fill(palette.faint)
            .stroke(Stroke::new(1.0, palette.border))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.label(
                    RichText::new(strings::MY_PLACES_EMPTY)
                        .small()
                        .color(palette.muted),
                );
            });
    } else {
        let roots = workspace.root_children.clone();
        for node_id in roots {
            draw_tree_node(
                ui,
                palette,
                state,
                workspace,
                history,
                node_id,
                0,
                &mut dnd,
                &mut action,
            );
        }
    }

    draw_drag_preview(ui, palette, workspace, dnd.hint);
    if let Some(drop) = dnd.pending_drop {
        match drop {
            PendingDrop::ToRoot(dragged_id) => {
                try_move_node_to_slot(dragged_id, None, 0, workspace, history);
            }
            PendingDrop::OnNode {
                dragged_id,
                target_id,
                zone,
            } => {
                apply_node_drop(dragged_id, target_id, zone, state, workspace, history);
            }
        }
    }

    ui.add_space(8.0);
    draw_selected_node_controls(ui, palette, state, workspace, history, &mut action);

    if !state.selected_features.is_empty() {
        ui.add_space(8.0);
        draw_selected_feature_card(
            ui,
            palette,
            state,
            workspace,
            history,
            alqueire,
            state.selected_features[0].0,
            state.selected_features[0].1,
            &mut action,
        );
    }

    draw_delete_confirm_modal(ui.ctx(), state, workspace, history, modal_was_open);

    action
}

fn draw_top_actions(
    ui: &mut egui::Ui,
    state: &mut PlacesPanelState,
    workspace: &mut WorkspaceState,
    history: &mut CommandHistory,
) -> PlacesAction {
    let mut action = PlacesAction::None;
    let target_parent = target_folder_for_new_item(state.selected_node, workspace);
    let insert_idx = workspace.children_of(target_parent).len();

    ui.horizontal_wrapped(|ui| {
        if ui
            .button(format!(
                "{} {}",
                icons::FOLDER_SIMPLE_PLUS,
                strings::PLACES_ADD_FOLDER
            ))
            .clicked()
        {
            let node_id = NodeId::new();
            let name = strings::PLACES_DEFAULT_FOLDER.to_owned();
            if history.execute(
                WorkspaceCommand::CreateFolder {
                    node_id,
                    parent: target_parent,
                    index: insert_idx,
                    name,
                },
                workspace,
            ) {
                state.selected_node = Some(node_id);
                state.start_rename(node_id, workspace);
            }
        }

        if ui
            .button(format!(
                "{} {}",
                icons::PLUS_CIRCLE,
                strings::PLACES_ADD_LAYER
            ))
            .clicked()
        {
            let node_id = NodeId::new();
            let style = rm_core::LayerStyle::preset_for_index(workspace.layers.len());
            let layer = VectorLayer::new_empty(strings::PLACES_DEFAULT_LAYER, style);
            if history.execute(
                WorkspaceCommand::CreateLayer {
                    node_id,
                    parent: target_parent,
                    index: insert_idx,
                    layer,
                },
                workspace,
            ) {
                state.selected_node = Some(node_id);
                state.start_rename(node_id, workspace);
            }
        }

        if ui
            .button(format!(
                "{} {}",
                icons::MAP_TRIFOLD,
                strings::PLACES_ADD_SAMPLE
            ))
            .clicked()
        {
            let node_id = NodeId::new();
            let layer = WorkspaceState::create_sample_layer(
                strings::PLACES_SAMPLE_LAYER,
                workspace.layers.len(),
            );
            let layer_id = layer.id;
            if history.execute(
                WorkspaceCommand::CreateLayer {
                    node_id,
                    parent: target_parent,
                    index: insert_idx,
                    layer,
                },
                workspace,
            ) {
                state.selected_node = Some(node_id);
                action = PlacesAction::ZoomToLayer(layer_id);
            }
        }

        if ui
            .button(format!(
                "{} {}",
                icons::UPLOAD_SIMPLE,
                strings::PLACES_IMPORT
            ))
            .on_hover_text(strings::TOOL_IMPORT)
            .clicked()
        {
            action = PlacesAction::OpenImportDialog;
        }
    });

    action
}

struct NodeDisplayMeta {
    is_folder: bool,
    expanded: bool,
    children: Vec<NodeId>,
    layer_id: Option<LayerId>,
    label_text: String,
    feat_count: usize,
    geom_icon: &'static str,
}

fn node_display_meta(workspace: &WorkspaceState, node_id: NodeId) -> Option<NodeDisplayMeta> {
    let node = workspace.nodes.get(&node_id)?;
    match &node.kind {
        TreeNodeKind::Folder(folder) => Some(NodeDisplayMeta {
            is_folder: true,
            expanded: folder.expanded,
            children: folder.children.clone(),
            layer_id: None,
            label_text: folder.name.clone(),
            feat_count: 0,
            geom_icon: if folder.expanded {
                icons::FOLDER_OPEN
            } else {
                icons::FOLDER
            },
        }),
        TreeNodeKind::Layer(lid) => {
            let layer = workspace.layers.get(lid)?;
            let geom_icon = match layer.geometry_kind() {
                GeometryKind::Point => icons::MAP_PIN,
                GeometryKind::Line => icons::LINE_SEGMENTS,
                GeometryKind::Polygon | GeometryKind::Mixed => icons::POLYGON,
            };
            Some(NodeDisplayMeta {
                is_folder: false,
                expanded: false,
                children: Vec::new(),
                layer_id: Some(*lid),
                label_text: layer.name.clone(),
                feat_count: layer.features.len(),
                geom_icon,
            })
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DropZone {
    Before,
    Inside,
    After,
}

enum PendingDrop {
    ToRoot(NodeId),
    OnNode {
        dragged_id: NodeId,
        target_id: NodeId,
        zone: DropZone,
    },
}

#[derive(Default)]
struct DragDropState {
    pending_drop: Option<PendingDrop>,
    hint: Option<&'static str>,
}

fn classify_drop_zone(row_rect: egui::Rect, pointer_y: f32) -> DropZone {
    let height = row_rect.height().max(1.0);
    let rel = ((pointer_y - row_rect.top()) / height).clamp(0.0, 1.0);
    if rel < 0.25 {
        DropZone::Before
    } else if rel > 0.75 {
        DropZone::After
    } else {
        DropZone::Inside
    }
}

fn can_drop_on_node(workspace: &WorkspaceState, dragged_id: NodeId, target_id: NodeId) -> bool {
    dragged_id != target_id && !workspace.is_descendant(target_id, dragged_id)
}

fn paint_drop_indicator(
    painter: &egui::Painter,
    row_rect: egui::Rect,
    zone: DropZone,
    palette: &Palette,
) {
    match zone {
        DropZone::Before => {
            let y = row_rect.top();
            painter.line_segment(
                [
                    egui::pos2(row_rect.left(), y),
                    egui::pos2(row_rect.right(), y),
                ],
                Stroke::new(2.0, palette.accent),
            );
            painter.circle_filled(egui::pos2(row_rect.left() + 3.0, y), 3.0, palette.accent);
        }
        DropZone::After => {
            let y = row_rect.bottom();
            painter.line_segment(
                [
                    egui::pos2(row_rect.left(), y),
                    egui::pos2(row_rect.right(), y),
                ],
                Stroke::new(2.0, palette.accent),
            );
            painter.circle_filled(egui::pos2(row_rect.left() + 3.0, y), 3.0, palette.accent);
        }
        DropZone::Inside => {
            painter.rect(
                row_rect,
                CornerRadius::same(5),
                palette.accent.gamma_multiply(0.18),
                Stroke::new(1.5, palette.accent),
                egui::StrokeKind::Inside,
            );
        }
    }
}

fn draw_root_drop_header(
    ui: &mut egui::Ui,
    palette: &Palette,
    workspace: &WorkspaceState,
    dnd: &mut DragDropState,
) {
    let header_resp = Frame::new()
        .inner_margin(Margin::symmetric(4, 3))
        .corner_radius(CornerRadius::same(5))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("{} {}", icons::FOLDER_OPEN, strings::MY_PLACES))
                        .strong(),
                );
            });
        });

    let rect = header_resp.response.rect;
    if let Some(dragged_arc) = egui::DragAndDrop::payload::<NodeId>(ui.ctx())
        && let Some(pointer_pos) = ui.ctx().pointer_interact_pos()
        && rect.contains(pointer_pos)
    {
        let dragged_id = *dragged_arc;
        let already_first_root = workspace.root_children.first() == Some(&dragged_id);
        if !already_first_root {
            paint_drop_indicator(ui.painter(), rect, DropZone::Inside, palette);
            dnd.hint = Some(strings::PLACES_DROP_MOVE_TO_ROOT);
            if ui.input(|i| i.pointer.any_released()) && dnd.pending_drop.is_none() {
                dnd.pending_drop = Some(PendingDrop::ToRoot(dragged_id));
                let _ = egui::DragAndDrop::take_payload::<NodeId>(ui.ctx());
            }
        }
    }
}

fn draw_drag_preview(
    ui: &egui::Ui,
    palette: &Palette,
    workspace: &WorkspaceState,
    hint: Option<&'static str>,
) {
    let ctx = ui.ctx();
    let Some(dragged_arc) = egui::DragAndDrop::payload::<NodeId>(ctx) else {
        return;
    };
    let Some(pointer_pos) = ctx.pointer_interact_pos() else {
        return;
    };
    let Some(name) = workspace.node_name(*dragged_arc) else {
        return;
    };
    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
    egui::Area::new(ui.make_persistent_id("rm_places_drag_preview"))
        .order(egui::Order::Tooltip)
        .interactable(false)
        .fixed_pos(pointer_pos + egui::vec2(14.0, 14.0))
        .show(ctx, |ui| {
            Frame::new()
                .fill(palette.panel)
                .stroke(Stroke::new(1.0, palette.accent))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(8, 5))
                .show(ui, |ui| {
                    ui.label(RichText::new(name).small().strong());
                    if let Some(hint_text) = hint {
                        ui.label(RichText::new(hint_text).small().color(palette.accent));
                    }
                });
        });
}

#[allow(clippy::too_many_arguments)]
fn draw_tree_node(
    ui: &mut egui::Ui,
    palette: &Palette,
    state: &mut PlacesPanelState,
    workspace: &mut WorkspaceState,
    history: &mut CommandHistory,
    node_id: NodeId,
    depth: usize,
    dnd: &mut DragDropState,
    action: &mut PlacesAction,
) {
    let Some(meta) = node_display_meta(workspace, node_id) else {
        return;
    };
    let selected = state.selected_node == Some(node_id);

    let row_frame = if selected {
        Frame::new()
            .fill(palette.accent.gamma_multiply(0.16))
            .corner_radius(CornerRadius::same(5))
            .inner_margin(Margin::symmetric(4, 2))
    } else {
        Frame::new().inner_margin(Margin::symmetric(4, 2))
    };

    let frame_resp = row_frame.show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal(|ui| {
            draw_node_leading_controls(
                ui,
                palette,
                workspace,
                history,
                node_id,
                depth,
                meta.is_folder,
                meta.expanded,
            );
            draw_node_label_or_rename(
                ui,
                state,
                workspace,
                history,
                node_id,
                meta.is_folder,
                meta.geom_icon,
                &meta.label_text,
                meta.feat_count,
                meta.layer_id,
                selected,
                action,
            );
        });
    });

    let row_rect = frame_resp.response.rect;
    handle_node_drop_target(
        ui,
        palette,
        workspace,
        node_id,
        meta.is_folder,
        row_rect,
        dnd,
    );

    if meta.is_folder && meta.expanded {
        for child_id in meta.children {
            draw_tree_node(
                ui,
                palette,
                state,
                workspace,
                history,
                child_id,
                depth + 1,
                dnd,
                action,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_node_leading_controls(
    ui: &mut egui::Ui,
    palette: &Palette,
    workspace: &mut WorkspaceState,
    history: &mut CommandHistory,
    node_id: NodeId,
    depth: usize,
    is_folder: bool,
    expanded: bool,
) {
    #[allow(clippy::cast_precision_loss)]
    let indent = (depth as f32) * 14.0;
    if indent > 0.0 {
        ui.add_space(indent);
    }

    let handle_resp = ui.add(
        egui::Label::new(
            RichText::new(icons::DOTS_SIX_VERTICAL)
                .small()
                .color(palette.muted),
        )
        .sense(egui::Sense::drag()),
    );
    if handle_resp.drag_started() {
        egui::DragAndDrop::set_payload(ui.ctx(), node_id);
    }
    if handle_resp.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    }

    if is_folder {
        let caret = if expanded {
            icons::CARET_DOWN
        } else {
            icons::CARET_RIGHT
        };
        if ui.add(egui::Button::new(caret).frame(false)).clicked()
            && let Some(rm_core::TreeNode {
                kind: TreeNodeKind::Folder(f),
                ..
            }) = workspace.nodes.get_mut(&node_id)
        {
            f.expanded = !f.expanded;
            history.mark_dirty();
        }
    }

    let mut visible = workspace.node_visible(node_id);
    if ui.checkbox(&mut visible, "").changed() {
        let old_visible = !visible;
        history.execute(
            WorkspaceCommand::SetNodeVisible {
                node_id,
                old_visible,
                new_visible: visible,
            },
            workspace,
        );
    }
}

fn handle_node_drop_target(
    ui: &egui::Ui,
    palette: &Palette,
    workspace: &WorkspaceState,
    node_id: NodeId,
    is_folder: bool,
    row_rect: egui::Rect,
    dnd: &mut DragDropState,
) {
    let Some(dragged_arc) = egui::DragAndDrop::payload::<NodeId>(ui.ctx()) else {
        return;
    };
    let Some(pointer_pos) = ui.ctx().pointer_interact_pos() else {
        return;
    };
    if !row_rect.contains(pointer_pos) || !can_drop_on_node(workspace, *dragged_arc, node_id) {
        return;
    }
    let zone = classify_drop_zone(row_rect, pointer_pos.y);
    paint_drop_indicator(ui.painter(), row_rect, zone, palette);
    if zone == DropZone::Inside && !is_folder {
        dnd.hint = Some(strings::PLACES_DROP_CREATE_FOLDER);
    }
    if ui.input(|i| i.pointer.any_released()) && dnd.pending_drop.is_none() {
        dnd.pending_drop = Some(PendingDrop::OnNode {
            dragged_id: *dragged_arc,
            target_id: node_id,
            zone,
        });
        let _ = egui::DragAndDrop::take_payload::<NodeId>(ui.ctx());
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_node_label_or_rename(
    ui: &mut egui::Ui,
    state: &mut PlacesPanelState,
    workspace: &mut WorkspaceState,
    history: &mut CommandHistory,
    node_id: NodeId,
    is_folder: bool,
    geom_icon: &str,
    label_text: &str,
    feat_count: usize,
    layer_id: Option<LayerId>,
    selected: bool,
    action: &mut PlacesAction,
) {
    if state.renaming_node == Some(node_id) {
        let edit_id = ui.make_persistent_id(("rm_rename_edit", node_id));
        let mut output = TextEdit::singleline(&mut state.rename_buffer)
            .id(edit_id)
            .desired_width(140.0)
            .show(ui);
        let edit = output.response;
        if state.rename_focus_pending {
            edit.request_focus();
            output
                .state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::new(0),
                    egui::text::CCursor::new(state.rename_buffer.chars().count()),
                )));
            output.state.store(ui.ctx(), edit.id);
            state.rename_focus_pending = false;
            return;
        }
        let cancel = ui.input(|i| i.key_pressed(Key::Escape));
        let enter = ui.input(|i| i.key_pressed(Key::Enter));
        if cancel {
            state.renaming_node = None;
            state.rename_focus_pending = false;
        } else if enter || edit.lost_focus() {
            let new_name = state.rename_buffer.trim().to_owned();
            if !new_name.is_empty() && new_name != label_text {
                history.execute(
                    WorkspaceCommand::RenameNode {
                        node_id,
                        old_name: label_text.to_owned(),
                        new_name,
                    },
                    workspace,
                );
            }
            state.renaming_node = None;
            state.rename_focus_pending = false;
        }
    } else {
        let text = if is_folder {
            format!("{geom_icon} {label_text}")
        } else {
            format!("{geom_icon} {label_text} ({feat_count})")
        };
        let resp = ui.add(
            egui::Button::selectable(selected, RichText::new(text).small())
                .sense(egui::Sense::click_and_drag()),
        );
        if resp.drag_started() {
            egui::DragAndDrop::set_payload(ui.ctx(), node_id);
        }
        if resp.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        if resp.clicked() {
            state.selected_node = Some(node_id);
        }
        if resp.double_clicked() {
            if let Some(lid) = layer_id {
                *action = PlacesAction::ZoomToLayer(lid);
            } else if is_folder {
                // Duplo-clique em pasta inicia renomeação.
                state.start_rename(node_id, workspace);
            }
        }
        resp.context_menu(|ui| {
            draw_node_context_menu(ui, state, workspace, history, node_id, layer_id, action);
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_node_context_menu(
    ui: &mut egui::Ui,
    state: &mut PlacesPanelState,
    workspace: &mut WorkspaceState,
    history: &mut CommandHistory,
    node_id: NodeId,
    layer_id: Option<LayerId>,
    action: &mut PlacesAction,
) {
    if let Some(lid) = layer_id
        && ui.button(strings::PLACES_ZOOM_TO).clicked()
    {
        *action = PlacesAction::ZoomToLayer(lid);
        ui.close();
    }
    if let Some(lid) = layer_id
        && ui.button(strings::PLACES_OPEN_TABLE).clicked()
    {
        *action = PlacesAction::OpenAttributeTable(lid);
        ui.close();
    }
    if let Some(lid) = layer_id
        && ui.button(strings::STYLE_PANEL_OPEN_CONTEXT).clicked()
    {
        *action = PlacesAction::OpenStylePanel { layer_id: lid };
        ui.close();
    }
    if ui.button(strings::PLACES_RENAME).clicked() {
        state.start_rename(node_id, workspace);
        ui.close();
    }
    if ui.button(strings::PLACES_EXPORT).clicked() {
        *action = PlacesAction::ExportNode(node_id);
        ui.close();
    }
    if ui.button(strings::PLACES_MOVE_UP).clicked() {
        shift_node(node_id, -1, workspace, history);
        ui.close();
    }
    if ui.button(strings::PLACES_MOVE_DOWN).clicked() {
        shift_node(node_id, 1, workspace, history);
        ui.close();
    }
    ui.separator();
    if ui.button(strings::PLACES_DELETE).clicked() {
        delete_node(node_id, state, workspace, history);
        ui.close();
    }
}

fn draw_selected_node_controls(
    ui: &mut egui::Ui,
    palette: &Palette,
    state: &mut PlacesPanelState,
    workspace: &mut WorkspaceState,
    history: &mut CommandHistory,
    action: &mut PlacesAction,
) {
    let Some(node_id) = state.selected_node else {
        return;
    };
    let Some(node) = workspace.nodes.get(&node_id).cloned() else {
        state.selected_node = None;
        return;
    };

    ui.horizontal(|ui| {
        if ui
            .button(icons::PENCIL_SIMPLE)
            .on_hover_text(strings::PLACES_RENAME)
            .clicked()
        {
            state.start_rename(node_id, workspace);
        }
        if ui
            .button(icons::ARROW_UP)
            .on_hover_text(strings::PLACES_MOVE_UP)
            .clicked()
        {
            shift_node(node_id, -1, workspace, history);
        }
        if ui
            .button(icons::ARROW_DOWN)
            .on_hover_text(strings::PLACES_MOVE_DOWN)
            .clicked()
        {
            shift_node(node_id, 1, workspace, history);
        }
        if let TreeNodeKind::Layer(lid) = node.kind {
            if ui
                .button(icons::CROSSHAIR)
                .on_hover_text(strings::PLACES_ZOOM_TO)
                .clicked()
            {
                *action = PlacesAction::ZoomToLayer(lid);
            }
            if ui
                .button(icons::TABLE)
                .on_hover_text(strings::PLACES_OPEN_TABLE)
                .clicked()
            {
                *action = PlacesAction::OpenAttributeTable(lid);
            }
        }
        if ui
            .button(icons::EXPORT)
            .on_hover_text(strings::PLACES_EXPORT)
            .clicked()
        {
            *action = PlacesAction::ExportNode(node_id);
        }
        #[allow(clippy::collapsible_if)]
        if let TreeNodeKind::Layer(lid) = node.kind {
            if ui
                .button(icons::PALETTE)
                .on_hover_text(strings::STYLE_PANEL_OPEN_HEADER)
                .clicked()
            {
                *action = PlacesAction::OpenStylePanel { layer_id: lid };
            }
        }
        if ui
            .button(icons::TRASH)
            .on_hover_text(strings::PLACES_DELETE)
            .clicked()
        {
            delete_node(node_id, state, workspace, history);
        }
    });

    if let TreeNodeKind::Layer(layer_id) = node.kind
        && workspace.layers.contains_key(&layer_id)
    {
        ui.add_space(6.0);
        draw_layer_style_card(ui, palette, state, workspace, history, layer_id);
        crate::symbology_ui::draw_layer_symbology_and_labels(
            ui, palette, workspace, history, layer_id,
        );
    }
}

fn draw_layer_style_card(
    ui: &mut egui::Ui,
    palette: &Palette,
    state: &mut PlacesPanelState,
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
            ui.label(RichText::new(strings::PLACES_STYLE).small().strong());
            ui.add_space(4.0);

            let mut opacity = layer.opacity;
            let slider = ui.horizontal(|ui| {
                ui.label(RichText::new(strings::LAYERS_OPACITY).small());
                ui.add(egui::Slider::new(&mut opacity, 0.0..=1.0).show_value(false))
            });
            let resp = slider.inner;
            if resp.drag_started() {
                state.opacity_drag_start = Some((layer_id, layer.opacity));
            }
            if resp.changed()
                && let Some(l) = workspace.layers.get_mut(&layer_id)
            {
                l.opacity = opacity;
            }
            if resp.drag_stopped() {
                let old = state
                    .opacity_drag_start
                    .take()
                    .filter(|(id, _)| *id == layer_id)
                    .map_or(layer.opacity, |(_, v)| v);
                if (old - opacity).abs() > 1e-4 {
                    history.execute(
                        WorkspaceCommand::SetLayerOpacity {
                            layer_id,
                            old_opacity: old,
                            new_opacity: opacity,
                        },
                        workspace,
                    );
                }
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

#[allow(clippy::too_many_arguments)]
fn draw_selected_feature_card(
    ui: &mut egui::Ui,
    palette: &Palette,
    state: &mut PlacesPanelState,
    workspace: &mut WorkspaceState,
    history: &mut CommandHistory,
    alqueire: AlqueireKind,
    layer_id: LayerId,
    feature_id: FeatureId,
    action: &mut PlacesAction,
) {
    let selected_count = state.selected_features.len();
    let multi = selected_count > 1;

    if multi {
        draw_multi_selection_card(ui, palette, state, workspace, history, alqueire, action);
        return;
    }

    let Some(layer_name) = workspace.layers.get(&layer_id).map(|l| l.name.clone()) else {
        state
            .selected_features
            .retain(|&(lid, fid)| lid != layer_id || fid != feature_id);
        return;
    };
    let Some(layer_style) = workspace.layers.get(&layer_id).map(|l| l.style) else {
        return;
    };
    let Some(orig_feat) = workspace
        .layers
        .get(&layer_id)
        .and_then(|l| l.features.iter().find(|f| f.id == feature_id))
        .cloned()
    else {
        state
            .selected_features
            .retain(|&(lid, fid)| lid != layer_id || fid != feature_id);
        return;
    };

    if state.feat_prop_target != Some((layer_id, feature_id)) {
        state.feat_prop_target = Some((layer_id, feature_id));
        state.feat_name_buf.clone_from(&orig_feat.name);
        state.feat_desc_buf.clone_from(&orig_feat.description);
    }

    Frame::new()
        .fill(palette.faint)
        .stroke(Stroke::new(1.0, palette.accent.gamma_multiply(0.6)))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(strings::PLACES_SELECTED_FEATURE)
                        .small()
                        .strong(),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button(strings::PLACES_CLEAR_SELECTION).clicked() {
                        state.selected_features.clear();
                    }
                });
            });
            ui.label(
                RichText::new(format!("{}: {}", strings::PLACES_LAYER_LABEL, layer_name))
                    .small()
                    .color(palette.muted),
            );
            ui.add_space(4.0);

            draw_feature_text_editor(ui, state, workspace, history, layer_id, &orig_feat);
            draw_feature_metrics(ui, palette, &orig_feat, alqueire);
            draw_feature_style_editor(ui, workspace, history, layer_id, layer_style, &orig_feat);

            ui.add_space(4.0);
            draw_feature_action_buttons(
                ui, state, workspace, history, layer_id, feature_id, &orig_feat, action,
            );
        });
}

#[allow(clippy::too_many_lines, clippy::collapsible_if)]
fn draw_multi_selection_card(
    ui: &mut egui::Ui,
    palette: &Palette,
    state: &mut PlacesPanelState,
    workspace: &mut WorkspaceState,
    history: &mut CommandHistory,
    _alqueire: AlqueireKind,
    _action: &mut PlacesAction,
) {
    let count = state.selected_features.len();
    let mut layer_ids: Vec<LayerId> = Vec::new();
    for (lid, _) in &state.selected_features {
        if !layer_ids.contains(lid) {
            layer_ids.push(*lid);
        }
    }

    Frame::new()
        .fill(palette.faint)
        .stroke(Stroke::new(1.0, palette.accent.gamma_multiply(0.6)))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(strings::PLACES_SELECTED_FEATURE)
                        .small()
                        .strong(),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button(strings::PLACES_CLEAR_SELECTION).clicked() {
                        state.selected_features.clear();
                    }
                });
            });
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!("{}: {}", strings::FEAT_STYLE_SELECTED_COUNT, count))
                    .small()
                    .color(palette.muted),
            );
            ui.add_space(8.0);

            ui.label(RichText::new("Estilo em lote").small().strong());
            ui.add_space(4.0);

            let mut apply_to_selected = false;
            let mut apply_to_layer = false;
            ui.horizontal(|ui| {
                if ui.button(strings::FEAT_STYLE_SELECTED_STYLE).clicked() {
                    apply_to_selected = true;
                }
                if ui.button(strings::FEAT_STYLE_LAYER_STYLE).clicked() {
                    apply_to_layer = true;
                }
            });

            // Se houver apenas uma camada na seleção, permite editar o estilo dela diretamente.
            if layer_ids.len() == 1 {
                if let Some(lid) = layer_ids.first() {
                    if let Some(layer) = workspace.layers.get(lid) {
                        let style = layer.style;
                        if let Some(feat) = layer.features.first().cloned() {
                            draw_feature_style_editor(ui, workspace, history, *lid, style, &feat);
                        }
                    }
                }
            }

            if apply_to_selected {
                // Abre diálogo rápido de estilo para aplicar a todas as selecionadas.
                // Por enquanto, aplica o estilo da primeira feição selecionada às demais.
                if let Some((first_lid, first_fid)) = state.selected_features.first().copied() {
                    if let Some(layer) = workspace.layers.get(&first_lid) {
                        if let Some(feat) = layer.features.iter().find(|f| f.id == first_fid) {
                            if let Some(style) = feat.style_override {
                                for (lid, fid) in &state.selected_features {
                                    if let Some(l) = workspace.layers.get_mut(lid) {
                                        if let Some(f) =
                                            l.features.iter_mut().find(|f| f.id == *fid)
                                        {
                                            f.style_override = Some(style);
                                        }
                                        l.bump_revision();
                                    }
                                }
                                history.mark_dirty();
                            }
                        }
                    }
                }
            }
            if apply_to_layer {
                for lid in &layer_ids {
                    if let Some(layer) = workspace.layers.get_mut(lid) {
                        // Aplica o estilo da primeira feição com style_override, senão o estilo da camada.
                        let style = state
                            .selected_features
                            .iter()
                            .find_map(|(lid2, fid)| {
                                if lid2 == lid {
                                    layer
                                        .features
                                        .iter()
                                        .find(|f| f.id == *fid)
                                        .and_then(|f| f.style_override)
                                } else {
                                    None
                                }
                            })
                            .unwrap_or(layer.style);
                        layer.style = style;
                        layer.bump_revision();
                        history.mark_dirty();
                    }
                }
            }
        });
}

#[allow(clippy::too_many_arguments)]
fn draw_feature_action_buttons(
    ui: &mut egui::Ui,
    state: &mut PlacesPanelState,
    workspace: &mut WorkspaceState,
    history: &mut CommandHistory,
    layer_id: LayerId,
    feature_id: FeatureId,
    orig_feat: &Feature,
    action: &mut PlacesAction,
) {
    ui.horizontal_wrapped(|ui| {
        if ui
            .small_button(format!("{} {}", icons::CHAT_TEXT, strings::BALLOON_VIEW))
            .clicked()
        {
            *action = PlacesAction::OpenBalloon {
                layer_id,
                feature_id,
            };
        }
        if ui
            .small_button(format!(
                "{} {}",
                icons::PENCIL_LINE,
                strings::FEAT_PROP_EDIT_VERTICES
            ))
            .clicked()
        {
            *action = PlacesAction::StartVertexEdit {
                layer_id,
                feature_id,
            };
        }
        if matches!(
            orig_feat.geometry,
            geo_types::Geometry::LineString(_) | geo_types::Geometry::MultiLineString(_)
        ) && ui
            .small_button(format!(
                "{} {}",
                icons::MOUNTAINS,
                strings::ELEV_PROFILE_TITLE
            ))
            .clicked()
        {
            *action = PlacesAction::OpenElevationProfile {
                layer_id,
                feature_id,
            };
        }
        if ui
            .small_button(format!("{} {}", icons::TABLE, strings::TOOL_TABLE))
            .clicked()
        {
            *action = PlacesAction::OpenAttributeTable(layer_id);
        }
        if ui
            .small_button(format!("{} {}", icons::TRASH, strings::FEAT_PROP_DELETE))
            .clicked()
            && let Some(cmd) = WorkspaceCommand::delete_feature(workspace, layer_id, feature_id)
            && history.execute(cmd, workspace)
        {
            state
                .selected_features
                .retain(|&(lid, fid)| lid != layer_id || fid != feature_id);
        }
    });
}

fn draw_feature_text_editor(
    ui: &mut egui::Ui,
    state: &mut PlacesPanelState,
    workspace: &mut WorkspaceState,
    history: &mut CommandHistory,
    layer_id: LayerId,
    orig_feat: &Feature,
) {
    ui.label(RichText::new(strings::FEAT_PROP_NAME).small());
    let name_resp =
        ui.add(TextEdit::singleline(&mut state.feat_name_buf).desired_width(f32::INFINITY));
    ui.label(RichText::new(strings::FEAT_PROP_DESC).small());
    let desc_resp = ui.add(
        TextEdit::multiline(&mut state.feat_desc_buf)
            .desired_rows(2)
            .desired_width(f32::INFINITY),
    );

    let modified =
        state.feat_name_buf != orig_feat.name || state.feat_desc_buf != orig_feat.description;
    let enter_name = name_resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    let commit_clicked = modified && ui.small_button(strings::FEAT_PROP_APPLY).clicked();
    if modified
        && (enter_name || name_resp.lost_focus() || desc_resp.lost_focus() || commit_clicked)
    {
        let mut updated = orig_feat.clone();
        let trimmed = state.feat_name_buf.trim();
        if !trimmed.is_empty() {
            trimmed.clone_into(&mut updated.name);
        }
        updated.description.clone_from(&state.feat_desc_buf);
        if updated != *orig_feat {
            history.execute(
                WorkspaceCommand::UpdateFeature {
                    layer_id,
                    feature_id: orig_feat.id,
                    before: Box::new(orig_feat.clone()),
                    after: Box::new(updated),
                },
                workspace,
            );
        }
    }
}

fn draw_feature_metrics(
    ui: &mut egui::Ui,
    palette: &Palette,
    feat: &Feature,
    alqueire: AlqueireKind,
) {
    let metrics = geodesic_geometry_metrics(&feat.geometry);
    let len = metrics.length_m.filter(|v| *v > 0.0);
    let area = metrics.area_m2.filter(|v| *v > 0.0);
    let perim = metrics.perimeter_m.filter(|v| *v > 0.0);
    if len.is_none() && area.is_none() && perim.is_none() {
        return;
    }
    ui.add_space(4.0);
    ui.label(
        RichText::new(strings::FEAT_PROP_METRICS)
            .small()
            .strong()
            .color(palette.muted),
    );
    if let Some(length_m) = len {
        ui.label(
            RichText::new(format!(
                "{}: {}",
                strings::FEAT_PROP_LENGTH,
                format_distance_pt(length_m)
            ))
            .small()
            .monospace(),
        );
    }
    if let Some(area_m2) = area {
        ui.label(
            RichText::new(format!(
                "{}: {}",
                strings::FEAT_PROP_AREA,
                format_area_pt(area_m2, alqueire.sq_meters(), "alq")
            ))
            .small()
            .monospace(),
        );
    }
    if let Some(perimeter_m) = perim {
        ui.label(
            RichText::new(format!(
                "{}: {}",
                strings::FEAT_PROP_PERIMETER,
                format_distance_pt(perimeter_m)
            ))
            .small()
            .monospace(),
        );
    }
}

#[allow(clippy::too_many_lines)]
fn draw_feature_style_editor(
    ui: &mut egui::Ui,
    workspace: &mut WorkspaceState,
    history: &mut CommandHistory,
    layer_id: LayerId,
    layer_style: rm_core::LayerStyle,
    orig_feat: &Feature,
) {
    ui.add_space(4.0);
    let mut has_custom = orig_feat.style_override.is_some();
    let mut has_label_override = orig_feat.label_override.is_some();
    if ui
        .checkbox(&mut has_custom, strings::FEAT_PROP_CUSTOM_STYLE)
        .changed()
    {
        let mut updated = orig_feat.clone();
        updated.style_override = has_custom.then_some(layer_style);
        history.execute(
            WorkspaceCommand::UpdateFeature {
                layer_id,
                feature_id: orig_feat.id,
                before: Box::new(orig_feat.clone()),
                after: Box::new(updated),
            },
            workspace,
        );
    }

    ui.add_space(4.0);
    ui.label(RichText::new(strings::FEAT_STYLE_LABEL).small().strong());
    ui.add_space(2.0);
    if ui
        .checkbox(&mut has_label_override, strings::FEAT_STYLE_LABEL_ENABLE)
        .changed()
    {
        let mut updated = orig_feat.clone();
        updated.label_override = has_label_override.then_some(FeatureLabelOverride::default());
        history.execute(
            WorkspaceCommand::UpdateFeature {
                layer_id,
                feature_id: orig_feat.id,
                before: Box::new(orig_feat.clone()),
                after: Box::new(updated),
            },
            workspace,
        );
    }

    if let Some(mut st) = orig_feat.style_override {
        let mut changed = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new(strings::PLACES_STROKE).small());
            changed |= edit_rgba_color(ui, &mut st.stroke_color);
            ui.label(RichText::new(strings::PLACES_FILL).small());
            changed |= edit_rgba_color(ui, &mut st.fill_color);
            ui.label(RichText::new(strings::PLACES_POINT).small());
            changed |= edit_rgba_color(ui, &mut st.point_color);
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new(strings::FEAT_PROP_STROKE_WIDTH).small());
            changed |= ui
                .add(
                    egui::DragValue::new(&mut st.stroke_width_px)
                        .range(0.5..=12.0)
                        .speed(0.1),
                )
                .changed();
            ui.label(RichText::new(strings::FEAT_PROP_POINT_SIZE).small());
            changed |= ui
                .add(
                    egui::DragValue::new(&mut st.point_radius_px)
                        .range(2.0..=16.0)
                        .speed(0.1),
                )
                .changed();
        });
        if changed {
            let mut updated = orig_feat.clone();
            updated.style_override = Some(st);
            history.execute(
                WorkspaceCommand::UpdateFeature {
                    layer_id,
                    feature_id: orig_feat.id,
                    before: Box::new(orig_feat.clone()),
                    after: Box::new(updated),
                },
                workspace,
            );
        }
    }

    if let Some(mut lbl) = orig_feat.label_override.clone() {
        let mut changed = false;
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(strings::FEAT_STYLE_LABEL_FIELD).small());
            let mut field = lbl.field.clone();
            let changed_field = ui.text_edit_singleline(&mut field).changed();
            if changed_field {
                lbl.field = field;
            }
            ui.label(RichText::new(strings::FEAT_STYLE_LABEL_SIZE).small());
            changed |= ui
                .add(
                    egui::DragValue::new(&mut lbl.font_size_px)
                        .range(8.0..=28.0)
                        .speed(0.2)
                        .suffix(" px"),
                )
                .changed();
        });
        if changed {
            let mut updated = orig_feat.clone();
            updated.label_override = Some(lbl);
            history.execute(
                WorkspaceCommand::UpdateFeature {
                    layer_id,
                    feature_id: orig_feat.id,
                    before: Box::new(orig_feat.clone()),
                    after: Box::new(updated),
                },
                workspace,
            );
        }
    }
}

fn edit_rgba_color(ui: &mut egui::Ui, color: &mut ColorRgba) -> bool {
    let mut c32 = Color32::from_rgba_unmultiplied(color.0[0], color.0[1], color.0[2], color.0[3]);
    if ui.color_edit_button_srgba(&mut c32).changed() {
        *color = ColorRgba([c32.r(), c32.g(), c32.b(), c32.a()]);
        true
    } else {
        false
    }
}

fn target_folder_for_new_item(
    selected: Option<NodeId>,
    workspace: &WorkspaceState,
) -> Option<NodeId> {
    let nid = selected?;
    let node = workspace.nodes.get(&nid)?;
    match &node.kind {
        TreeNodeKind::Folder(_) => Some(nid),
        TreeNodeKind::Layer(_) => node.parent,
    }
}

fn try_move_node_to_slot(
    node_id: NodeId,
    new_parent: Option<NodeId>,
    raw_insert_index: usize,
    workspace: &mut WorkspaceState,
    history: &mut CommandHistory,
) -> bool {
    let Some(cmd) =
        WorkspaceCommand::move_node_to_slot(workspace, node_id, new_parent, raw_insert_index)
    else {
        return false;
    };
    history.execute(cmd, workspace)
}

fn apply_node_drop(
    dragged_id: NodeId,
    target_id: NodeId,
    zone: DropZone,
    state: &mut PlacesPanelState,
    workspace: &mut WorkspaceState,
    history: &mut CommandHistory,
) -> bool {
    if !can_drop_on_node(workspace, dragged_id, target_id) {
        return false;
    }
    let Some(target_node) = workspace.nodes.get(&target_id) else {
        return false;
    };
    let target_parent = target_node.parent;
    let (is_folder, expanded, has_children) = match &target_node.kind {
        TreeNodeKind::Folder(folder) => (true, folder.expanded, !folder.children.is_empty()),
        TreeNodeKind::Layer(_) => (false, false, false),
    };

    match zone {
        DropZone::Before => {
            let Some(idx) = workspace
                .children_of(target_parent)
                .iter()
                .position(|&id| id == target_id)
            else {
                return false;
            };
            try_move_node_to_slot(dragged_id, target_parent, idx, workspace, history)
        }
        DropZone::After => {
            if is_folder && expanded && has_children {
                try_move_node_to_slot(dragged_id, Some(target_id), 0, workspace, history)
            } else {
                let Some(idx) = workspace
                    .children_of(target_parent)
                    .iter()
                    .position(|&id| id == target_id)
                else {
                    return false;
                };
                try_move_node_to_slot(dragged_id, target_parent, idx + 1, workspace, history)
            }
        }
        DropZone::Inside => {
            if is_folder {
                let end_idx = workspace.children_of(Some(target_id)).len();
                try_move_node_to_slot(dragged_id, Some(target_id), end_idx, workspace, history)
            } else {
                let folder_id = NodeId::new();
                let Some(cmd) = WorkspaceCommand::group_nodes_in_folder(
                    workspace,
                    dragged_id,
                    target_id,
                    folder_id,
                    strings::PLACES_DEFAULT_FOLDER,
                ) else {
                    return false;
                };
                if history.execute(cmd, workspace) {
                    state.selected_node = Some(folder_id);
                    state.start_rename(folder_id, workspace);
                    true
                } else {
                    false
                }
            }
        }
    }
}

fn shift_node(
    node_id: NodeId,
    delta: isize,
    workspace: &mut WorkspaceState,
    history: &mut CommandHistory,
) {
    let Some(node) = workspace.nodes.get(&node_id) else {
        return;
    };
    let parent = node.parent;
    let siblings = workspace.children_of(parent);
    let Some(old_index) = siblings.iter().position(|&id| id == node_id) else {
        return;
    };
    let target = old_index.saturating_add_signed(delta);
    if target >= siblings.len() || target == old_index {
        return;
    }
    history.execute(
        WorkspaceCommand::MoveNode {
            node_id,
            old_parent: parent,
            old_index,
            new_parent: parent,
            new_index: target,
        },
        workspace,
    );
}

fn draw_delete_confirm_modal(
    ctx: &egui::Context,
    state: &mut PlacesPanelState,
    workspace: &mut WorkspaceState,
    history: &mut CommandHistory,
    modal_was_open: bool,
) {
    let Some(node_id) = state.pending_delete else {
        return;
    };
    let Some(node) = workspace.nodes.get(&node_id) else {
        state.pending_delete = None;
        return;
    };

    let has_children =
        matches!(&node.kind, TreeNodeKind::Folder(folder) if !folder.children.is_empty());
    let layer_name = node.kind.as_layer().map_or_default(|lid| {
        workspace
            .layers
            .get(&lid)
            .map_or_default(|l| l.name.clone())
    });

    let confirm_msg = if has_children {
        strings::PLACES_CONFIRM_DELETE_FOLDER.to_owned()
    } else if !layer_name.is_empty() {
        format!("{} '{}'", strings::PLACES_CONFIRM_DELETE_LAYER, layer_name)
    } else {
        strings::PLACES_CONFIRM_DELETE_FOLDER.to_owned()
    };

    let mut confirm_delete = false;
    let mut cancel_delete = false;
    egui::Window::new(strings::PLACES_CONFIRM_DELETE_TITLE)
        .collapsible(false)
        .resizable(false)
        .default_width(340.0)
        .show(ctx, |ui| {
            ui.label(RichText::new(&confirm_msg).small());
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(strings::PLACES_CONFIRM_CANCEL_BTN).clicked() {
                        cancel_delete = true;
                    }
                    if ui.button(strings::PLACES_CONFIRM_DELETE_BTN).clicked() {
                        confirm_delete = true;
                    }
                });
            });
        });

    if modal_was_open {
        let (esc, enter) = ctx.input(|i| (i.key_pressed(Key::Escape), i.key_pressed(Key::Enter)));
        if esc {
            cancel_delete = true;
        } else if enter {
            confirm_delete = true;
        }
    }

    if confirm_delete {
        execute_delete_node(node_id, state, workspace, history);
        state.pending_delete = None;
    } else if cancel_delete {
        state.pending_delete = None;
    }
}

fn execute_delete_node(
    node_id: NodeId,
    state: &mut PlacesPanelState,
    workspace: &mut WorkspaceState,
    history: &mut CommandHistory,
) {
    if let Some(snapshot) = WorkspaceCommand::snapshot_subtree(workspace, node_id) {
        history.execute(WorkspaceCommand::DeleteNode { snapshot }, workspace);
        if state
            .selected_node
            .is_some_and(|sel| !workspace.nodes.contains_key(&sel))
        {
            state.selected_node = None;
        }
        if state
            .renaming_node
            .is_some_and(|ren| !workspace.nodes.contains_key(&ren))
        {
            state.renaming_node = None;
            state.rename_focus_pending = false;
        }
        if state
            .pending_delete
            .is_some_and(|pend| !workspace.nodes.contains_key(&pend))
        {
            state.pending_delete = None;
        }
        // Limpa seleções de feições que pertençam a camadas excluídas.
        state.selected_features.retain(|(lid, fid)| {
            workspace
                .layers
                .get(lid)
                .is_some_and(|l| l.features.iter().any(|f| f.id == *fid))
        });
    }
}

fn delete_node(
    node_id: NodeId,
    state: &mut PlacesPanelState,
    workspace: &mut WorkspaceState,
    history: &mut CommandHistory,
) {
    let node = workspace.nodes.get(&node_id);
    let has_children = node.is_some_and(
        |n| matches!(&n.kind, TreeNodeKind::Folder(folder) if !folder.children.is_empty()),
    );
    let is_layer = node.is_some_and(|n| matches!(&n.kind, TreeNodeKind::Layer(_)));

    // Se for pasta com filhos ou camada, pede confirmação.
    if has_children || is_layer {
        state.pending_delete = Some(node_id);
        return;
    }

    // Caso contrário, exclui diretamente.
    execute_delete_node(node_id, state, workspace, history);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Accent, ThemeMode};
    use egui::{Event, Modifiers, PointerButton, Pos2, Rect, pos2, vec2};

    fn run_places_frame(
        ctx: &egui::Context,
        events: Vec<Event>,
        state: &mut PlacesPanelState,
        workspace: &mut WorkspaceState,
        history: &mut CommandHistory,
    ) {
        let palette = Palette::new(ThemeMode::Dark, Accent::Blue);
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 700.0))),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            show_places_tab(
                ui,
                &palette,
                state,
                workspace,
                history,
                AlqueireKind::Paulista,
            );
        });
        out.textures_delta.clear();
    }

    fn key_press_event(key: Key) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    fn add_sample_layer(
        workspace: &mut WorkspaceState,
        history: &mut CommandHistory,
        parent: Option<NodeId>,
        index: usize,
        name: &str,
    ) -> (NodeId, LayerId, FeatureId) {
        let node_id = NodeId::new();
        let layer = WorkspaceState::create_sample_layer(name, 0);
        let layer_id = layer.id;
        let feat_id = layer.features[0].id;
        assert!(history.execute(
            WorkspaceCommand::CreateLayer {
                node_id,
                parent,
                index,
                layer,
            },
            workspace,
        ));
        (node_id, layer_id, feat_id)
    }

    #[test]
    fn exclusao_camada_mantem_modal_entre_frames_e_cancela_com_esc() {
        let ctx = egui::Context::default();
        let mut state = PlacesPanelState::default();
        let mut workspace = WorkspaceState::default();
        let mut history = CommandHistory::default();

        let (n1, _, _) = add_sample_layer(&mut workspace, &mut history, None, 0, "Camada 1");
        delete_node(n1, &mut state, &mut workspace, &mut history);
        assert_eq!(state.pending_delete, Some(n1));

        // Frame 1 e Frame 2 sem entrada: o modal precisa continuar aberto aguardando decisão.
        run_places_frame(&ctx, Vec::new(), &mut state, &mut workspace, &mut history);
        assert_eq!(state.pending_delete, Some(n1));
        assert!(workspace.nodes.contains_key(&n1));

        run_places_frame(&ctx, Vec::new(), &mut state, &mut workspace, &mut history);
        assert_eq!(state.pending_delete, Some(n1));
        assert!(workspace.nodes.contains_key(&n1));

        // Frame 3 com Esc: cancela e preserva a camada.
        run_places_frame(
            &ctx,
            vec![key_press_event(Key::Escape)],
            &mut state,
            &mut workspace,
            &mut history,
        );
        assert_eq!(state.pending_delete, None);
        assert!(workspace.nodes.contains_key(&n1));
    }

    #[test]
    fn exclusao_camada_confirma_com_enter_limpa_selecoes_corretamente_e_suporta_undo() {
        let ctx = egui::Context::default();
        let mut state = PlacesPanelState::default();
        let mut workspace = WorkspaceState::default();
        let mut history = CommandHistory::default();

        let (n1, l1_id, f1) = add_sample_layer(&mut workspace, &mut history, None, 0, "Camada 1");
        let (_n2, l2_id, f2) = add_sample_layer(&mut workspace, &mut history, None, 1, "Camada 2");
        state.selected_node = Some(n1);
        state.selected_features = vec![(l1_id, f1), (l2_id, f2)];

        delete_node(n1, &mut state, &mut workspace, &mut history);
        run_places_frame(&ctx, Vec::new(), &mut state, &mut workspace, &mut history);
        assert_eq!(state.pending_delete, Some(n1));

        run_places_frame(
            &ctx,
            vec![key_press_event(Key::Enter)],
            &mut state,
            &mut workspace,
            &mut history,
        );
        assert_eq!(state.pending_delete, None);
        assert!(!workspace.nodes.contains_key(&n1));
        assert!(!workspace.layers.contains_key(&l1_id));
        assert_eq!(state.selected_node, None);
        assert_eq!(state.selected_features, vec![(l2_id, f2)]);

        assert!(history.undo(&mut workspace));
        assert!(workspace.nodes.contains_key(&n1));
        assert!(workspace.layers.contains_key(&l1_id));
    }

    #[test]
    fn exclusao_pasta_com_filhos_e_pasta_vazia() {
        let ctx = egui::Context::default();
        let mut state = PlacesPanelState::default();
        let mut workspace = WorkspaceState::default();
        let mut history = CommandHistory::default();

        let f_empty = NodeId::new();
        assert!(history.execute(
            WorkspaceCommand::CreateFolder {
                node_id: f_empty,
                parent: None,
                index: 0,
                name: "Vazia".to_owned(),
            },
            &mut workspace,
        ));
        delete_node(f_empty, &mut state, &mut workspace, &mut history);
        assert_eq!(state.pending_delete, None);
        assert!(!workspace.nodes.contains_key(&f_empty));
        assert!(history.undo(&mut workspace));
        assert!(workspace.nodes.contains_key(&f_empty));

        let f_parent = NodeId::new();
        assert!(history.execute(
            WorkspaceCommand::CreateFolder {
                node_id: f_parent,
                parent: None,
                index: 1,
                name: "Com Filhos".to_owned(),
            },
            &mut workspace,
        ));
        let (l_child, l_child_id, _) =
            add_sample_layer(&mut workspace, &mut history, Some(f_parent), 0, "Filha");
        state.selected_node = Some(l_child);

        delete_node(f_parent, &mut state, &mut workspace, &mut history);
        run_places_frame(&ctx, Vec::new(), &mut state, &mut workspace, &mut history);
        assert_eq!(state.pending_delete, Some(f_parent));

        run_places_frame(
            &ctx,
            vec![key_press_event(Key::Enter)],
            &mut state,
            &mut workspace,
            &mut history,
        );
        assert_eq!(state.pending_delete, None);
        assert!(!workspace.nodes.contains_key(&f_parent));
        assert!(!workspace.nodes.contains_key(&l_child));
        assert!(!workspace.layers.contains_key(&l_child_id));
        assert_eq!(state.selected_node, None);
    }

    #[test]
    fn atalho_delete_aciona_exclusao_apenas_fora_de_campo_de_texto() {
        let ctx = egui::Context::default();
        let mut state = PlacesPanelState::default();
        let mut workspace = WorkspaceState::default();
        let mut history = CommandHistory::default();

        let (n1, _, _) = add_sample_layer(&mut workspace, &mut history, None, 0, "Camada Del");
        state.selected_node = Some(n1);

        run_places_frame(
            &ctx,
            vec![key_press_event(Key::Delete)],
            &mut state,
            &mut workspace,
            &mut history,
        );
        assert_eq!(state.pending_delete, Some(n1));

        state.pending_delete = None;
        state.renaming_node = Some(n1);
        "Camada Del".clone_into(&mut state.rename_buffer);
        run_places_frame(
            &ctx,
            vec![key_press_event(Key::Delete)],
            &mut state,
            &mut workspace,
            &mut history,
        );
        assert_eq!(state.pending_delete, None);
    }

    #[test]
    fn renomeacao_confirma_com_enter_e_marca_dirty_com_undo_redo() {
        let ctx = egui::Context::default();
        let mut state = PlacesPanelState::default();
        let mut workspace = WorkspaceState::default();
        let mut history = CommandHistory::default();

        let (n1, _, _) = add_sample_layer(&mut workspace, &mut history, None, 0, "Antigo");
        state.selected_node = Some(n1);
        let _ = history.take_dirty();

        run_places_frame(
            &ctx,
            vec![key_press_event(Key::F2)],
            &mut state,
            &mut workspace,
            &mut history,
        );
        assert_eq!(state.renaming_node, Some(n1));
        assert_eq!(state.rename_buffer, "Antigo");

        "Novo Nome".clone_into(&mut state.rename_buffer);
        run_places_frame(
            &ctx,
            vec![key_press_event(Key::Enter)],
            &mut state,
            &mut workspace,
            &mut history,
        );
        assert_eq!(state.renaming_node, None);
        assert_eq!(workspace.node_name(n1), Some("Novo Nome"));
        assert!(history.take_dirty());

        assert!(history.undo(&mut workspace));
        assert_eq!(workspace.node_name(n1), Some("Antigo"));
        assert!(history.redo(&mut workspace));
        assert_eq!(workspace.node_name(n1), Some("Novo Nome"));
    }

    #[test]
    fn renomeacao_confirma_ao_perder_foco_clicando_fora() {
        let ctx = egui::Context::default();
        let mut state = PlacesPanelState::default();
        let mut workspace = WorkspaceState::default();
        let mut history = CommandHistory::default();

        let (n1, _, _) = add_sample_layer(&mut workspace, &mut history, None, 0, "Antigo");
        state.selected_node = Some(n1);

        run_places_frame(
            &ctx,
            vec![key_press_event(Key::F2)],
            &mut state,
            &mut workspace,
            &mut history,
        );
        assert_eq!(state.renaming_node, Some(n1));

        "Nome Blur".clone_into(&mut state.rename_buffer);
        run_places_frame(&ctx, Vec::new(), &mut state, &mut workspace, &mut history);
        assert_eq!(state.renaming_node, Some(n1));

        let outside = pos2(700.0, 500.0);
        run_places_frame(
            &ctx,
            vec![
                Event::PointerMoved(outside),
                Event::PointerButton {
                    pos: outside,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
                Event::PointerButton {
                    pos: outside,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
            ],
            &mut state,
            &mut workspace,
            &mut history,
        );
        assert_eq!(state.renaming_node, None);
        assert_eq!(workspace.node_name(n1), Some("Nome Blur"));
    }

    #[test]
    fn renomeacao_cancela_com_esc_sem_alterar_nome_nem_historico() {
        let ctx = egui::Context::default();
        let mut state = PlacesPanelState::default();
        let mut workspace = WorkspaceState::default();
        let mut history = CommandHistory::default();

        let f1 = NodeId::new();
        assert!(history.execute(
            WorkspaceCommand::CreateFolder {
                node_id: f1,
                parent: None,
                index: 0,
                name: "Original".to_owned(),
            },
            &mut workspace,
        ));
        state.selected_node = Some(f1);

        run_places_frame(
            &ctx,
            vec![key_press_event(Key::F2)],
            &mut state,
            &mut workspace,
            &mut history,
        );
        assert_eq!(state.renaming_node, Some(f1));
        let _ = history.take_dirty();

        "Descartado".clone_into(&mut state.rename_buffer);
        run_places_frame(
            &ctx,
            vec![key_press_event(Key::Escape)],
            &mut state,
            &mut workspace,
            &mut history,
        );
        assert_eq!(state.renaming_node, None);
        assert_eq!(workspace.node_name(f1), Some("Original"));
        assert!(!history.take_dirty());
    }

    #[test]
    fn renomeacao_ignora_nome_vazio_ou_espacos() {
        let ctx = egui::Context::default();
        let mut state = PlacesPanelState::default();
        let mut workspace = WorkspaceState::default();
        let mut history = CommandHistory::default();

        let (n1, _, _) = add_sample_layer(&mut workspace, &mut history, None, 0, "Original");
        state.selected_node = Some(n1);

        run_places_frame(
            &ctx,
            vec![key_press_event(Key::F2)],
            &mut state,
            &mut workspace,
            &mut history,
        );
        assert_eq!(state.renaming_node, Some(n1));

        "   ".clone_into(&mut state.rename_buffer);
        run_places_frame(
            &ctx,
            vec![key_press_event(Key::Enter)],
            &mut state,
            &mut workspace,
            &mut history,
        );
        assert_eq!(state.renaming_node, None);
        assert_eq!(workspace.node_name(n1), Some("Original"));
    }

    #[test]
    fn atalho_f2_inicia_renomeacao_sem_duplicar_ou_resetar_buffer() {
        let ctx = egui::Context::default();
        let mut state = PlacesPanelState::default();
        let mut workspace = WorkspaceState::default();
        let mut history = CommandHistory::default();

        let (n1, _, _) = add_sample_layer(&mut workspace, &mut history, None, 0, "Original");
        state.selected_node = Some(n1);

        run_places_frame(
            &ctx,
            vec![key_press_event(Key::F2)],
            &mut state,
            &mut workspace,
            &mut history,
        );
        assert_eq!(state.renaming_node, Some(n1));
        assert_eq!(state.rename_buffer, "Original");

        "Editando".clone_into(&mut state.rename_buffer);
        run_places_frame(
            &ctx,
            vec![key_press_event(Key::F2)],
            &mut state,
            &mut workspace,
            &mut history,
        );
        assert_eq!(state.renaming_node, Some(n1));
        assert_eq!(state.rename_buffer, "Editando");
    }

    fn run_places_frame_with_shapes(
        ctx: &egui::Context,
        events: Vec<Event>,
        state: &mut PlacesPanelState,
        workspace: &mut WorkspaceState,
        history: &mut CommandHistory,
    ) -> Vec<egui::epaint::ClippedShape> {
        let palette = Palette::new(ThemeMode::Dark, Accent::Blue);
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 700.0))),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            show_places_tab(
                ui,
                &palette,
                state,
                workspace,
                history,
                AlqueireKind::Paulista,
            );
        });
        out.textures_delta.clear();
        out.shapes
    }

    fn find_text_center_in_shapes(
        shapes: &[egui::epaint::ClippedShape],
        needle: &str,
    ) -> Option<Pos2> {
        fn walk(shape: &egui::Shape, needle: &str) -> Option<Pos2> {
            match shape {
                egui::Shape::Text(ts) if ts.galley.text().contains(needle) => {
                    Some(ts.pos + ts.galley.size() * 0.5)
                }
                egui::Shape::Vec(children) => children.iter().find_map(|s| walk(s, needle)),
                _ => None,
            }
        }
        shapes.iter().find_map(|cs| walk(&cs.shape, needle))
    }

    #[test]
    fn classifica_zonas_verticais_de_soltura() {
        let row_rect = Rect::from_min_size(pos2(0.0, 100.0), vec2(200.0, 24.0));
        assert_eq!(classify_drop_zone(row_rect, 102.0), DropZone::Before);
        assert_eq!(classify_drop_zone(row_rect, 112.0), DropZone::Inside);
        assert_eq!(classify_drop_zone(row_rect, 122.0), DropZone::After);
    }

    #[test]
    fn dnd_reordena_antes_e_depois_sem_off_by_one_e_bloqueia_ciclos() {
        let mut state = PlacesPanelState::default();
        let mut workspace = WorkspaceState::default();
        let mut history = CommandHistory::default();

        let (a, _, _) = add_sample_layer(&mut workspace, &mut history, None, 0, "A");
        let (b, _, _) = add_sample_layer(&mut workspace, &mut history, None, 1, "B");
        let (c, _, _) = add_sample_layer(&mut workspace, &mut history, None, 2, "C");

        assert!(apply_node_drop(
            a,
            b,
            DropZone::After,
            &mut state,
            &mut workspace,
            &mut history
        ));
        assert_eq!(workspace.root_children, vec![b, a, c]);

        assert!(apply_node_drop(
            c,
            b,
            DropZone::Before,
            &mut state,
            &mut workspace,
            &mut history
        ));
        assert_eq!(workspace.root_children, vec![c, b, a]);

        assert!(!apply_node_drop(
            a,
            a,
            DropZone::Inside,
            &mut state,
            &mut workspace,
            &mut history
        ));

        let folder_id = NodeId::new();
        assert!(history.execute(
            WorkspaceCommand::CreateFolder {
                node_id: folder_id,
                parent: None,
                index: 3,
                name: "Pasta".to_owned(),
            },
            &mut workspace,
        ));
        let (child, _, _) =
            add_sample_layer(&mut workspace, &mut history, Some(folder_id), 0, "Filha");

        for zone in [DropZone::Before, DropZone::Inside, DropZone::After] {
            assert!(!apply_node_drop(
                folder_id,
                child,
                zone,
                &mut state,
                &mut workspace,
                &mut history
            ));
        }
    }

    #[test]
    fn dnd_soltar_no_centro_de_pasta_move_para_dentro_e_expande() {
        let mut state = PlacesPanelState::default();
        let mut workspace = WorkspaceState::default();
        let mut history = CommandHistory::default();

        let folder_id = NodeId::new();
        assert!(history.execute(
            WorkspaceCommand::CreateFolder {
                node_id: folder_id,
                parent: None,
                index: 0,
                name: "Destino".to_owned(),
            },
            &mut workspace,
        ));
        let (existing_child, _, _) = add_sample_layer(
            &mut workspace,
            &mut history,
            Some(folder_id),
            0,
            "Existente",
        );
        if let Some(rm_core::TreeNode {
            kind: TreeNodeKind::Folder(folder),
            ..
        }) = workspace.nodes.get_mut(&folder_id)
        {
            folder.expanded = false;
        }
        let (layer_root, _, _) =
            add_sample_layer(&mut workspace, &mut history, None, 1, "Arrastada");

        assert!(apply_node_drop(
            layer_root,
            folder_id,
            DropZone::Inside,
            &mut state,
            &mut workspace,
            &mut history
        ));
        match &workspace.nodes[&folder_id].kind {
            TreeNodeKind::Folder(folder) => {
                assert!(folder.expanded);
                assert_eq!(folder.children, vec![existing_child, layer_root]);
            }
            TreeNodeKind::Layer(_) => panic!("esperava pasta"),
        }

        let (layer_top, _, _) = add_sample_layer(&mut workspace, &mut history, None, 1, "Topo");
        assert!(apply_node_drop(
            layer_top,
            folder_id,
            DropZone::After,
            &mut state,
            &mut workspace,
            &mut history
        ));
        assert_eq!(
            workspace.children_of(Some(folder_id)),
            &[layer_top, existing_child, layer_root]
        );
    }

    #[test]
    fn dnd_soltar_camada_no_centro_de_outra_camada_cria_pasta_e_inicia_renomeacao() {
        let mut state = PlacesPanelState::default();
        let mut workspace = WorkspaceState::default();
        let mut history = CommandHistory::default();

        let (l1, _, _) = add_sample_layer(&mut workspace, &mut history, None, 0, "Camada 1");
        let (l2, _, _) = add_sample_layer(&mut workspace, &mut history, None, 1, "Camada 2");

        assert!(apply_node_drop(
            l2,
            l1,
            DropZone::Inside,
            &mut state,
            &mut workspace,
            &mut history
        ));
        assert_eq!(workspace.root_children.len(), 1);
        let folder_id = workspace.root_children[0];
        match &workspace.nodes[&folder_id].kind {
            TreeNodeKind::Folder(folder) => {
                assert!(folder.expanded);
                assert_eq!(folder.children, vec![l1, l2]);
            }
            TreeNodeKind::Layer(_) => panic!("esperava pasta criada"),
        }
        assert_eq!(state.selected_node, Some(folder_id));
        assert_eq!(state.renaming_node, Some(folder_id));
        assert!(state.rename_focus_pending);

        assert!(history.undo(&mut workspace));
        assert_eq!(workspace.root_children, vec![l1, l2]);
        assert!(!workspace.nodes.contains_key(&folder_id));
    }

    fn simulate_drag_and_drop(
        ctx: &egui::Context,
        from: Pos2,
        to: Pos2,
        state: &mut PlacesPanelState,
        workspace: &mut WorkspaceState,
        history: &mut CommandHistory,
    ) {
        run_places_frame_with_shapes(
            ctx,
            vec![
                Event::PointerMoved(from),
                Event::PointerButton {
                    pos: from,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
            ],
            state,
            workspace,
            history,
        );
        run_places_frame_with_shapes(
            ctx,
            vec![Event::PointerMoved(from + vec2(12.0, 0.0))],
            state,
            workspace,
            history,
        );
        run_places_frame_with_shapes(
            ctx,
            vec![Event::PointerMoved(to)],
            state,
            workspace,
            history,
        );
        run_places_frame_with_shapes(
            ctx,
            vec![Event::PointerButton {
                pos: to,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }],
            state,
            workspace,
            history,
        );
    }

    #[test]
    fn dnd_headless_arraste_pela_linha_agrupa_camadas_e_move_para_raiz() {
        let ctx = egui::Context::default();
        let mut state = PlacesPanelState::default();
        let mut workspace = WorkspaceState::default();
        let mut history = CommandHistory::default();

        let (l1, _, _) = add_sample_layer(&mut workspace, &mut history, None, 0, "Camada Um");
        let (l2, _, _) = add_sample_layer(&mut workspace, &mut history, None, 1, "Camada Dois");

        let shapes1 = run_places_frame_with_shapes(
            &ctx,
            Vec::new(),
            &mut state,
            &mut workspace,
            &mut history,
        );
        let pos_l1 = find_text_center_in_shapes(&shapes1, "Camada Um").expect("pos L1");
        let pos_l2 = find_text_center_in_shapes(&shapes1, "Camada Dois").expect("pos L2");

        simulate_drag_and_drop(
            &ctx,
            pos_l2,
            pos_l1,
            &mut state,
            &mut workspace,
            &mut history,
        );

        assert_eq!(workspace.root_children.len(), 1);
        let folder_id = workspace.root_children[0];
        assert_eq!(workspace.children_of(Some(folder_id)), &[l1, l2]);
        assert_eq!(state.renaming_node, Some(folder_id));

        let shapes_after = run_places_frame_with_shapes(
            &ctx,
            vec![key_press_event(Key::Escape)],
            &mut state,
            &mut workspace,
            &mut history,
        );
        let pos_root =
            find_text_center_in_shapes(&shapes_after, strings::MY_PLACES).expect("pos root");
        let pos_l2_child =
            find_text_center_in_shapes(&shapes_after, "Camada Dois").expect("pos L2 filha");

        simulate_drag_and_drop(
            &ctx,
            pos_l2_child,
            pos_root,
            &mut state,
            &mut workspace,
            &mut history,
        );

        assert_eq!(workspace.root_children, vec![l2, folder_id]);
        assert_eq!(workspace.children_of(Some(folder_id)), &[l1]);
    }
}
