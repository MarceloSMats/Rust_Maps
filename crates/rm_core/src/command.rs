//! Padrão Comando para edição da árvore/camadas com Desfazer/Refazer e controle de autosave.

use crate::ids::{FeatureId, LayerId, NodeId};
use crate::model::{
    AttrValue, Feature, FeatureLabelOverride, Folder, TreeNode, TreeNodeKind, VectorLayer,
    WorkspaceState,
};
use crate::style::LayerStyle;
use crate::symbology::{LabelConfig, Symbology};

/// Instantâneo de uma subárvore removida para permitir restauração exata no Desfazer.
#[derive(Debug, Clone, PartialEq)]
pub struct SubtreeSnapshot {
    pub root_id: NodeId,
    pub parent: Option<NodeId>,
    pub index: usize,
    pub nodes: Vec<TreeNode>,
    pub layers: Vec<VectorLayer>,
}

/// Ações reversíveis sobre "Meus Lugares".
#[derive(Debug, Clone, PartialEq)]
pub enum WorkspaceCommand {
    CreateFolder {
        node_id: NodeId,
        parent: Option<NodeId>,
        index: usize,
        name: String,
    },
    CreateLayer {
        node_id: NodeId,
        parent: Option<NodeId>,
        index: usize,
        layer: VectorLayer,
    },
    RenameNode {
        node_id: NodeId,
        old_name: String,
        new_name: String,
    },
    SetNodeVisible {
        node_id: NodeId,
        old_visible: bool,
        new_visible: bool,
    },
    SetLayerOpacity {
        layer_id: LayerId,
        old_opacity: f32,
        new_opacity: f32,
    },
    SetLayerStyle {
        layer_id: LayerId,
        old_style: LayerStyle,
        new_style: LayerStyle,
    },
    SetLayerSymbology {
        layer_id: LayerId,
        old: Symbology,
        new: Symbology,
    },
    SetLayerLabeling {
        layer_id: LayerId,
        old: LabelConfig,
        new: LabelConfig,
    },
    SetFeaturesStyle {
        layer_id: LayerId,
        feature_ids: Vec<FeatureId>,
        old_styles: Vec<(FeatureId, Option<LayerStyle>)>,
        new_style: Option<LayerStyle>,
    },
    SetFeaturesLabelOverride {
        layer_id: LayerId,
        feature_ids: Vec<FeatureId>,
        old_overrides: Vec<(FeatureId, Option<FeatureLabelOverride>)>,
        new_override: Option<FeatureLabelOverride>,
    },
    MoveNode {
        node_id: NodeId,
        old_parent: Option<NodeId>,
        old_index: usize,
        new_parent: Option<NodeId>,
        new_index: usize,
    },
    GroupNodesInFolder {
        folder_id: NodeId,
        folder_name: String,
        target_id: NodeId,
        target_parent: Option<NodeId>,
        target_index: usize,
        dragged_id: NodeId,
        dragged_parent: Option<NodeId>,
        dragged_index: usize,
    },
    GroupNewLayerInFolder {
        folder_id: NodeId,
        folder_name: String,
        target_id: NodeId,
        target_parent: Option<NodeId>,
        target_index: usize,
        new_node_id: NodeId,
        layer: VectorLayer,
    },
    DeleteNode {
        snapshot: SubtreeSnapshot,
    },
    AddFeature {
        layer_id: LayerId,
        feature: Feature,
    },
    UpdateFeature {
        layer_id: LayerId,
        feature_id: FeatureId,
        before: Box<Feature>,
        after: Box<Feature>,
    },
    DeleteFeature {
        layer_id: LayerId,
        index: usize,
        feature: Box<Feature>,
    },
    AddAttributeField {
        layer_id: LayerId,
        field_name: String,
        default_value: AttrValue,
        existing_features: Vec<FeatureId>,
    },
    RemoveAttributeField {
        layer_id: LayerId,
        field_name: String,
        removed: Vec<(FeatureId, AttrValue)>,
    },
    ImportSubtree {
        snapshot: SubtreeSnapshot,
    },
}

impl WorkspaceCommand {
    /// Cria comando para excluir uma feição preservando índice original e dados para Desfazer.
    #[must_use]
    pub fn delete_feature(
        state: &WorkspaceState,
        layer_id: LayerId,
        feature_id: FeatureId,
    ) -> Option<Self> {
        let layer = state.layers.get(&layer_id)?;
        let (index, feature) = layer
            .features
            .iter()
            .enumerate()
            .find(|(_, f)| f.id == feature_id)?;
        Some(Self::DeleteFeature {
            layer_id,
            index,
            feature: Box::new(feature.clone()),
        })
    }

    /// Cria comando para adicionar campo de atributo às feições que ainda não o possuem.
    #[must_use]
    pub fn add_attribute_field(
        state: &WorkspaceState,
        layer_id: LayerId,
        field_name: impl Into<String>,
        default_value: AttrValue,
    ) -> Option<Self> {
        let field_name = field_name.into();
        let layer = state.layers.get(&layer_id)?;
        let existing_features = layer
            .features
            .iter()
            .filter(|f| f.attributes.contains_key(&field_name))
            .map(|f| f.id)
            .collect();
        Some(Self::AddAttributeField {
            layer_id,
            field_name,
            default_value,
            existing_features,
        })
    }

    /// Cria comando para remover um campo de atributo preservando os valores antigos para Desfazer.
    #[must_use]
    pub fn remove_attribute_field(
        state: &WorkspaceState,
        layer_id: LayerId,
        field_name: impl Into<String>,
    ) -> Option<Self> {
        let field_name = field_name.into();
        let layer = state.layers.get(&layer_id)?;
        let removed = layer
            .features
            .iter()
            .filter_map(|f| {
                f.attributes
                    .get(&field_name)
                    .cloned()
                    .map(|val| (f.id, val))
            })
            .collect();
        Some(Self::RemoveAttributeField {
            layer_id,
            field_name,
            removed,
        })
    }

    /// Cria comando para definir o estilo de múltiplas feições de uma vez.
    #[must_use]
    pub fn set_features_style(
        state: &WorkspaceState,
        layer_id: LayerId,
        feature_ids: &[FeatureId],
        new_style: Option<LayerStyle>,
    ) -> Option<Self> {
        let layer = state.layers.get(&layer_id)?;
        let old_styles: Vec<(FeatureId, Option<LayerStyle>)> = feature_ids
            .iter()
            .filter_map(|fid| {
                layer
                    .features
                    .iter()
                    .find(|f| f.id == *fid)
                    .map(|f| (*fid, f.style_override))
            })
            .collect();
        if old_styles.is_empty() {
            return None;
        }
        Some(Self::SetFeaturesStyle {
            layer_id,
            feature_ids: feature_ids.to_vec(),
            old_styles,
            new_style,
        })
    }

    /// Cria comando para definir o `label_override` de múltiplas feições de uma vez.
    #[must_use]
    pub fn set_features_label_override(
        state: &WorkspaceState,
        layer_id: LayerId,
        feature_ids: &[FeatureId],
        new_override: &Option<FeatureLabelOverride>,
    ) -> Option<Self> {
        let layer = state.layers.get(&layer_id)?;
        let old_overrides: Vec<(FeatureId, Option<FeatureLabelOverride>)> = feature_ids
            .iter()
            .filter_map(|fid| {
                layer
                    .features
                    .iter()
                    .find(|f| f.id == *fid)
                    .map(|f| (*fid, f.label_override.clone()))
            })
            .collect();
        if old_overrides.is_empty() {
            return None;
        }
        Some(Self::SetFeaturesLabelOverride {
            layer_id,
            feature_ids: feature_ids.to_vec(),
            old_overrides,
            new_override: new_override.clone(),
        })
    }

    /// Cria comando atômico para agrupar `target_id` e `dragged_id` dentro de uma nova pasta
    /// inserida na posição de `target_id`. Retorna `None` se os nós forem inválidos, iguais ou
    /// formarem ciclo de ancestralidade.
    #[must_use]
    pub fn group_nodes_in_folder(
        state: &WorkspaceState,
        dragged_id: NodeId,
        target_id: NodeId,
        folder_id: NodeId,
        folder_name: impl Into<String>,
    ) -> Option<Self> {
        if dragged_id == target_id {
            return None;
        }
        let target_node = state.nodes.get(&target_id)?;
        let dragged_node = state.nodes.get(&dragged_id)?;
        if state.is_descendant(target_id, dragged_id) || state.is_descendant(dragged_id, target_id)
        {
            return None;
        }
        let target_parent = target_node.parent;
        let dragged_parent = dragged_node.parent;
        let target_index = state
            .children_of(target_parent)
            .iter()
            .position(|&id| id == target_id)?;
        let dragged_index = state
            .children_of(dragged_parent)
            .iter()
            .position(|&id| id == dragged_id)?;

        Some(Self::GroupNodesInFolder {
            folder_id,
            folder_name: folder_name.into(),
            target_id,
            target_parent,
            target_index,
            dragged_id,
            dragged_parent,
            dragged_index,
        })
    }

    /// Cria comando atômico para agrupar uma camada existente (`target_id`) com uma nova camada
    /// dentro de uma nova pasta inserida na posição original de `target_id`. Retorna `None` se
    /// `target_id` não existir ou não for uma camada.
    #[must_use]
    pub fn group_new_layer_in_folder(
        state: &WorkspaceState,
        target_id: NodeId,
        folder_id: NodeId,
        folder_name: impl Into<String>,
        new_node_id: NodeId,
        layer: VectorLayer,
    ) -> Option<Self> {
        let target_node = state.nodes.get(&target_id)?;
        if !matches!(target_node.kind, TreeNodeKind::Layer(_)) {
            return None;
        }
        let target_parent = target_node.parent;
        let target_index = state
            .children_of(target_parent)
            .iter()
            .position(|&id| id == target_id)?;

        Some(Self::GroupNewLayerInFolder {
            folder_id,
            folder_name: folder_name.into(),
            target_id,
            target_parent,
            target_index,
            new_node_id,
            layer,
        })
    }

    /// Cria comando `MoveNode` ajustando `raw_insert_index` quando o nó permanece no mesmo pai.
    /// Retorna `None` se o movimento for inválido, formar ciclo ou não alterar a posição.
    #[must_use]
    pub fn move_node_to_slot(
        state: &WorkspaceState,
        node_id: NodeId,
        new_parent: Option<NodeId>,
        raw_insert_index: usize,
    ) -> Option<Self> {
        let node = state.nodes.get(&node_id)?;
        if let Some(target_folder) = new_parent {
            if state.is_descendant(target_folder, node_id) {
                return None;
            }
            let is_folder = matches!(
                state.nodes.get(&target_folder),
                Some(TreeNode {
                    kind: TreeNodeKind::Folder(_),
                    ..
                })
            );
            if !is_folder {
                return None;
            }
        }

        let old_parent = node.parent;
        let old_index = state
            .children_of(old_parent)
            .iter()
            .position(|&id| id == node_id)?;
        let clamped_raw = raw_insert_index.min(state.children_of(new_parent).len());
        let new_index = if old_parent == new_parent && old_index < clamped_raw {
            clamped_raw - 1
        } else {
            clamped_raw
        };

        if old_parent == new_parent && old_index == new_index {
            return None;
        }

        Some(Self::MoveNode {
            node_id,
            old_parent,
            old_index,
            new_parent,
            new_index,
        })
    }

    /// Captura um instantâneo da subárvore iniciada em `node_id` antes de excluí-la.
    #[must_use]
    pub fn snapshot_subtree(state: &WorkspaceState, node_id: NodeId) -> Option<SubtreeSnapshot> {
        let node = state.nodes.get(&node_id)?;
        let parent = node.parent;
        let siblings = state.children_of(parent);
        let index = siblings.iter().position(|&id| id == node_id)?;

        let mut nodes = Vec::new();
        let mut layers = Vec::new();
        collect_subtree(state, node_id, &mut nodes, &mut layers);

        Some(SubtreeSnapshot {
            root_id: node_id,
            parent,
            index,
            nodes,
            layers,
        })
    }

    /// Aplica o comando sobre `state`. Retorna `false` se o movimento for inválido (ex.: ciclo).
    #[allow(clippy::too_many_lines)]
    pub fn apply(&self, state: &mut WorkspaceState) -> bool {
        match self {
            Self::CreateFolder {
                node_id,
                parent,
                index,
                name,
            } => create_folder(state, *node_id, *parent, *index, name),
            Self::CreateLayer {
                node_id,
                parent,
                index,
                layer,
            } => create_layer(state, *node_id, *parent, *index, layer),
            Self::RenameNode {
                node_id, new_name, ..
            } => set_node_name(state, *node_id, new_name),
            Self::SetNodeVisible {
                node_id,
                new_visible,
                ..
            } => set_node_visible(state, *node_id, *new_visible),
            Self::SetLayerOpacity {
                layer_id,
                new_opacity,
                ..
            } => set_layer_opacity(state, *layer_id, *new_opacity),
            Self::SetLayerStyle {
                layer_id,
                new_style,
                ..
            } => set_layer_style(state, *layer_id, *new_style),
            Self::SetLayerSymbology { layer_id, new, .. } => {
                set_layer_symbology(state, *layer_id, new)
            }
            Self::SetLayerLabeling { layer_id, new, .. } => {
                set_layer_labeling(state, *layer_id, new)
            }
            Self::SetFeaturesStyle {
                layer_id,
                feature_ids,
                new_style,
                ..
            } => set_features_style(state, *layer_id, feature_ids, *new_style),
            Self::SetFeaturesLabelOverride {
                layer_id,
                feature_ids,
                new_override,
                ..
            } => set_features_label_override(state, *layer_id, feature_ids, new_override),
            Self::MoveNode {
                node_id,
                old_parent,
                new_parent,
                new_index,
                ..
            } => move_node(state, *node_id, *old_parent, *new_parent, *new_index),
            Self::GroupNodesInFolder {
                folder_id,
                folder_name,
                target_id,
                target_parent,
                dragged_id,
                dragged_parent,
                ..
            } => group_nodes_in_folder_apply(
                state,
                *folder_id,
                folder_name,
                *target_id,
                *target_parent,
                *dragged_id,
                *dragged_parent,
            ),
            Self::GroupNewLayerInFolder {
                folder_id,
                folder_name,
                target_id,
                target_parent,
                new_node_id,
                layer,
                ..
            } => group_new_layer_in_folder_apply(
                state,
                *folder_id,
                folder_name,
                *target_id,
                *target_parent,
                *new_node_id,
                layer,
            ),
            Self::DeleteNode { snapshot } => {
                remove_child(state, snapshot.parent, snapshot.root_id);
                for node in &snapshot.nodes {
                    state.nodes.remove(&node.id);
                }
                for layer in &snapshot.layers {
                    state.layers.remove(&layer.id);
                }
                true
            }
            Self::AddFeature { layer_id, feature } => {
                if let Some(layer) = state.layers.get_mut(layer_id) {
                    layer.features.push(feature.clone());
                    layer.bump_revision();
                    true
                } else {
                    false
                }
            }
            Self::UpdateFeature {
                layer_id,
                feature_id,
                after,
                ..
            } => replace_feature(state, *layer_id, *feature_id, after),
            Self::DeleteFeature {
                layer_id, feature, ..
            } => delete_feature_by_id(state, *layer_id, feature.id),
            Self::AddAttributeField {
                layer_id,
                field_name,
                default_value,
                ..
            } => add_attribute_to_layer(state, *layer_id, field_name, default_value),
            Self::RemoveAttributeField {
                layer_id,
                field_name,
                ..
            } => remove_attribute_from_layer(state, *layer_id, field_name),
            Self::ImportSubtree { snapshot } => {
                restore_subtree(state, snapshot);
                true
            }
        }
    }

    /// Reverte o comando sobre `state`.
    #[allow(clippy::too_many_lines)]
    pub fn revert(&self, state: &mut WorkspaceState) {
        match self {
            Self::CreateFolder {
                node_id, parent, ..
            } => {
                remove_child(state, *parent, *node_id);
                state.nodes.remove(node_id);
            }
            Self::CreateLayer {
                node_id,
                parent,
                layer,
                ..
            } => {
                remove_child(state, *parent, *node_id);
                state.nodes.remove(node_id);
                state.layers.remove(&layer.id);
            }
            Self::RenameNode {
                node_id, old_name, ..
            } => {
                set_node_name(state, *node_id, old_name);
            }
            Self::SetNodeVisible {
                node_id,
                old_visible,
                ..
            } => {
                set_node_visible(state, *node_id, *old_visible);
            }
            Self::SetLayerOpacity {
                layer_id,
                old_opacity,
                ..
            } => {
                set_layer_opacity(state, *layer_id, *old_opacity);
            }
            Self::SetLayerStyle {
                layer_id,
                old_style,
                ..
            } => {
                set_layer_style(state, *layer_id, *old_style);
            }
            Self::SetLayerSymbology { layer_id, old, .. } => {
                set_layer_symbology(state, *layer_id, old);
            }
            Self::SetLayerLabeling { layer_id, old, .. } => {
                set_layer_labeling(state, *layer_id, old);
            }
            Self::SetFeaturesStyle {
                layer_id,
                old_styles,
                ..
            } => {
                if let Some(layer) = state.layers.get_mut(layer_id) {
                    for (fid, old_style) in old_styles {
                        if let Some(feat) = layer.features.iter_mut().find(|f| f.id == *fid) {
                            feat.style_override = *old_style;
                        }
                    }
                    layer.bump_revision();
                }
            }
            Self::SetFeaturesLabelOverride {
                layer_id,
                old_overrides,
                ..
            } => {
                if let Some(layer) = state.layers.get_mut(layer_id) {
                    for (fid, old_override) in old_overrides {
                        if let Some(feat) = layer.features.iter_mut().find(|f| f.id == *fid) {
                            feat.label_override.clone_from(old_override);
                        }
                    }
                    layer.bump_revision();
                }
            }
            Self::MoveNode {
                node_id,
                old_parent,
                old_index,
                new_parent,
                ..
            } => {
                move_node(state, *node_id, *new_parent, *old_parent, *old_index);
            }
            Self::GroupNodesInFolder {
                folder_id,
                target_id,
                target_parent,
                target_index,
                dragged_id,
                dragged_parent,
                dragged_index,
                ..
            } => {
                group_nodes_in_folder_revert(
                    state,
                    *folder_id,
                    *target_id,
                    *target_parent,
                    *target_index,
                    *dragged_id,
                    *dragged_parent,
                    *dragged_index,
                );
            }
            Self::GroupNewLayerInFolder {
                folder_id,
                target_id,
                target_parent,
                target_index,
                new_node_id,
                layer,
                ..
            } => {
                group_new_layer_in_folder_revert(
                    state,
                    *folder_id,
                    *target_id,
                    *target_parent,
                    *target_index,
                    *new_node_id,
                    layer.id,
                );
            }
            Self::DeleteNode { snapshot } => {
                restore_subtree(state, snapshot);
            }
            Self::AddFeature { layer_id, feature } => {
                delete_feature_by_id(state, *layer_id, feature.id);
            }
            Self::UpdateFeature {
                layer_id,
                feature_id,
                before,
                ..
            } => {
                replace_feature(state, *layer_id, *feature_id, before);
            }
            Self::DeleteFeature {
                layer_id,
                index,
                feature,
            } => {
                insert_feature_at(state, *layer_id, *index, feature);
            }
            Self::AddAttributeField {
                layer_id,
                field_name,
                existing_features,
                ..
            } => {
                revert_added_attribute(state, *layer_id, field_name, existing_features);
            }
            Self::RemoveAttributeField {
                layer_id,
                field_name,
                removed,
            } => {
                restore_removed_attribute(state, *layer_id, field_name, removed);
            }
            Self::ImportSubtree { snapshot } => {
                remove_subtree(state, snapshot);
            }
        }
    }
}

fn restore_subtree(state: &mut WorkspaceState, snapshot: &SubtreeSnapshot) {
    for layer in &snapshot.layers {
        state.layers.insert(layer.id, layer.clone());
    }
    for node in &snapshot.nodes {
        state.nodes.insert(node.id, node.clone());
    }
    insert_child(state, snapshot.parent, snapshot.index, snapshot.root_id);
}

fn remove_subtree(state: &mut WorkspaceState, snapshot: &SubtreeSnapshot) {
    remove_child(state, snapshot.parent, snapshot.root_id);
    for node in &snapshot.nodes {
        state.nodes.remove(&node.id);
    }
    for layer in &snapshot.layers {
        state.layers.remove(&layer.id);
    }
}

/// Pilha de histórico de comandos (Desfazer / Refazer) com sinalizador de alteração pendente.
#[derive(Debug, Default)]
pub struct CommandHistory {
    undo_stack: Vec<WorkspaceCommand>,
    redo_stack: Vec<WorkspaceCommand>,
    dirty: bool,
}

impl CommandHistory {
    /// Executa um comando e, se bem-sucedido, empilha no histórico de Desfazer.
    pub fn execute(&mut self, cmd: WorkspaceCommand, state: &mut WorkspaceState) -> bool {
        if cmd.apply(state) {
            self.undo_stack.push(cmd);
            self.redo_stack.clear();
            self.dirty = true;
            true
        } else {
            false
        }
    }

    #[must_use]
    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    #[must_use]
    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// Desfaz o último comando executado.
    pub fn undo(&mut self, state: &mut WorkspaceState) -> bool {
        let Some(cmd) = self.undo_stack.pop() else {
            return false;
        };
        cmd.revert(state);
        self.redo_stack.push(cmd);
        self.dirty = true;
        true
    }

    /// Refaz o último comando desfeito.
    pub fn redo(&mut self, state: &mut WorkspaceState) -> bool {
        let Some(cmd) = self.redo_stack.pop() else {
            return false;
        };
        cmd.apply(state);
        self.undo_stack.push(cmd);
        self.dirty = true;
        true
    }

    /// Marca explicitamente que o estado mudou fora do histórico (ex.: alternância de expansão).
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// Consome e retorna `true` se há alterações ainda não salvas no banco.
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }
}

fn collect_subtree(
    state: &WorkspaceState,
    node_id: NodeId,
    nodes: &mut Vec<TreeNode>,
    layers: &mut Vec<VectorLayer>,
) {
    let Some(node) = state.nodes.get(&node_id) else {
        return;
    };
    nodes.push(node.clone());
    match &node.kind {
        TreeNodeKind::Folder(folder) => {
            for &child_id in &folder.children {
                collect_subtree(state, child_id, nodes, layers);
            }
        }
        TreeNodeKind::Layer(layer_id) => {
            if let Some(layer) = state.layers.get(layer_id) {
                layers.push(layer.clone());
            }
        }
    }
}

fn insert_child(state: &mut WorkspaceState, parent: Option<NodeId>, index: usize, child: NodeId) {
    let list = match parent {
        None => &mut state.root_children,
        Some(pid) => match state.nodes.get_mut(&pid) {
            Some(TreeNode {
                kind: TreeNodeKind::Folder(folder),
                ..
            }) => &mut folder.children,
            _ => return,
        },
    };
    let pos = index.min(list.len());
    list.insert(pos, child);
}

fn remove_child(state: &mut WorkspaceState, parent: Option<NodeId>, child: NodeId) {
    let list = match parent {
        None => &mut state.root_children,
        Some(pid) => match state.nodes.get_mut(&pid) {
            Some(TreeNode {
                kind: TreeNodeKind::Folder(folder),
                ..
            }) => &mut folder.children,
            _ => return,
        },
    };
    list.retain(|&id| id != child);
}

fn move_node(
    state: &mut WorkspaceState,
    node_id: NodeId,
    old_parent: Option<NodeId>,
    new_parent: Option<NodeId>,
    new_index: usize,
) -> bool {
    if let Some(target_folder) = new_parent {
        if state.is_descendant(target_folder, node_id) {
            return false;
        }
        let is_folder = matches!(
            state.nodes.get(&target_folder),
            Some(TreeNode {
                kind: TreeNodeKind::Folder(_),
                ..
            })
        );
        if !is_folder {
            return false;
        }
    }

    remove_child(state, old_parent, node_id);
    if let Some(node) = state.nodes.get_mut(&node_id) {
        node.parent = new_parent;
    } else {
        return false;
    }
    insert_child(state, new_parent, new_index, node_id);
    if new_parent != old_parent
        && let Some(target_folder) = new_parent
        && let Some(TreeNode {
            kind: TreeNodeKind::Folder(folder),
            ..
        }) = state.nodes.get_mut(&target_folder)
    {
        folder.expanded = true;
    }
    true
}

fn group_nodes_in_folder_apply(
    state: &mut WorkspaceState,
    folder_id: NodeId,
    folder_name: &str,
    target_id: NodeId,
    target_parent: Option<NodeId>,
    dragged_id: NodeId,
    dragged_parent: Option<NodeId>,
) -> bool {
    if dragged_id == target_id
        || !state.nodes.contains_key(&target_id)
        || !state.nodes.contains_key(&dragged_id)
        || state.is_descendant(target_id, dragged_id)
        || state.is_descendant(dragged_id, target_id)
        || !state.children_of(dragged_parent).contains(&dragged_id)
        || !state.children_of(target_parent).contains(&target_id)
    {
        return false;
    }

    remove_child(state, dragged_parent, dragged_id);
    let Some(pos) = state
        .children_of(target_parent)
        .iter()
        .position(|&id| id == target_id)
    else {
        return false;
    };
    remove_child(state, target_parent, target_id);

    state.nodes.insert(
        folder_id,
        TreeNode {
            id: folder_id,
            parent: target_parent,
            kind: TreeNodeKind::Folder(Folder {
                id: folder_id,
                name: folder_name.to_owned(),
                visible: true,
                expanded: true,
                children: vec![target_id, dragged_id],
            }),
        },
    );
    if let Some(target_node) = state.nodes.get_mut(&target_id) {
        target_node.parent = Some(folder_id);
    }
    if let Some(dragged_node) = state.nodes.get_mut(&dragged_id) {
        dragged_node.parent = Some(folder_id);
    }
    insert_child(state, target_parent, pos, folder_id);
    true
}

#[allow(clippy::too_many_arguments)]
fn group_nodes_in_folder_revert(
    state: &mut WorkspaceState,
    folder_id: NodeId,
    target_id: NodeId,
    target_parent: Option<NodeId>,
    target_index: usize,
    dragged_id: NodeId,
    dragged_parent: Option<NodeId>,
    dragged_index: usize,
) {
    remove_child(state, target_parent, folder_id);
    state.nodes.remove(&folder_id);

    if let Some(target_node) = state.nodes.get_mut(&target_id) {
        target_node.parent = target_parent;
    }
    if let Some(dragged_node) = state.nodes.get_mut(&dragged_id) {
        dragged_node.parent = dragged_parent;
    }

    if target_parent == dragged_parent && dragged_index < target_index {
        insert_child(state, dragged_parent, dragged_index, dragged_id);
        insert_child(state, target_parent, target_index, target_id);
    } else {
        insert_child(state, target_parent, target_index, target_id);
        insert_child(state, dragged_parent, dragged_index, dragged_id);
    }
}

fn group_new_layer_in_folder_apply(
    state: &mut WorkspaceState,
    folder_id: NodeId,
    folder_name: &str,
    target_id: NodeId,
    target_parent: Option<NodeId>,
    new_node_id: NodeId,
    layer: &VectorLayer,
) -> bool {
    let Some(target_node) = state.nodes.get(&target_id) else {
        return false;
    };
    if !matches!(target_node.kind, TreeNodeKind::Layer(_))
        || target_node.parent != target_parent
        || !state.children_of(target_parent).contains(&target_id)
    {
        return false;
    }

    let Some(pos) = state
        .children_of(target_parent)
        .iter()
        .position(|&id| id == target_id)
    else {
        return false;
    };
    remove_child(state, target_parent, target_id);

    let layer_id = layer.id;
    state.layers.insert(layer_id, layer.clone());
    state.nodes.insert(
        new_node_id,
        TreeNode {
            id: new_node_id,
            parent: Some(folder_id),
            kind: TreeNodeKind::Layer(layer_id),
        },
    );
    state.nodes.insert(
        folder_id,
        TreeNode {
            id: folder_id,
            parent: target_parent,
            kind: TreeNodeKind::Folder(Folder {
                id: folder_id,
                name: folder_name.to_owned(),
                visible: true,
                expanded: true,
                children: vec![target_id, new_node_id],
            }),
        },
    );
    if let Some(target_node) = state.nodes.get_mut(&target_id) {
        target_node.parent = Some(folder_id);
    }
    insert_child(state, target_parent, pos, folder_id);
    true
}

fn group_new_layer_in_folder_revert(
    state: &mut WorkspaceState,
    folder_id: NodeId,
    target_id: NodeId,
    target_parent: Option<NodeId>,
    target_index: usize,
    new_node_id: NodeId,
    layer_id: LayerId,
) {
    remove_child(state, target_parent, folder_id);
    state.nodes.remove(&folder_id);
    state.nodes.remove(&new_node_id);
    state.layers.remove(&layer_id);

    if let Some(target_node) = state.nodes.get_mut(&target_id) {
        target_node.parent = target_parent;
    }
    insert_child(state, target_parent, target_index, target_id);
}

fn create_folder(
    state: &mut WorkspaceState,
    node_id: NodeId,
    parent: Option<NodeId>,
    index: usize,
    name: &str,
) -> bool {
    let node = TreeNode {
        id: node_id,
        parent,
        kind: TreeNodeKind::Folder(Folder {
            id: node_id,
            name: name.to_owned(),
            visible: true,
            expanded: true,
            children: Vec::new(),
        }),
    };
    state.nodes.insert(node_id, node);
    insert_child(state, parent, index, node_id);
    true
}

fn create_layer(
    state: &mut WorkspaceState,
    node_id: NodeId,
    parent: Option<NodeId>,
    index: usize,
    layer: &VectorLayer,
) -> bool {
    let layer_id = layer.id;
    state.layers.insert(layer_id, layer.clone());
    state.nodes.insert(
        node_id,
        TreeNode {
            id: node_id,
            parent,
            kind: TreeNodeKind::Layer(layer_id),
        },
    );
    insert_child(state, parent, index, node_id);
    true
}

fn set_layer_opacity(state: &mut WorkspaceState, layer_id: LayerId, opacity: f32) -> bool {
    let Some(layer) = state.layers.get_mut(&layer_id) else {
        return false;
    };
    layer.opacity = opacity.clamp(0.0, 1.0);
    true
}

fn set_layer_style(state: &mut WorkspaceState, layer_id: LayerId, style: LayerStyle) -> bool {
    let Some(layer) = state.layers.get_mut(&layer_id) else {
        return false;
    };
    layer.style = style;
    layer.bump_revision();
    true
}

fn set_layer_symbology(
    state: &mut WorkspaceState,
    layer_id: LayerId,
    symbology: &Symbology,
) -> bool {
    let Some(layer) = state.layers.get_mut(&layer_id) else {
        return false;
    };
    layer.symbology = symbology.clone();
    layer.bump_revision();
    true
}

fn set_layer_labeling(
    state: &mut WorkspaceState,
    layer_id: LayerId,
    labeling: &LabelConfig,
) -> bool {
    let Some(layer) = state.layers.get_mut(&layer_id) else {
        return false;
    };
    layer.labeling = labeling.clone();
    layer.bump_revision();
    true
}

fn set_features_style(
    state: &mut WorkspaceState,
    layer_id: LayerId,
    feature_ids: &[FeatureId],
    new_style: Option<LayerStyle>,
) -> bool {
    let Some(layer) = state.layers.get_mut(&layer_id) else {
        return false;
    };
    for fid in feature_ids {
        if let Some(feat) = layer.features.iter_mut().find(|f| f.id == *fid) {
            feat.style_override = new_style;
        }
    }
    layer.bump_revision();
    true
}

#[allow(clippy::ref_option)]
fn set_features_label_override(
    state: &mut WorkspaceState,
    layer_id: LayerId,
    feature_ids: &[FeatureId],
    new_override: &Option<FeatureLabelOverride>,
) -> bool {
    let Some(layer) = state.layers.get_mut(&layer_id) else {
        return false;
    };
    for fid in feature_ids {
        if let Some(feat) = layer.features.iter_mut().find(|f| f.id == *fid) {
            feat.label_override.clone_from(new_override);
        }
    }
    layer.bump_revision();
    true
}

fn set_node_name(state: &mut WorkspaceState, node_id: NodeId, name: &str) -> bool {
    let Some(node) = state.nodes.get_mut(&node_id) else {
        return false;
    };
    match &mut node.kind {
        TreeNodeKind::Folder(folder) => {
            name.clone_into(&mut folder.name);
            true
        }
        TreeNodeKind::Layer(layer_id) => {
            if let Some(layer) = state.layers.get_mut(layer_id) {
                name.clone_into(&mut layer.name);
                true
            } else {
                false
            }
        }
    }
}

fn set_node_visible(state: &mut WorkspaceState, node_id: NodeId, visible: bool) -> bool {
    let Some(node) = state.nodes.get_mut(&node_id) else {
        return false;
    };
    match &mut node.kind {
        TreeNodeKind::Folder(folder) => {
            folder.visible = visible;
            true
        }
        TreeNodeKind::Layer(layer_id) => {
            if let Some(layer) = state.layers.get_mut(layer_id) {
                layer.visible = visible;
                true
            } else {
                false
            }
        }
    }
}

fn replace_feature(
    state: &mut WorkspaceState,
    layer_id: LayerId,
    feature_id: FeatureId,
    replacement: &Feature,
) -> bool {
    let Some(layer) = state.layers.get_mut(&layer_id) else {
        return false;
    };
    let Some(slot) = layer.features.iter_mut().find(|f| f.id == feature_id) else {
        return false;
    };
    *slot = replacement.clone();
    layer.bump_revision();
    true
}

fn delete_feature_by_id(
    state: &mut WorkspaceState,
    layer_id: LayerId,
    feature_id: FeatureId,
) -> bool {
    let Some(layer) = state.layers.get_mut(&layer_id) else {
        return false;
    };
    let before_len = layer.features.len();
    layer.features.retain(|f| f.id != feature_id);
    if layer.features.len() == before_len {
        return false;
    }
    layer.bump_revision();
    true
}

fn insert_feature_at(
    state: &mut WorkspaceState,
    layer_id: LayerId,
    index: usize,
    feature: &Feature,
) {
    let Some(layer) = state.layers.get_mut(&layer_id) else {
        return;
    };
    if layer.features.iter().any(|f| f.id == feature.id) {
        return;
    }
    let pos = index.min(layer.features.len());
    layer.features.insert(pos, feature.clone());
    layer.bump_revision();
}

fn add_attribute_to_layer(
    state: &mut WorkspaceState,
    layer_id: LayerId,
    field_name: &str,
    default_value: &AttrValue,
) -> bool {
    let Some(layer) = state.layers.get_mut(&layer_id) else {
        return false;
    };
    for feat in &mut layer.features {
        feat.attributes
            .entry(field_name.to_owned())
            .or_insert_with(|| default_value.clone());
    }
    layer.bump_revision();
    true
}

fn revert_added_attribute(
    state: &mut WorkspaceState,
    layer_id: LayerId,
    field_name: &str,
    existing_features: &[FeatureId],
) {
    let Some(layer) = state.layers.get_mut(&layer_id) else {
        return;
    };
    for feat in &mut layer.features {
        if !existing_features.contains(&feat.id) {
            feat.attributes.remove(field_name);
        }
    }
    layer.bump_revision();
}

fn remove_attribute_from_layer(
    state: &mut WorkspaceState,
    layer_id: LayerId,
    field_name: &str,
) -> bool {
    let Some(layer) = state.layers.get_mut(&layer_id) else {
        return false;
    };
    for feat in &mut layer.features {
        feat.attributes.remove(field_name);
    }
    layer.bump_revision();
    true
}

fn restore_removed_attribute(
    state: &mut WorkspaceState,
    layer_id: LayerId,
    field_name: &str,
    removed: &[(FeatureId, AttrValue)],
) {
    let Some(layer) = state.layers.get_mut(&layer_id) else {
        return;
    };
    for (fid, val) in removed {
        if let Some(feat) = layer.features.iter_mut().find(|f| f.id == *fid) {
            feat.attributes.insert(field_name.to_owned(), val.clone());
        }
    }
    layer.bump_revision();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add_layer(
        state: &mut WorkspaceState,
        history: &mut CommandHistory,
        parent: Option<NodeId>,
        index: usize,
        name: &str,
    ) -> NodeId {
        let nid = NodeId::new();
        let layer = VectorLayer::new_empty(name, LayerStyle::preset_for_index(0));
        assert!(history.execute(
            WorkspaceCommand::CreateLayer {
                node_id: nid,
                parent,
                index,
                layer,
            },
            state,
        ));
        nid
    }

    #[test]
    fn group_new_layer_in_folder_na_raiz_e_undo_redo() {
        let mut state = WorkspaceState::default();
        let mut history = CommandHistory::default();

        let a_node = add_layer(&mut state, &mut history, None, 0, "A");
        let b_node = add_layer(&mut state, &mut history, None, 1, "B");
        let c_node = add_layer(&mut state, &mut history, None, 2, "C");

        let folder_id = NodeId::new();
        let new_node = NodeId::new();
        let new_layer = VectorLayer::new_empty("Polígono 1", LayerStyle::preset_for_index(3));
        let new_layer_id = new_layer.id;

        let cmd = WorkspaceCommand::group_new_layer_in_folder(
            &state,
            b_node,
            folder_id,
            "Nova pasta",
            new_node,
            new_layer,
        )
        .expect("comando valido para camada na raiz");
        assert!(history.execute(cmd, &mut state));

        assert_eq!(state.root_children, vec![a_node, folder_id, c_node]);
        let folder_node = state.nodes.get(&folder_id).expect("pasta criada");
        assert_eq!(folder_node.parent, None);
        match &folder_node.kind {
            TreeNodeKind::Folder(folder) => {
                assert!(folder.expanded);
                assert_eq!(folder.name, "Nova pasta");
                assert_eq!(folder.children, vec![b_node, new_node]);
            }
            TreeNodeKind::Layer(_) => panic!("esperava pasta"),
        }
        assert_eq!(state.nodes[&b_node].parent, Some(folder_id));
        assert_eq!(state.nodes[&new_node].parent, Some(folder_id));
        assert!(state.layers.contains_key(&new_layer_id));

        assert!(history.undo(&mut state));
        assert_eq!(state.root_children, vec![a_node, b_node, c_node]);
        assert_eq!(state.nodes[&b_node].parent, None);
        assert!(!state.nodes.contains_key(&folder_id));
        assert!(!state.nodes.contains_key(&new_node));
        assert!(!state.layers.contains_key(&new_layer_id));

        assert!(history.redo(&mut state));
        assert_eq!(state.root_children, vec![a_node, folder_id, c_node]);
        assert_eq!(state.children_of(Some(folder_id)), &[b_node, new_node]);
        assert_eq!(state.nodes[&b_node].parent, Some(folder_id));
        assert_eq!(state.nodes[&new_node].parent, Some(folder_id));
        assert!(state.layers.contains_key(&new_layer_id));
    }

    #[test]
    fn group_new_layer_in_folder_aninhado_em_pasta_e_undo_redo() {
        let mut state = WorkspaceState::default();
        let mut history = CommandHistory::default();

        let p_id = NodeId::new();
        assert!(history.execute(
            WorkspaceCommand::CreateFolder {
                node_id: p_id,
                parent: None,
                index: 0,
                name: "Pasta Pai".to_owned(),
            },
            &mut state,
        ));
        let a_node = add_layer(&mut state, &mut history, Some(p_id), 0, "A");
        let b_node = add_layer(&mut state, &mut history, Some(p_id), 1, "B");

        let folder_id = NodeId::new();
        let new_node = NodeId::new();
        let new_layer = VectorLayer::new_empty("Medição Área 1", LayerStyle::preset_for_index(2));
        let new_layer_id = new_layer.id;

        let cmd = WorkspaceCommand::group_new_layer_in_folder(
            &state,
            a_node,
            folder_id,
            "Nova pasta",
            new_node,
            new_layer,
        )
        .expect("comando valido para camada aninhada");
        assert!(history.execute(cmd, &mut state));

        assert_eq!(state.children_of(Some(p_id)), &[folder_id, b_node]);
        assert_eq!(state.nodes[&folder_id].parent, Some(p_id));
        assert_eq!(state.children_of(Some(folder_id)), &[a_node, new_node]);
        assert_eq!(state.nodes[&a_node].parent, Some(folder_id));
        assert_eq!(state.nodes[&new_node].parent, Some(folder_id));
        assert!(state.layers.contains_key(&new_layer_id));

        assert!(history.undo(&mut state));
        assert_eq!(state.children_of(Some(p_id)), &[a_node, b_node]);
        assert_eq!(state.nodes[&a_node].parent, Some(p_id));
        assert!(!state.nodes.contains_key(&folder_id));
        assert!(!state.nodes.contains_key(&new_node));
        assert!(!state.layers.contains_key(&new_layer_id));

        assert!(history.redo(&mut state));
        assert_eq!(state.children_of(Some(p_id)), &[folder_id, b_node]);
        assert_eq!(state.nodes[&folder_id].parent, Some(p_id));
        assert_eq!(state.children_of(Some(folder_id)), &[a_node, new_node]);
    }

    #[test]
    fn group_new_layer_in_folder_rejeita_alvo_inexistente_ou_pasta() {
        let mut state = WorkspaceState::default();
        let mut history = CommandHistory::default();

        let folder_target = NodeId::new();
        assert!(history.execute(
            WorkspaceCommand::CreateFolder {
                node_id: folder_target,
                parent: None,
                index: 0,
                name: "Pasta".to_owned(),
            },
            &mut state,
        ));

        let layer_a = VectorLayer::new_empty("L1", LayerStyle::preset_for_index(0));
        assert!(
            WorkspaceCommand::group_new_layer_in_folder(
                &state,
                NodeId::new(),
                NodeId::new(),
                "Nova pasta",
                NodeId::new(),
                layer_a,
            )
            .is_none()
        );

        let layer_b = VectorLayer::new_empty("L2", LayerStyle::preset_for_index(1));
        assert!(
            WorkspaceCommand::group_new_layer_in_folder(
                &state,
                folder_target,
                NodeId::new(),
                "Nova pasta",
                NodeId::new(),
                layer_b,
            )
            .is_none()
        );
    }

    #[test]
    fn mark_dirty_sinaliza_alteracao_sem_alterar_pilha_undo() {
        let mut history = CommandHistory::default();
        assert!(!history.take_dirty());
        assert!(!history.can_undo());
        history.mark_dirty();
        assert!(history.take_dirty());
        assert!(!history.take_dirty());
        assert!(!history.can_undo());
    }
}
