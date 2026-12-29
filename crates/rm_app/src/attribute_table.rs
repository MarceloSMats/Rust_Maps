//! Tabela de Atributos virtualizada (`egui_extras::TableBuilder`) com filtro, ordenação e edição inline.

use crate::strings;
use crate::theme::Palette;
use egui::{Key, RichText, TextEdit, Window};
use egui_extras::{Column, TableBuilder};
use egui_phosphor::regular as icons;
use rm_core::{
    AttrValue, CommandHistory, Feature, FeatureId, GeometryKind, LayerId, WorkspaceCommand,
    WorkspaceState,
};
use std::collections::BTreeSet;

/// Ação solicitada pela tabela de atributos para a janela principal executar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableAction {
    None,
    SelectAndZoomFeature {
        layer_id: LayerId,
        feature_id: FeatureId,
    },
}

/// Coluna usada para ordenação das linhas na tabela.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SortColumn {
    #[default]
    RowOrder,
    Name,
    Geometry,
    Attr(String),
}

/// Estado persistente da janela de Tabela de Atributos.
#[derive(Debug, Default)]
pub struct AttributeTableState {
    pub open_layer: Option<LayerId>,
    pub filter_text: String,
    pub sort_column: SortColumn,
    pub sort_ascending: bool,
    pub show_add_field: bool,
    pub new_field_name: String,
    pub new_field_default: String,
    editing_cell: Option<(FeatureId, String)>,
    edit_buf: String,
}

impl AttributeTableState {
    /// Abre a tabela para a camada informada.
    pub fn open(&mut self, layer_id: LayerId) {
        if self.open_layer != Some(layer_id) {
            self.filter_text.clear();
            self.sort_column = SortColumn::RowOrder;
            self.sort_ascending = true;
            self.editing_cell = None;
        }
        self.open_layer = Some(layer_id);
    }

    /// Renderiza a janela flutuante da Tabela de Atributos, caso esteja aberta.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        palette: &Palette,
        workspace: &mut WorkspaceState,
        history: &mut CommandHistory,
    ) -> TableAction {
        let Some(layer_id) = self.open_layer else {
            return TableAction::None;
        };
        let Some(layer_snapshot) = workspace.layers.get(&layer_id).cloned() else {
            self.open_layer = None;
            return TableAction::None;
        };

        let mut action = TableAction::None;
        let mut open = true;
        let title = format!(
            "{} {} — {}",
            icons::TABLE,
            strings::TABLE_TITLE,
            layer_snapshot.name
        );

        Window::new(title)
            .id(egui::Id::unique(("rm_attr_table_win", layer_id)))
            .open(&mut open)
            .default_width(720.0)
            .default_height(340.0)
            .resizable(true)
            .show(ctx, |ui| {
                let columns = collect_attribute_columns(&layer_snapshot.features);
                let visible_indices = self.filtered_sorted_indices(&layer_snapshot.features);

                self.draw_toolbar(
                    ui,
                    palette,
                    layer_id,
                    visible_indices.len(),
                    layer_snapshot.features.len(),
                    workspace,
                    history,
                );
                ui.separator();

                if visible_indices.is_empty() {
                    ui.add_space(12.0);
                    ui.label(
                        RichText::new(strings::TABLE_EMPTY_LAYER)
                            .small()
                            .color(palette.muted),
                    );
                    return;
                }

                let mut pending_commit: Option<(Feature, Feature)> = None;
                let mut pending_delete: Option<FeatureId> = None;
                let mut pending_remove_field: Option<String> = None;

                self.draw_table_body(
                    ui,
                    palette,
                    layer_id,
                    &layer_snapshot.features,
                    &columns,
                    &visible_indices,
                    &mut pending_commit,
                    &mut pending_delete,
                    &mut pending_remove_field,
                    &mut action,
                );

                apply_table_mutations(
                    layer_id,
                    pending_commit,
                    pending_delete,
                    pending_remove_field,
                    workspace,
                    history,
                );
            });

        if !open {
            self.open_layer = None;
            self.editing_cell = None;
        }
        action
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_toolbar(
        &mut self,
        ui: &mut egui::Ui,
        palette: &Palette,
        layer_id: LayerId,
        filtered_count: usize,
        total_count: usize,
        workspace: &mut WorkspaceState,
        history: &mut CommandHistory,
    ) {
        ui.horizontal_wrapped(|ui| {
            ui.add_sized(
                egui::vec2(220.0, 24.0),
                TextEdit::singleline(&mut self.filter_text).hint_text(strings::TABLE_FILTER_HINT),
            );
            if !self.filter_text.is_empty() && ui.small_button("×").clicked() {
                self.filter_text.clear();
            }
            ui.label(
                RichText::new(format!(
                    "{filtered_count}/{total_count} {}",
                    strings::TABLE_ROWS_COUNT
                ))
                .small()
                .color(palette.muted),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button(strings::TABLE_ADD_FIELD).clicked() {
                    self.show_add_field = !self.show_add_field;
                }
            });
        });

        if self.show_add_field {
            ui.horizontal(|ui| {
                ui.add_sized(
                    egui::vec2(140.0, 22.0),
                    TextEdit::singleline(&mut self.new_field_name)
                        .hint_text(strings::TABLE_ADD_FIELD_HINT),
                );
                ui.add_sized(
                    egui::vec2(140.0, 22.0),
                    TextEdit::singleline(&mut self.new_field_default)
                        .hint_text(strings::TABLE_DEFAULT_VAL_HINT),
                );
                let field = self.new_field_name.trim().to_owned();
                if ui
                    .add_enabled(
                        !field.is_empty(),
                        egui::Button::new(strings::TABLE_ADD_BTN).small(),
                    )
                    .clicked()
                {
                    let val = parse_attr_value(&self.new_field_default);
                    if let Some(cmd) =
                        WorkspaceCommand::add_attribute_field(workspace, layer_id, field, val)
                    {
                        history.execute(cmd, workspace);
                    }
                    self.new_field_name.clear();
                    self.new_field_default.clear();
                    self.show_add_field = false;
                }
            });
        }
    }

    fn filtered_sorted_indices(&self, features: &[Feature]) -> Vec<usize> {
        let needle = self.filter_text.trim().to_lowercase();
        let mut indices: Vec<usize> = features
            .iter()
            .enumerate()
            .filter(|(_, f)| {
                if needle.is_empty() {
                    return true;
                }
                f.name.to_lowercase().contains(&needle)
                    || f.description.to_lowercase().contains(&needle)
                    || f.attributes
                        .values()
                        .any(|v| format_attr_value(v).to_lowercase().contains(&needle))
            })
            .map(|(i, _)| i)
            .collect();

        if self.sort_column != SortColumn::RowOrder {
            indices.sort_by(|&a, &b| {
                let ord = compare_features(&features[a], &features[b], &self.sort_column);
                if self.sort_ascending {
                    ord
                } else {
                    ord.reverse()
                }
            });
        } else if !self.sort_ascending {
            indices.reverse();
        }
        indices
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_table_body(
        &mut self,
        ui: &mut egui::Ui,
        palette: &Palette,
        layer_id: LayerId,
        features: &[Feature],
        columns: &[String],
        visible_indices: &[usize],
        pending_commit: &mut Option<(Feature, Feature)>,
        pending_delete: &mut Option<FeatureId>,
        pending_remove_field: &mut Option<String>,
        action: &mut TableAction,
    ) {
        let mut builder = TableBuilder::new(ui)
            .id_salt(("rm_attr_tbl_grid", layer_id))
            .striped(true)
            .resizable(true)
            .vscroll(true)
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .column(Column::initial(150.0).at_least(90.0).clip(true)) // Nome
            .column(Column::initial(85.0).at_least(65.0).clip(true)); // Geometria

        for _ in columns {
            builder = builder.column(Column::initial(115.0).at_least(75.0).clip(true));
        }
        builder = builder.column(Column::exact(96.0)); // Ações

        builder
            .header(24.0, |mut header| {
                header.col(|ui| {
                    self.sort_header_button(ui, strings::TABLE_COL_NAME, SortColumn::Name);
                });
                header.col(|ui| {
                    self.sort_header_button(ui, strings::TABLE_COL_GEOM, SortColumn::Geometry);
                });
                for col_name in columns {
                    header.col(|ui| {
                        self.sort_header_button(ui, col_name, SortColumn::Attr(col_name.clone()));
                        if ui
                            .small_button("×")
                            .on_hover_text(strings::TABLE_REMOVE_FIELD)
                            .clicked()
                        {
                            *pending_remove_field = Some(col_name.clone());
                        }
                    });
                }
                header.col(|ui| {
                    ui.label(RichText::new(" ").small());
                });
            })
            .body(|body| {
                body.rows(24.0, visible_indices.len(), |mut row| {
                    let feat = &features[visible_indices[row.index()]];
                    row.col(|ui| {
                        self.editable_cell(ui, feat, "__name__", &feat.name, pending_commit);
                    });
                    row.col(|ui| {
                        ui.label(
                            RichText::new(geom_label(feat.geometry_kind()))
                                .small()
                                .color(palette.muted),
                        );
                    });
                    for col_name in columns {
                        row.col(|ui| {
                            let val_text = feat
                                .attributes
                                .get(col_name)
                                .map_or_default(format_attr_value);
                            self.editable_cell(ui, feat, col_name, &val_text, pending_commit);
                        });
                    }
                    row.col(|ui| {
                        if ui
                            .small_button(icons::CROSSHAIR)
                            .on_hover_text(strings::TABLE_GOTO)
                            .clicked()
                        {
                            *action = TableAction::SelectAndZoomFeature {
                                layer_id,
                                feature_id: feat.id,
                            };
                        }
                        if ui
                            .small_button(icons::TRASH)
                            .on_hover_text(strings::TABLE_DELETE_ROW)
                            .clicked()
                        {
                            *pending_delete = Some(feat.id);
                        }
                    });
                });
            });
    }

    fn sort_header_button(&mut self, ui: &mut egui::Ui, label: &str, col: SortColumn) {
        let arrow = if self.sort_column == col {
            if self.sort_ascending { " ▲" } else { " ▼" }
        } else {
            ""
        };
        if ui
            .button(RichText::new(format!("{label}{arrow}")).small().strong())
            .clicked()
        {
            if self.sort_column == col {
                self.sort_ascending = !self.sort_ascending;
            } else {
                self.sort_column = col;
                self.sort_ascending = true;
            }
        }
    }

    fn editable_cell(
        &mut self,
        ui: &mut egui::Ui,
        feat: &Feature,
        field_key: &str,
        display_text: &str,
        pending_commit: &mut Option<(Feature, Feature)>,
    ) {
        let is_editing = self
            .editing_cell
            .as_ref()
            .is_some_and(|(fid, k)| *fid == feat.id && k == field_key);

        if is_editing {
            let edit = ui
                .add(TextEdit::singleline(&mut self.edit_buf).desired_width(ui.available_width()));
            edit.request_focus();
            let enter = ui.input(|i| i.key_pressed(Key::Enter));
            let esc = ui.input(|i| i.key_pressed(Key::Escape));
            if esc {
                self.editing_cell = None;
            } else if enter || edit.lost_focus() {
                let mut updated = feat.clone();
                if field_key == "__name__" {
                    let trimmed = self.edit_buf.trim();
                    if !trimmed.is_empty() {
                        trimmed.clone_into(&mut updated.name);
                    }
                } else if self.edit_buf.trim().is_empty() {
                    updated.attributes.remove(field_key);
                } else {
                    updated
                        .attributes
                        .insert(field_key.to_owned(), parse_attr_value(&self.edit_buf));
                }
                if updated != *feat {
                    *pending_commit = Some((feat.clone(), updated));
                }
                self.editing_cell = None;
            }
        } else {
            let text = if display_text.is_empty() {
                "—"
            } else {
                display_text
            };
            if ui
                .selectable_label(false, RichText::new(text).small())
                .clicked()
            {
                self.editing_cell = Some((feat.id, field_key.to_owned()));
                display_text.clone_into(&mut self.edit_buf);
            }
        }
    }
}

fn apply_table_mutations(
    layer_id: LayerId,
    pending_commit: Option<(Feature, Feature)>,
    pending_delete: Option<FeatureId>,
    pending_remove_field: Option<String>,
    workspace: &mut WorkspaceState,
    history: &mut CommandHistory,
) {
    if let Some((before, after)) = pending_commit {
        history.execute(
            WorkspaceCommand::UpdateFeature {
                layer_id,
                feature_id: before.id,
                before: Box::new(before),
                after: Box::new(after),
            },
            workspace,
        );
    }
    if let Some(fid) = pending_delete
        && let Some(cmd) = WorkspaceCommand::delete_feature(workspace, layer_id, fid)
    {
        history.execute(cmd, workspace);
    }
    if let Some(field_name) = pending_remove_field
        && let Some(cmd) = WorkspaceCommand::remove_attribute_field(workspace, layer_id, field_name)
    {
        history.execute(cmd, workspace);
    }
}

fn collect_attribute_columns(features: &[Feature]) -> Vec<String> {
    let mut keys = BTreeSet::new();
    for feat in features {
        for key in feat.attributes.keys() {
            keys.insert(key.clone());
        }
    }
    keys.into_iter().collect()
}

fn format_attr_value(val: &AttrValue) -> String {
    match val {
        AttrValue::Text(s) => s.clone(),
        AttrValue::Int(i) => i.to_string(),
        AttrValue::Float(f) => {
            let raw = format!("{f:.6}");
            let trimmed = raw.trim_end_matches('0').trim_end_matches('.');
            if trimmed == "-0" || trimmed.is_empty() {
                "0".to_owned()
            } else {
                trimmed.to_owned()
            }
        }
        AttrValue::Bool(b) => (if *b { "true" } else { "false" }).to_owned(),
        AttrValue::Null => String::new(),
    }
}

fn parse_attr_value(raw: &str) -> AttrValue {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return AttrValue::Null;
    }
    if trimmed.eq_ignore_ascii_case("true") {
        return AttrValue::Bool(true);
    }
    if trimmed.eq_ignore_ascii_case("false") {
        return AttrValue::Bool(false);
    }
    if let Ok(i) = trimmed.parse::<i64>() {
        return AttrValue::Int(i);
    }
    if let Ok(f) = trimmed.replace(',', ".").parse::<f64>() {
        return AttrValue::Float(f);
    }
    AttrValue::Text(raw.to_owned())
}

fn compare_features(a: &Feature, b: &Feature, col: &SortColumn) -> std::cmp::Ordering {
    match col {
        SortColumn::RowOrder => std::cmp::Ordering::Equal,
        SortColumn::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        SortColumn::Geometry => geom_label(a.geometry_kind()).cmp(geom_label(b.geometry_kind())),
        SortColumn::Attr(key) => {
            let va = a.attributes.get(key);
            let vb = b.attributes.get(key);
            match (va, vb) {
                (Some(AttrValue::Int(ia)), Some(AttrValue::Int(ib))) => ia.cmp(ib),
                (Some(AttrValue::Float(fa)), Some(AttrValue::Float(fb))) => fa.total_cmp(fb),
                _ => {
                    let sa = va.map_or_default(format_attr_value).to_lowercase();
                    let sb = vb.map_or_default(format_attr_value).to_lowercase();
                    sa.cmp(&sb)
                }
            }
        }
    }
}

const fn geom_label(kind: GeometryKind) -> &'static str {
    match kind {
        GeometryKind::Point => "Ponto",
        GeometryKind::Line => "Linha",
        GeometryKind::Polygon => "Polígono",
        GeometryKind::Mixed => "Misto",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formata_floats_com_precisao_de_coordenadas_e_altitude() {
        assert_eq!(
            format_attr_value(&AttrValue::Float(-23.550_520)),
            "-23.55052"
        );
        assert_eq!(
            format_attr_value(&AttrValue::Float(-46.633_308)),
            "-46.633308"
        );
        assert_eq!(format_attr_value(&AttrValue::Float(760.4)), "760.4");
        assert_eq!(format_attr_value(&AttrValue::Float(760.0)), "760");
        assert_eq!(format_attr_value(&AttrValue::Float(-0.0)), "0");
        assert_eq!(format_attr_value(&AttrValue::Null), "");
    }
}
