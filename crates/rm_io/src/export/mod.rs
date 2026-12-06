//! Exportadores vetoriais do `RustMaps` (`KML`/`KMZ`, `Shapefile`, `GeoPackage`, `CSV`).
//!
//! Todas as feições internas em `WGS 84` (`EPSG:4326`) são exportadas preservando
//! atributos, hierarquia de pastas (quando suportado) e reprojeção para o `SRC` alvo.

pub mod crs_wkt;
pub mod csv_exp;
pub mod gpkg;
pub mod kml;
pub mod shp;

pub use csv_exp::{CsvExportMode, CsvExportOptions, export_csv};
pub use gpkg::export_gpkg;
pub use kml::export_kml_or_kmz;
pub use shp::export_shapefile;

use rm_core::{NodeId, TreeNodeKind, VectorLayer, WorkspaceState};
use rm_crs::CrsError;
use std::fs;
use std::path::{Path, PathBuf};
use thiserror::Error;

/// Alvo de exportação vetorial a partir do espaço de trabalho.
#[derive(Debug, Clone, Copy)]
pub enum ExportTarget<'a> {
    Layer(&'a VectorLayer),
    Node {
        workspace: &'a WorkspaceState,
        node_id: NodeId,
    },
    Workspace(&'a WorkspaceState),
}

/// Erros que podem ocorrer durante a exportação vetorial.
#[derive(Debug, Error)]
pub enum ExportError {
    #[error("Erro de E/S ao gravar arquivo: {0}")]
    Io(#[from] std::io::Error),
    #[error("Erro de SRC/reprojeção: {0}")]
    Crs(#[from] CrsError),
    #[error("Erro ao compactar arquivo KMZ: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("Erro ao gravar GeoPackage (SQLite): {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("Erro ao gravar CSV: {0}")]
    Csv(#[from] csv::Error),
    #[error("Erro ao gravar Shapefile: {0}")]
    Shapefile(String),
    #[error("Alvo de exportação inválido: {0}")]
    InvalidTarget(String),
    #[error("Nenhuma camada ou feição disponível para exportação.")]
    EmptyTarget,
}

/// Relatório resumido gerado ao concluir uma exportação vetorial.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExportReport {
    pub files_written: Vec<PathBuf>,
    pub feature_count: usize,
    pub layer_count: usize,
    pub warnings: Vec<String>,
}

pub(crate) enum TargetNode<'a> {
    Folder {
        name: &'a str,
        visible: bool,
        children: Vec<Self>,
    },
    Layer(&'a VectorLayer),
}

pub(crate) struct TargetTree<'a> {
    pub root_name: String,
    pub single_layer: bool,
    pub children: Vec<TargetNode<'a>>,
}

pub(crate) fn build_target_tree(target: ExportTarget<'_>) -> Result<TargetTree<'_>, ExportError> {
    match target {
        ExportTarget::Layer(layer) => Ok(TargetTree {
            root_name: layer.name.clone(),
            single_layer: true,
            children: vec![TargetNode::Layer(layer)],
        }),
        ExportTarget::Node { workspace, node_id } => {
            let built = build_node_recursive(workspace, node_id)?;
            match built {
                TargetNode::Layer(layer) => Ok(TargetTree {
                    root_name: layer.name.clone(),
                    single_layer: true,
                    children: vec![TargetNode::Layer(layer)],
                }),
                TargetNode::Folder { name, children, .. } => Ok(TargetTree {
                    root_name: name.to_owned(),
                    single_layer: false,
                    children,
                }),
            }
        }
        ExportTarget::Workspace(workspace) => {
            let mut children = Vec::with_capacity(workspace.root_children.len());
            for &child_id in &workspace.root_children {
                children.push(build_node_recursive(workspace, child_id)?);
            }
            Ok(TargetTree {
                root_name: "Meus Lugares".to_owned(),
                single_layer: false,
                children,
            })
        }
    }
}

fn build_node_recursive(
    workspace: &WorkspaceState,
    node_id: NodeId,
) -> Result<TargetNode<'_>, ExportError> {
    let node = workspace.nodes.get(&node_id).ok_or_else(|| {
        ExportError::InvalidTarget(format!(
            "Nó {node_id} não encontrado no espaço de trabalho."
        ))
    })?;
    match &node.kind {
        TreeNodeKind::Layer(layer_id) => {
            let layer = workspace.layers.get(layer_id).ok_or_else(|| {
                ExportError::InvalidTarget(format!(
                    "Camada {layer_id} referenciada pelo nó {node_id} não encontrada."
                ))
            })?;
            Ok(TargetNode::Layer(layer))
        }
        TreeNodeKind::Folder(folder) => {
            let mut children = Vec::with_capacity(folder.children.len());
            for &child_id in &folder.children {
                children.push(build_node_recursive(workspace, child_id)?);
            }
            Ok(TargetNode::Folder {
                name: &folder.name,
                visible: folder.visible,
                children,
            })
        }
    }
}

pub(crate) fn collect_layers(target: ExportTarget<'_>) -> Result<Vec<&VectorLayer>, ExportError> {
    let tree = build_target_tree(target)?;
    let mut out = Vec::new();
    collect_layers_from_nodes(&tree.children, &mut out);
    if out.is_empty() {
        return Err(ExportError::EmptyTarget);
    }
    Ok(out)
}

fn collect_layers_from_nodes<'a>(nodes: &[TargetNode<'a>], out: &mut Vec<&'a VectorLayer>) {
    for node in nodes {
        match node {
            TargetNode::Layer(layer) => out.push(layer),
            TargetNode::Folder { children, .. } => collect_layers_from_nodes(children, out),
        }
    }
}

pub(crate) fn ensure_parent_dir(path: &Path) -> Result<(), ExportError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    Ok(())
}

pub(crate) fn fold_ascii_char(ch: char) -> char {
    match ch {
        'á' | 'à' | 'â' | 'ã' | 'ä' | 'å' | 'Á' | 'À' | 'Â' | 'Ã' | 'Ä' | 'Å' => 'a',
        'é' | 'è' | 'ê' | 'ë' | 'É' | 'È' | 'Ê' | 'Ë' => 'e',
        'í' | 'ì' | 'î' | 'ï' | 'Í' | 'Ì' | 'Î' | 'Ï' => 'i',
        'ó' | 'ò' | 'ô' | 'õ' | 'ö' | 'ø' | 'Ó' | 'Ò' | 'Ô' | 'Õ' | 'Ö' | 'Ø' => 'o',
        'ú' | 'ù' | 'û' | 'ü' | 'Ú' | 'Ù' | 'Û' | 'Ü' => 'u',
        'ç' | 'Ç' => 'c',
        'ñ' | 'Ñ' => 'n',
        other => other,
    }
}
