//! Busca local com dobramento de acentos PT-BR sobre camadas e feições de "Meus Lugares".

use crate::ids::{FeatureId, LayerId, NodeId};
use crate::model::{AttrValue, Feature, TreeNodeKind, VectorLayer, WorkspaceState};

/// Resultado de uma busca local em "Meus Lugares".
#[derive(Debug, Clone, PartialEq)]
pub struct LocalSearchHit {
    pub layer_id: LayerId,
    pub layer_name: String,
    pub feature_id: FeatureId,
    pub feature_name: String,
    pub snippet: String,
    pub bounds: Option<[f64; 4]>,
}

/// Busca `query` (case-insensitive e sem diferenciação de acentos PT-BR) em todas as
/// camadas de "Meus Lugares", priorizando camadas visíveis, retornando até `limit` itens.
#[must_use]
pub fn search_workspace(state: &WorkspaceState, query: &str, limit: usize) -> Vec<LocalSearchHit> {
    let needle = fold_ptbr_ascii(query.trim());
    let tokens: Vec<&str> = needle.split_whitespace().collect();
    if tokens.is_empty() || limit == 0 {
        return Vec::new();
    }

    let ordered_layers = collect_layers_for_search(state);
    let mut hits = Vec::new();

    for layer in ordered_layers {
        for feat in &layer.features {
            if let Some(snippet) = match_feature_snippet(feat, layer, &tokens) {
                hits.push(LocalSearchHit {
                    layer_id: layer.id,
                    layer_name: layer.name.clone(),
                    feature_id: feat.id,
                    feature_name: feat.name.clone(),
                    snippet,
                    bounds: feat.bounds_wgs84(),
                });
                if hits.len() >= limit {
                    return hits;
                }
            }
        }
    }

    hits
}

fn collect_layers_for_search(state: &WorkspaceState) -> Vec<&VectorLayer> {
    let mut visible = Vec::new();
    let mut hidden = Vec::new();
    let mut seen = Vec::new();

    collect_tree_layers(
        state,
        &state.root_children,
        true,
        &mut visible,
        &mut hidden,
        &mut seen,
    );

    // Inclui eventuais camadas não referenciadas na árvore.
    for (id, layer) in &state.layers {
        if !seen.contains(id) {
            if layer.visible {
                visible.push(layer);
            } else {
                hidden.push(layer);
            }
        }
    }

    visible.extend(hidden);
    visible
}

fn collect_tree_layers<'a>(
    state: &'a WorkspaceState,
    ids: &[NodeId],
    ancestors_visible: bool,
    visible: &mut Vec<&'a VectorLayer>,
    hidden: &mut Vec<&'a VectorLayer>,
    seen: &mut Vec<LayerId>,
) {
    for &id in ids {
        let Some(node) = state.nodes.get(&id) else {
            continue;
        };
        match &node.kind {
            TreeNodeKind::Folder(folder) => {
                collect_tree_layers(
                    state,
                    &folder.children,
                    ancestors_visible && folder.visible,
                    visible,
                    hidden,
                    seen,
                );
            }
            TreeNodeKind::Layer(layer_id) => {
                if let Some(layer) = state.layers.get(layer_id)
                    && !seen.contains(layer_id)
                {
                    seen.push(*layer_id);
                    if ancestors_visible && layer.visible {
                        visible.push(layer);
                    } else {
                        hidden.push(layer);
                    }
                }
            }
        }
    }
}

fn contains_all_tokens(haystack: &str, tokens: &[&str]) -> bool {
    tokens.iter().all(|tok| haystack.contains(tok))
}

fn match_feature_snippet(feat: &Feature, layer: &VectorLayer, tokens: &[&str]) -> Option<String> {
    if contains_all_tokens(&fold_ptbr_ascii(&feat.name), tokens) {
        let snippet = if feat.description.trim().is_empty() {
            layer.name.clone()
        } else {
            truncate_chars(feat.description.trim(), 80)
        };
        return Some(snippet);
    }

    if !feat.description.is_empty()
        && contains_all_tokens(&fold_ptbr_ascii(&feat.description), tokens)
    {
        return Some(truncate_chars(feat.description.trim(), 80));
    }

    for (key, val) in &feat.attributes {
        let val_str = format_attr_value(val);
        if !val_str.is_empty() && contains_all_tokens(&fold_ptbr_ascii(&val_str), tokens) {
            return Some(format!("{key}: {}", truncate_chars(&val_str, 60)));
        }
    }

    // Fallback: combina nome, descrição e atributos quando termos cruzam campos distintos.
    if tokens.len() > 1 {
        let mut combined = fold_ptbr_ascii(&feat.name);
        if !feat.description.is_empty() {
            combined.push(' ');
            combined.push_str(&fold_ptbr_ascii(&feat.description));
        }
        for val in feat.attributes.values() {
            let val_str = format_attr_value(val);
            if !val_str.is_empty() {
                combined.push(' ');
                combined.push_str(&fold_ptbr_ascii(&val_str));
            }
        }
        if contains_all_tokens(&combined, tokens) {
            return Some(layer.name.clone());
        }
    }

    None
}

fn format_attr_value(val: &AttrValue) -> String {
    match val {
        AttrValue::Null => String::new(),
        AttrValue::Bool(b) => if *b { "Sim" } else { "Não" }.to_owned(),
        AttrValue::Int(i) => i.to_string(),
        AttrValue::Float(f) => f.to_string(),
        AttrValue::Text(s) => s.clone(),
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut out: String = text.chars().take(max_chars).collect();
    if text.chars().count() > max_chars {
        out.push('…');
    }
    out
}

/// Dobra caracteres acentuados PT-BR para ASCII minúsculo, removendo marcas combinantes.
#[must_use]
pub fn fold_ptbr_ascii(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if ('\u{0300}'..='\u{036F}').contains(&ch) {
            continue;
        }
        let folded = match ch {
            'á' | 'à' | 'â' | 'ã' | 'ä' | 'å' | 'Á' | 'À' | 'Â' | 'Ã' | 'Ä' | 'Å' => {
                'a'
            }
            'é' | 'è' | 'ê' | 'ë' | 'É' | 'È' | 'Ê' | 'Ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' | 'Í' | 'Ì' | 'Î' | 'Ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' | 'Ó' | 'Ò' | 'Ô' | 'Õ' | 'Ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' | 'Ú' | 'Ù' | 'Û' | 'Ü' => 'u',
            'ç' | 'Ç' => 'c',
            'ñ' | 'Ñ' => 'n',
            'ý' | 'ÿ' | 'Ý' => 'y',
            other => {
                for lower in other.to_lowercase() {
                    out.push(lower);
                }
                continue;
            }
        };
        out.push(folded);
    }
    out
}
