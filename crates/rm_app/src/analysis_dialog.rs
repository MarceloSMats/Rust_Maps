//! Diálogo de **Análise Geoespacial** (`Buffer`, `Interseção`, `União`, `Diferença`, `Recorte`,
//! `Dissolver`, `Centroide`, `Envoltória convexa`, `Caixa envolvente` e `Simplificar`).

use crate::places_panel::PlacesPanelState;
use crate::strings;
use egui::{
    Align, ComboBox, CornerRadius, DragValue, Frame, Grid, Layout, Margin, RichText, Stroke,
    TextEdit, Window, vec2,
};
use egui_phosphor::regular as icons;
use geo_types::Geometry;
use rm_core::symbology::feature_category_value;
use rm_core::{
    AttrValue, CommandHistory, Feature, LayerId, LayerStyle, NodeId, TreeNodeKind, VectorLayer,
    WorkspaceCommand, WorkspaceState,
};
use rm_geom::{
    AnalysisError, AnalysisOutput, SimplifyMethod, compute_bbox, compute_centroids,
    compute_convex_hull, dissolve_polygons, geodesic_buffer, overlay_clip, overlay_difference,
    overlay_intersection, overlay_union, simplify_geometries,
};
use std::fmt::Write as _;

/// Operações de análise geoespacial suportadas pelo diálogo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AnalysisOp {
    #[default]
    Buffer,
    Intersection,
    Union,
    Difference,
    Clip,
    Dissolve,
    Centroid,
    ConvexHull,
    Bbox,
    Simplify,
}

impl AnalysisOp {
    /// Todas as operações disponíveis na interface.
    pub const ALL: [Self; 10] = [
        Self::Buffer,
        Self::Intersection,
        Self::Union,
        Self::Difference,
        Self::Clip,
        Self::Dissolve,
        Self::Centroid,
        Self::ConvexHull,
        Self::Bbox,
        Self::Simplify,
    ];

    /// Rótulo em PT-BR para menus e listas.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Buffer => strings::ANALYSIS_OP_BUFFER,
            Self::Intersection => strings::ANALYSIS_OP_INTERSECTION,
            Self::Union => strings::ANALYSIS_OP_UNION,
            Self::Difference => strings::ANALYSIS_OP_DIFFERENCE,
            Self::Clip => strings::ANALYSIS_OP_CLIP,
            Self::Dissolve => strings::ANALYSIS_OP_DISSOLVE,
            Self::Centroid => strings::ANALYSIS_OP_CENTROID,
            Self::ConvexHull => strings::ANALYSIS_OP_CONVEX_HULL,
            Self::Bbox => strings::ANALYSIS_OP_BBOX,
            Self::Simplify => strings::ANALYSIS_OP_SIMPLIFY,
        }
    }

    /// Indica se a operação exige uma segunda camada (`Camada B`).
    #[must_use]
    pub const fn needs_second_layer(self) -> bool {
        matches!(
            self,
            Self::Intersection | Self::Union | Self::Difference | Self::Clip
        )
    }
}

/// Estado do diálogo flutuante de **Análise Geoespacial**.
#[derive(Debug, Clone)]
pub struct AnalysisDialog {
    pub open: bool,
    pub op: AnalysisOp,
    pub layer_a: Option<LayerId>,
    pub layer_b: Option<LayerId>,
    pub distance_m: f64,
    pub dissolve_result: bool,
    pub group_field: Option<String>,
    pub tolerance_m: f64,
    pub simplify_method: SimplifyMethod,
    pub combine_all: bool,
    pub output_name: String,
    pub status_message: Option<(String, bool)>,
}

impl Default for AnalysisDialog {
    fn default() -> Self {
        Self {
            open: false,
            op: AnalysisOp::Buffer,
            layer_a: None,
            layer_b: None,
            distance_m: 100.0,
            dissolve_result: false,
            group_field: None,
            tolerance_m: 10.0,
            simplify_method: SimplifyMethod::DouglasPeucker,
            combine_all: false,
            output_name: String::new(),
            status_message: None,
        }
    }
}

impl AnalysisDialog {
    /// Abre o diálogo pré-selecionando `selected_layer` (ou a primeira camada disponível).
    pub fn open_dialog(&mut self, workspace: &WorkspaceState, selected_layer: Option<LayerId>) {
        let layers = collect_ordered_layers(workspace);
        self.open = true;
        self.status_message = None;

        self.layer_a = selected_layer
            .filter(|id| workspace.layers.contains_key(id))
            .or_else(|| layers.first().map(|(id, _)| *id));

        self.layer_b = layers
            .iter()
            .find(|(id, _)| Some(*id) != self.layer_a)
            .or_else(|| layers.first())
            .map(|(id, _)| *id);
    }

    /// Executa a operação selecionada e cria a camada resultante em "Meus Lugares" via comando.
    pub fn execute_analysis(
        &mut self,
        workspace: &mut WorkspaceState,
        history: &mut CommandHistory,
        places: &mut PlacesPanelState,
    ) -> Option<LayerId> {
        let Some(first_id) = self.layer_a else {
            self.status_message = Some((strings::ANALYSIS_ERR_SELECT_A.to_owned(), true));
            return None;
        };
        let Some(layer_a) = workspace.layers.get(&first_id).cloned() else {
            self.status_message = Some((strings::ANALYSIS_ERR_SELECT_A.to_owned(), true));
            return None;
        };

        let layer_b = if self.op.needs_second_layer() {
            let Some(second_id) = self.layer_b else {
                self.status_message = Some((strings::ANALYSIS_ERR_SELECT_B.to_owned(), true));
                return None;
            };
            let Some(found_b) = workspace.layers.get(&second_id).cloned() else {
                self.status_message = Some((strings::ANALYSIS_ERR_SELECT_B.to_owned(), true));
                return None;
            };
            Some(found_b)
        } else {
            None
        };

        let output = match self.run_operation(&layer_a, layer_b.as_ref()) {
            Ok(out) => out,
            Err(msg) => {
                self.status_message = Some((msg, true));
                return None;
            }
        };

        let final_name = self.resolved_output_name(&layer_a.name);
        let style = LayerStyle::preset_for_index(workspace.layers.len());
        let mut new_layer = VectorLayer::new_empty(final_name.clone(), style);
        new_layer.features = output
            .features
            .into_iter()
            .map(|af| {
                let mut feat = Feature::new(af.name, af.geometry);
                if let Some(group) = af.group_key {
                    feat.attributes
                        .insert("grupo".to_owned(), AttrValue::Text(group));
                }
                feat
            })
            .collect();

        let feat_count = new_layer.features.len();
        let new_layer_id = new_layer.id;
        let parent = find_layer_parent(workspace, first_id);
        let index = workspace.children_of(parent).len();
        let node_id = NodeId::new();

        if !history.execute(
            WorkspaceCommand::CreateLayer {
                node_id,
                parent,
                index,
                layer: new_layer,
            },
            workspace,
        ) {
            return None;
        }

        places.selected_node = Some(node_id);
        places.selected_features.clear();

        let mut msg = format!("Camada '{final_name}' criada com {feat_count} feição(ões).");
        if output.repaired_count > 0 {
            let _ = write!(
                msg,
                " ({} {})",
                output.repaired_count,
                strings::ANALYSIS_REPAIRED_NOTICE
            );
        }
        self.status_message = Some((msg, false));
        Some(new_layer_id)
    }

    /// Renderiza o diálogo; retorna `Some(new_layer_id)` quando uma camada é gerada.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        workspace: &mut WorkspaceState,
        history: &mut CommandHistory,
        places: &mut PlacesPanelState,
    ) -> Option<LayerId> {
        let mut open = self.open;
        if !open {
            return None;
        }

        let layers = collect_ordered_layers(workspace);
        self.sync_selected_layers(&layers);

        let mut created_layer = None;
        let mut close_clicked = false;

        Window::new(format!("{} {}", icons::SPARKLE, strings::ANALYSIS_TITLE))
            .id(egui::Id::unique("rm_analysis_dialog_win"))
            .open(&mut open)
            .resizable(true)
            .collapsible(false)
            .default_width(470.0)
            .show(ctx, |ui| {
                if layers.is_empty() {
                    ui.label(
                        RichText::new(strings::ANALYSIS_NO_LAYERS)
                            .small()
                            .color(ui.visuals().weak_text_color()),
                    );
                } else {
                    self.draw_form(ui, workspace, &layers);
                }

                self.draw_status_banner(ui);

                ui.add_space(10.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add_enabled(
                            !layers.is_empty(),
                            egui::Button::new(format!("{} {}", icons::PLAY, strings::ANALYSIS_RUN)),
                        )
                        .clicked()
                    {
                        created_layer = self.execute_analysis(workspace, history, places);
                    }
                    if ui.button(strings::CLOSE).clicked() {
                        close_clicked = true;
                    }
                });
            });

        self.open = open && !close_clicked;
        created_layer
    }

    fn sync_selected_layers(&mut self, layers: &[(LayerId, String)]) {
        if self
            .layer_a
            .is_none_or(|id| !layers.iter().any(|(lid, _)| *lid == id))
        {
            self.layer_a = layers.first().map(|(id, _)| *id);
        }
        if self
            .layer_b
            .is_none_or(|id| !layers.iter().any(|(lid, _)| *lid == id))
        {
            self.layer_b = layers
                .iter()
                .find(|(id, _)| Some(*id) != self.layer_a)
                .or_else(|| layers.first())
                .map(|(id, _)| *id);
        }
    }

    fn resolved_output_name(&self, layer_a_name: &str) -> String {
        let trimmed = self.output_name.trim();
        if trimmed.is_empty() {
            format!("{layer_a_name} ({})", self.op.label())
        } else {
            trimmed.to_owned()
        }
    }

    fn run_operation(
        &self,
        layer_a: &VectorLayer,
        layer_b: Option<&VectorLayer>,
    ) -> Result<AnalysisOutput, String> {
        let inputs_a = collect_layer_geometries(layer_a);
        let inputs_b = layer_b.map(collect_layer_geometries);

        let res: Result<AnalysisOutput, AnalysisError> = match self.op {
            AnalysisOp::Buffer => {
                if !self.distance_m.is_finite() || self.distance_m.abs() < 1e-9 {
                    return Err(strings::ANALYSIS_ERR_INVALID_DIST.to_owned());
                }
                geodesic_buffer(&inputs_a, self.distance_m, self.dissolve_result)
            }
            AnalysisOp::Intersection => {
                let b = inputs_b.as_deref().unwrap_or(&[]);
                overlay_intersection(&inputs_a, b)
            }
            AnalysisOp::Union => {
                let b = inputs_b.as_deref().unwrap_or(&[]);
                overlay_union(&inputs_a, b)
            }
            AnalysisOp::Difference => {
                let b = inputs_b.as_deref().unwrap_or(&[]);
                overlay_difference(&inputs_a, b)
            }
            AnalysisOp::Clip => {
                let b = inputs_b.as_deref().unwrap_or(&[]);
                overlay_clip(&inputs_a, b)
            }
            AnalysisOp::Dissolve => {
                let grouped: Vec<(String, Geometry<f64>, Option<String>)> = layer_a
                    .features
                    .iter()
                    .map(|feat| {
                        let key = self
                            .group_field
                            .as_deref()
                            .and_then(|field| feature_category_value(feat, field));
                        (feat.name.clone(), feat.geometry.clone(), key)
                    })
                    .collect();
                dissolve_polygons(&grouped)
            }
            AnalysisOp::Centroid => compute_centroids(&inputs_a),
            AnalysisOp::ConvexHull => compute_convex_hull(&inputs_a, self.combine_all),
            AnalysisOp::Bbox => compute_bbox(&inputs_a, self.combine_all),
            AnalysisOp::Simplify => {
                if !self.tolerance_m.is_finite() || self.tolerance_m <= 0.0 {
                    return Err(strings::ANALYSIS_ERR_INVALID_TOL.to_owned());
                }
                simplify_geometries(&inputs_a, self.tolerance_m, self.simplify_method)
            }
        };

        res.map_err(|err| err.to_string())
    }

    fn draw_form(
        &mut self,
        ui: &mut egui::Ui,
        workspace: &WorkspaceState,
        layers: &[(LayerId, String)],
    ) {
        let layer_a_name = self
            .layer_a
            .and_then(|id| layers.iter().find(|(lid, _)| *lid == id))
            .map_or("", |(_, name)| name.as_str());
        let attr_keys = self
            .layer_a
            .and_then(|id| workspace.layers.get(&id))
            .map_or_default(VectorLayer::attribute_keys);

        Grid::new("rm_analysis_form_grid")
            .num_columns(2)
            .spacing(vec2(12.0, 8.0))
            .show(ui, |ui| {
                ui.label(RichText::new(strings::ANALYSIS_OPERATION).small().strong());
                ComboBox::from_id_salt("rm_analysis_op_combo")
                    .width(260.0)
                    .selected_text(self.op.label())
                    .show_ui(ui, |ui| {
                        for op in AnalysisOp::ALL {
                            ui.selectable_value(&mut self.op, op, op.label());
                        }
                    });
                ui.end_row();

                ui.label(RichText::new(strings::ANALYSIS_LAYER_A).small().strong());
                draw_layer_combo(ui, "rm_analysis_layer_a", &mut self.layer_a, layers);
                ui.end_row();

                if self.op.needs_second_layer() {
                    ui.label(RichText::new(strings::ANALYSIS_LAYER_B).small().strong());
                    draw_layer_combo(ui, "rm_analysis_layer_b", &mut self.layer_b, layers);
                    ui.end_row();
                }

                self.draw_op_params(ui, &attr_keys);

                ui.label(
                    RichText::new(strings::ANALYSIS_OUTPUT_LAYER)
                        .small()
                        .strong(),
                );
                let hint = self.resolved_output_name(layer_a_name);
                ui.add(
                    TextEdit::singleline(&mut self.output_name)
                        .desired_width(260.0)
                        .hint_text(hint),
                );
                ui.end_row();
            });
    }

    fn draw_op_params(&mut self, ui: &mut egui::Ui, attr_keys: &[String]) {
        match self.op {
            AnalysisOp::Buffer => {
                ui.label(RichText::new(strings::ANALYSIS_DISTANCE_M).small());
                ui.vertical(|ui| {
                    ui.add(
                        DragValue::new(&mut self.distance_m)
                            .range(-100_000.0..=100_000.0)
                            .speed(1.0)
                            .suffix(" m"),
                    );
                    ui.label(
                        RichText::new(strings::ANALYSIS_BUFFER_HINT)
                            .small()
                            .color(ui.visuals().weak_text_color()),
                    );
                });
                ui.end_row();

                ui.label("");
                ui.checkbox(&mut self.dissolve_result, strings::ANALYSIS_DISSOLVE_RESULT);
                ui.end_row();
            }
            AnalysisOp::Dissolve => {
                ui.label(RichText::new(strings::ANALYSIS_GROUP_FIELD).small());
                let current_lbl = self
                    .group_field
                    .as_deref()
                    .unwrap_or(strings::ANALYSIS_GROUP_ALL);
                ComboBox::from_id_salt("rm_analysis_dissolve_field")
                    .width(260.0)
                    .selected_text(current_lbl)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut self.group_field,
                            None,
                            strings::ANALYSIS_GROUP_ALL,
                        );
                        for key in attr_keys {
                            ui.selectable_value(&mut self.group_field, Some(key.clone()), key);
                        }
                    });
                ui.end_row();
            }
            AnalysisOp::Simplify => {
                ui.label(RichText::new(strings::ANALYSIS_TOLERANCE_M).small());
                ui.add(
                    DragValue::new(&mut self.tolerance_m)
                        .range(0.1..=100_000.0)
                        .speed(0.5)
                        .suffix(" m"),
                );
                ui.end_row();

                ui.label(RichText::new(strings::ANALYSIS_SIMPLIFY_METHOD).small());
                ui.horizontal(|ui| {
                    ui.radio_value(
                        &mut self.simplify_method,
                        SimplifyMethod::DouglasPeucker,
                        strings::ANALYSIS_METHOD_DP,
                    );
                    ui.radio_value(
                        &mut self.simplify_method,
                        SimplifyMethod::VisvalingamWhyatt,
                        strings::ANALYSIS_METHOD_VW,
                    );
                });
                ui.end_row();
            }
            AnalysisOp::ConvexHull | AnalysisOp::Bbox => {
                ui.label(RichText::new(strings::ANALYSIS_MODE_SCOPE).small());
                ui.horizontal(|ui| {
                    ui.radio_value(
                        &mut self.combine_all,
                        false,
                        strings::ANALYSIS_MODE_PER_FEATURE,
                    );
                    ui.radio_value(
                        &mut self.combine_all,
                        true,
                        strings::ANALYSIS_MODE_WHOLE_LAYER,
                    );
                });
                ui.end_row();
            }
            AnalysisOp::Intersection
            | AnalysisOp::Union
            | AnalysisOp::Difference
            | AnalysisOp::Clip
            | AnalysisOp::Centroid => {}
        }
    }

    fn draw_status_banner(&self, ui: &mut egui::Ui) {
        let Some((msg, is_error)) = &self.status_message else {
            return;
        };
        ui.add_space(6.0);
        let accent = if *is_error {
            ui.visuals().error_fg_color
        } else {
            ui.visuals().selection.stroke.color
        };
        Frame::new()
            .fill(ui.visuals().faint_bg_color)
            .stroke(Stroke::new(1.0, accent.gamma_multiply(0.7)))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                ui.label(RichText::new(msg).small().color(accent));
            });
    }
}

fn draw_layer_combo(
    ui: &mut egui::Ui,
    id_salt: &str,
    selected: &mut Option<LayerId>,
    layers: &[(LayerId, String)],
) {
    let selected_label = selected
        .and_then(|id| layers.iter().find(|(lid, _)| *lid == id))
        .map_or("—", |(_, name)| name.as_str());
    ComboBox::from_id_salt(id_salt)
        .width(260.0)
        .selected_text(selected_label)
        .show_ui(ui, |ui| {
            for (lid, name) in layers {
                ui.selectable_value(selected, Some(*lid), name);
            }
        });
}

fn collect_ordered_layers(workspace: &WorkspaceState) -> Vec<(LayerId, String)> {
    let mut out = Vec::new();
    collect_layers_dfs(workspace, &workspace.root_children, &mut out);
    out
}

fn collect_layers_dfs(
    workspace: &WorkspaceState,
    ids: &[NodeId],
    out: &mut Vec<(LayerId, String)>,
) {
    for &nid in ids {
        let Some(node) = workspace.nodes.get(&nid) else {
            continue;
        };
        match &node.kind {
            TreeNodeKind::Folder(folder) => {
                collect_layers_dfs(workspace, &folder.children, out);
            }
            TreeNodeKind::Layer(lid) => {
                if let Some(layer) = workspace.layers.get(lid) {
                    out.push((*lid, layer.name.clone()));
                }
            }
        }
    }
}

fn collect_layer_geometries(layer: &VectorLayer) -> Vec<(String, Geometry<f64>)> {
    layer
        .features
        .iter()
        .map(|feat| (feat.name.clone(), feat.geometry.clone()))
        .collect()
}

fn find_layer_parent(workspace: &WorkspaceState, target: LayerId) -> Option<NodeId> {
    workspace.nodes.values().find_map(|node| match node.kind {
        TreeNodeKind::Layer(lid) if lid == target => node.parent,
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn executa_buffer_geodesico_com_undo_redo() {
        let mut workspace = WorkspaceState::default();
        let mut history = CommandHistory::default();
        let mut places = PlacesPanelState::default();

        let sample = WorkspaceState::create_sample_layer("Brasília", 0);
        let sample_id = sample.id;
        let sample_node = NodeId::new();
        assert!(history.execute(
            WorkspaceCommand::CreateLayer {
                node_id: sample_node,
                parent: None,
                index: 0,
                layer: sample,
            },
            &mut workspace,
        ));

        let mut dlg = AnalysisDialog::default();
        dlg.open_dialog(&workspace, Some(sample_id));
        dlg.op = AnalysisOp::Buffer;
        dlg.distance_m = 250.0;
        dlg.dissolve_result = true;

        let out_id = dlg
            .execute_analysis(&mut workspace, &mut history, &mut places)
            .expect("buffer deve gerar nova camada");
        assert_eq!(workspace.layers.len(), 2);
        let out_layer = workspace.layers.get(&out_id).expect("nova camada presente");
        assert_eq!(out_layer.features.len(), 1);
        assert!(
            dlg.status_message
                .as_ref()
                .is_some_and(|(m, err)| !err && m.contains("criada"))
        );

        assert!(history.undo(&mut workspace));
        assert_eq!(workspace.layers.len(), 1);
        assert!(!workspace.layers.contains_key(&out_id));

        assert!(history.redo(&mut workspace));
        assert_eq!(workspace.layers.len(), 2);
        assert!(workspace.layers.contains_key(&out_id));
    }

    #[test]
    fn executa_dissolve_agrupado_por_atributo() {
        let mut workspace = WorkspaceState::default();
        let mut history = CommandHistory::default();
        let mut places = PlacesPanelState::default();

        let mut layer = VectorLayer::new_empty("Talhões", LayerStyle::default());
        for (name, cultura, dx) in [
            ("T1", "Soja", 0.0),
            ("T2", "Soja", 0.01),
            ("T3", "Milho", 0.02),
        ] {
            let mut feat = Feature::new(
                name,
                Geometry::Polygon(geo_types::Polygon::new(
                    geo_types::LineString::from(vec![
                        geo_types::coord! { x: -47.90 + dx, y: -15.80 },
                        geo_types::coord! { x: -47.89 + dx, y: -15.80 },
                        geo_types::coord! { x: -47.89 + dx, y: -15.79 },
                        geo_types::coord! { x: -47.90 + dx, y: -15.79 },
                        geo_types::coord! { x: -47.90 + dx, y: -15.80 },
                    ]),
                    vec![],
                )),
            );
            feat.attributes
                .insert("cultura".to_owned(), AttrValue::Text(cultura.to_owned()));
            layer.features.push(feat);
        }
        let lid = layer.id;
        history.execute(
            WorkspaceCommand::CreateLayer {
                node_id: NodeId::new(),
                parent: None,
                index: 0,
                layer,
            },
            &mut workspace,
        );

        let mut dlg = AnalysisDialog::default();
        dlg.open_dialog(&workspace, Some(lid));
        dlg.op = AnalysisOp::Dissolve;
        dlg.group_field = Some("cultura".to_owned());

        let out_id = dlg
            .execute_analysis(&mut workspace, &mut history, &mut places)
            .expect("dissolve deve funcionar");
        let out_layer = &workspace.layers[&out_id];
        assert_eq!(out_layer.features.len(), 2);
        assert!(
            out_layer
                .features
                .iter()
                .all(|f| f.attributes.contains_key("grupo"))
        );
    }
}
