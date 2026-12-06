//! Interface de configuração de simbologia temática (`Simples`, `Categorizada`, `Graduada`)
//! e rótulos de camadas no painel "Meus Lugares".

use crate::strings;
use crate::theme::Palette;
use egui::{
    CollapsingHeader, Color32, ComboBox, CornerRadius, Frame, Margin, RichText, Stroke, TextEdit,
};
use egui_phosphor::regular as icons;
use rm_core::symbology::feature_numeric_value;
use rm_core::{
    ClassificationMethod, ColorRamp, ColorRgba, CommandHistory, LABEL_FIELD_NAME, LabelConfig,
    LayerId, Symbology, VectorLayer, WorkspaceCommand, WorkspaceState, classify_categorized,
    classify_graduated,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SymbologyMode {
    Single,
    Categorized,
    Graduated,
}

impl SymbologyMode {
    const ALL: [Self; 3] = [Self::Single, Self::Categorized, Self::Graduated];

    const fn from_symbology(sym: &Symbology) -> Self {
        match sym {
            Symbology::Single => Self::Single,
            Symbology::Categorized { .. } => Self::Categorized,
            Symbology::Graduated { .. } => Self::Graduated,
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Single => strings::SYMBOLOGY_MODE_SINGLE,
            Self::Categorized => strings::SYMBOLOGY_MODE_CATEGORIZED,
            Self::Graduated => strings::SYMBOLOGY_MODE_GRADUATED,
        }
    }
}

/// Desenha os controles de simbologia temática e rótulos para `layer_id`.
pub fn draw_layer_symbology_and_labels(
    ui: &mut egui::Ui,
    palette: &Palette,
    workspace: &mut WorkspaceState,
    history: &mut CommandHistory,
    layer_id: LayerId,
) {
    let Some(layer) = workspace.layers.get(&layer_id).cloned() else {
        return;
    };

    ui.add_space(6.0);
    Frame::new()
        .fill(palette.faint)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            draw_symbology_section(ui, palette, workspace, history, &layer);
        });

    ui.add_space(6.0);
    Frame::new()
        .fill(palette.faint)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            draw_labeling_section(ui, workspace, history, &layer);
        });
}

fn draw_symbology_section(
    ui: &mut egui::Ui,
    palette: &Palette,
    workspace: &mut WorkspaceState,
    history: &mut CommandHistory,
    layer: &VectorLayer,
) {
    let layer_id = layer.id;
    CollapsingHeader::new(RichText::new(strings::SYMBOLOGY_SECTION).small().strong())
        .id_salt(("rm_symbology_hdr", layer_id))
        .default_open(true)
        .show(ui, |ui| {
            let current_mode = SymbologyMode::from_symbology(&layer.symbology);
            let mut next_mode = current_mode;

            ui.horizontal(|ui| {
                for mode in SymbologyMode::ALL {
                    ui.selectable_value(&mut next_mode, mode, RichText::new(mode.label()).small());
                }
            });

            if next_mode != current_mode {
                let new_sym = build_initial_symbology(layer, next_mode);
                history.execute(
                    WorkspaceCommand::SetLayerSymbology {
                        layer_id,
                        old: layer.symbology.clone(),
                        new: new_sym,
                    },
                    workspace,
                );
                return;
            }

            match &layer.symbology {
                Symbology::Single => {}
                Symbology::Categorized {
                    field,
                    categories,
                    default_style,
                } => {
                    draw_categorized_editor(
                        ui,
                        palette,
                        workspace,
                        history,
                        layer,
                        field,
                        categories,
                        *default_style,
                    );
                }
                Symbology::Graduated {
                    field,
                    method,
                    ramp,
                    classes,
                    default_style,
                } => {
                    draw_graduated_editor(
                        ui,
                        palette,
                        workspace,
                        history,
                        layer,
                        field,
                        *method,
                        *ramp,
                        classes,
                        *default_style,
                    );
                }
            }
        });
}

fn build_initial_symbology(layer: &VectorLayer, mode: SymbologyMode) -> Symbology {
    let attr_keys = layer.attribute_keys();
    match mode {
        SymbologyMode::Single => Symbology::Single,
        SymbologyMode::Categorized => {
            let field = attr_keys
                .first()
                .cloned()
                .unwrap_or_else(|| LABEL_FIELD_NAME.to_owned());
            let categories = classify_categorized(layer, &field);
            Symbology::Categorized {
                field,
                categories,
                default_style: layer.style,
            }
        }
        SymbologyMode::Graduated => {
            let field = first_numeric_field(layer, &attr_keys)
                .or_else(|| attr_keys.first().cloned())
                .unwrap_or_default();
            let classes = if field.is_empty() {
                Vec::new()
            } else {
                classify_graduated(
                    layer,
                    &field,
                    ClassificationMethod::Jenks,
                    5,
                    ColorRamp::Viridis,
                    layer.style,
                )
            };
            Symbology::Graduated {
                field,
                method: ClassificationMethod::Jenks,
                ramp: ColorRamp::Viridis,
                classes,
                default_style: layer.style,
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_categorized_editor(
    ui: &mut egui::Ui,
    palette: &Palette,
    workspace: &mut WorkspaceState,
    history: &mut CommandHistory,
    layer: &VectorLayer,
    field: &str,
    categories: &[rm_core::CategoryRule],
    default_style: rm_core::LayerStyle,
) {
    let attr_keys = layer.attribute_keys();
    let mut new_field = field.to_owned();
    let mut new_categories = categories.to_vec();
    let mut changed = false;

    ui.horizontal(|ui| {
        ui.label(RichText::new(strings::SYMBOLOGY_FIELD).small());
        ComboBox::from_id_salt(("rm_cat_field", layer.id))
            .selected_text(field_display_name(&new_field))
            .width(135.0)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_value(
                        &mut new_field,
                        LABEL_FIELD_NAME.to_owned(),
                        strings::SYMBOLOGY_FIELD_FEATURE_NAME,
                    )
                    .changed()
                {
                    changed = true;
                }
                for key in &attr_keys {
                    if ui
                        .selectable_value(&mut new_field, key.clone(), key)
                        .changed()
                    {
                        changed = true;
                    }
                }
            });
    });

    if ui
        .button(format!(
            "{} {}",
            icons::PALETTE,
            strings::SYMBOLOGY_CLASSIFY
        ))
        .clicked()
    {
        new_categories = classify_categorized(layer, &new_field);
        changed = true;
    }

    if new_categories.is_empty() {
        ui.label(
            RichText::new(strings::SYMBOLOGY_NO_CATEGORIES)
                .small()
                .color(palette.muted),
        );
    } else {
        ui.add_space(4.0);
        ui.label(
            RichText::new(format!(
                "{} ({})",
                strings::SYMBOLOGY_LEGEND,
                new_categories.len()
            ))
            .small()
            .strong(),
        );
        for (idx, rule) in new_categories.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                let _ = idx;
                changed |= edit_rgba_color(ui, &mut rule.style.stroke_color);
                changed |= edit_rgba_color(ui, &mut rule.style.fill_color);
                changed |= edit_rgba_color(ui, &mut rule.style.point_color);
                let edit = ui.add(
                    TextEdit::singleline(&mut rule.label)
                        .desired_width(110.0)
                        .font(egui::TextStyle::Small),
                );
                if edit.changed() {
                    changed = true;
                }
            });
        }
    }

    if changed {
        history.execute(
            WorkspaceCommand::SetLayerSymbology {
                layer_id: layer.id,
                old: layer.symbology.clone(),
                new: Symbology::Categorized {
                    field: new_field,
                    categories: new_categories,
                    default_style,
                },
            },
            workspace,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_graduated_editor(
    ui: &mut egui::Ui,
    palette: &Palette,
    workspace: &mut WorkspaceState,
    history: &mut CommandHistory,
    layer: &VectorLayer,
    field: &str,
    method: ClassificationMethod,
    ramp: ColorRamp,
    classes: &[rm_core::GraduatedClass],
    default_style: rm_core::LayerStyle,
) {
    let attr_keys = layer.attribute_keys();
    if attr_keys.is_empty() {
        ui.label(
            RichText::new(strings::SYMBOLOGY_NO_FIELDS)
                .small()
                .color(palette.muted),
        );
        return;
    }

    let mut new_field = field.to_owned();
    let mut new_method = method;
    let mut new_ramp = ramp;
    let mut new_classes = classes.to_vec();
    let mut changed = draw_graduated_controls(
        ui,
        layer,
        &attr_keys,
        &mut new_field,
        &mut new_method,
        &mut new_ramp,
        &mut new_classes,
    );

    changed |= draw_graduated_legend(ui, palette, &mut new_classes);

    if changed {
        history.execute(
            WorkspaceCommand::SetLayerSymbology {
                layer_id: layer.id,
                old: layer.symbology.clone(),
                new: Symbology::Graduated {
                    field: new_field,
                    method: new_method,
                    ramp: new_ramp,
                    classes: new_classes,
                    default_style,
                },
            },
            workspace,
        );
    }
}

fn draw_graduated_controls(
    ui: &mut egui::Ui,
    layer: &VectorLayer,
    attr_keys: &[String],
    new_field: &mut String,
    new_method: &mut ClassificationMethod,
    new_ramp: &mut ColorRamp,
    new_classes: &mut Vec<rm_core::GraduatedClass>,
) -> bool {
    let mut changed = false;
    let count_id = ui.make_persistent_id(("rm_grad_k", layer.id));
    let initial_k = if new_classes.len() >= 2 {
        new_classes.len().clamp(2, 9)
    } else {
        5
    };
    let mut num_classes = ui.data_mut(|d| *d.get_temp_mut_or(count_id, initial_k));

    ui.horizontal(|ui| {
        ui.label(RichText::new(strings::SYMBOLOGY_FIELD).small());
        ComboBox::from_id_salt(("rm_grad_field", layer.id))
            .selected_text(if new_field.is_empty() {
                "—"
            } else {
                new_field.as_str()
            })
            .width(135.0)
            .show_ui(ui, |ui| {
                for key in attr_keys {
                    if ui.selectable_value(new_field, key.clone(), key).changed() {
                        changed = true;
                    }
                }
            });
    });

    ui.horizontal(|ui| {
        ui.label(RichText::new(strings::SYMBOLOGY_METHOD).small());
        ComboBox::from_id_salt(("rm_grad_method", layer.id))
            .selected_text(new_method.label())
            .width(155.0)
            .show_ui(ui, |ui| {
                for m in ClassificationMethod::ALL {
                    if ui.selectable_value(new_method, m, m.label()).changed() {
                        changed = true;
                    }
                }
            });
    });

    ui.horizontal(|ui| {
        ui.label(RichText::new(strings::SYMBOLOGY_RAMP).small());
        ComboBox::from_id_salt(("rm_grad_ramp", layer.id))
            .selected_text(new_ramp.label())
            .width(145.0)
            .show_ui(ui, |ui| {
                for r in ColorRamp::ALL {
                    if ui.selectable_value(new_ramp, r, r.label()).changed() {
                        changed = true;
                    }
                }
            });
    });

    ui.horizontal(|ui| {
        ui.label(RichText::new(strings::SYMBOLOGY_CLASSES).small());
        let mut k_u8 = u8::try_from(num_classes.clamp(2, 9)).unwrap_or(5);
        if ui.add(egui::Slider::new(&mut k_u8, 2..=9)).changed() {
            num_classes = usize::from(k_u8);
            ui.data_mut(|d| d.insert_temp(count_id, num_classes));
        }
    });

    if ui
        .button(format!(
            "{} {}",
            icons::PALETTE,
            strings::SYMBOLOGY_CLASSIFY
        ))
        .clicked()
        && !new_field.is_empty()
    {
        *new_classes = classify_graduated(
            layer,
            new_field,
            *new_method,
            num_classes,
            *new_ramp,
            layer.style,
        );
        changed = true;
    }

    changed
}

fn draw_graduated_legend(
    ui: &mut egui::Ui,
    palette: &Palette,
    classes: &mut [rm_core::GraduatedClass],
) -> bool {
    if classes.is_empty() {
        ui.label(
            RichText::new(strings::SYMBOLOGY_NO_GRADUATED)
                .small()
                .color(palette.muted),
        );
        return false;
    }

    let mut changed = false;
    ui.add_space(4.0);
    ui.label(
        RichText::new(format!("{} ({})", strings::SYMBOLOGY_LEGEND, classes.len()))
            .small()
            .strong(),
    );
    for cls in classes {
        ui.horizontal(|ui| {
            changed |= edit_rgba_color(ui, &mut cls.style.stroke_color);
            changed |= edit_rgba_color(ui, &mut cls.style.fill_color);
            changed |= edit_rgba_color(ui, &mut cls.style.point_color);
            let edit = ui.add(
                TextEdit::singleline(&mut cls.label)
                    .desired_width(110.0)
                    .font(egui::TextStyle::Small),
            );
            if edit.changed() {
                changed = true;
            }
        });
    }
    changed
}

fn draw_labeling_section(
    ui: &mut egui::Ui,
    workspace: &mut WorkspaceState,
    history: &mut CommandHistory,
    layer: &VectorLayer,
) {
    let layer_id = layer.id;
    let attr_keys = layer.attribute_keys();
    let mut cfg: LabelConfig = layer.labeling.clone();
    let mut changed = false;

    CollapsingHeader::new(RichText::new(strings::LABELS_SECTION).small().strong())
        .id_salt(("rm_labels_hdr", layer_id))
        .default_open(layer.labeling.enabled)
        .show(ui, |ui| {
            changed |= ui
                .checkbox(&mut cfg.enabled, strings::LABELS_ENABLE)
                .changed();

            ui.horizontal(|ui| {
                ui.label(RichText::new(strings::LABELS_FIELD).small());
                ComboBox::from_id_salt(("rm_label_field", layer_id))
                    .selected_text(field_display_name(&cfg.field))
                    .width(135.0)
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_value(
                                &mut cfg.field,
                                LABEL_FIELD_NAME.to_owned(),
                                strings::SYMBOLOGY_FIELD_FEATURE_NAME,
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        for key in &attr_keys {
                            if ui
                                .selectable_value(&mut cfg.field, key.clone(), key)
                                .changed()
                            {
                                changed = true;
                            }
                        }
                    });
            });

            ui.horizontal(|ui| {
                ui.label(RichText::new(strings::LABELS_SIZE).small());
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut cfg.font_size_px)
                            .range(9.0..=24.0)
                            .speed(0.2)
                            .suffix(" px"),
                    )
                    .changed();
                ui.label(RichText::new(strings::LABELS_MIN_ZOOM).small());
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut cfg.min_zoom)
                            .range(0.0..=20.0)
                            .speed(0.2),
                    )
                    .changed();
            });

            ui.horizontal(|ui| {
                ui.label(RichText::new(strings::LABELS_TEXT_COLOR).small());
                changed |= edit_rgba_color(ui, &mut cfg.text_color);
                ui.label(RichText::new(strings::LABELS_HALO_COLOR).small());
                changed |= edit_rgba_color(ui, &mut cfg.halo_color);
            });
        });

    if changed && cfg != layer.labeling {
        history.execute(
            WorkspaceCommand::SetLayerLabeling {
                layer_id,
                old: layer.labeling.clone(),
                new: cfg,
            },
            workspace,
        );
    }
}

fn first_numeric_field(layer: &VectorLayer, keys: &[String]) -> Option<String> {
    keys.iter()
        .find(|key| {
            layer
                .features
                .iter()
                .any(|feat| feature_numeric_value(feat, key).is_some())
        })
        .cloned()
}

fn field_display_name(field: &str) -> &str {
    if field == LABEL_FIELD_NAME {
        strings::SYMBOLOGY_FIELD_FEATURE_NAME
    } else if field.is_empty() {
        "—"
    } else {
        field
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
