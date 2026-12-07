//! Importadores e exportadores vetoriais do `RustMaps` (`SHP`, `KML`/`KMZ`, `GPKG`, `CSV`/`WKT`).
//!
//! Todos os formatos são reprojetados na importação para `WGS 84` (`EPSG:4326`)
//! e devolvidos como subárvore pronta para inclusão em "Meus Lugares".

pub mod csv_io;
pub mod encoding;
pub mod export;
pub mod gpkg;
pub mod kml;
pub mod shp;

pub use csv_io::{
    CsvGeometryMode, CsvInspection, CsvOptions, import_csv, import_csv_with_progress, inspect_csv,
};
pub use encoding::TextEncoding;
pub use export::{
    CsvExportMode, CsvExportOptions, ExportError, ExportReport, ExportTarget, export_csv,
    export_gpkg, export_kml_or_kmz, export_shapefile,
};
pub use gpkg::{
    GpkgInspection, GpkgOptions, GpkgTableInfo, import_gpkg, import_gpkg_with_progress,
    inspect_gpkg,
};
pub use kml::{
    KmlInspection, KmlNetworkLink, KmlOptions, import_kml_or_kmz, import_kml_or_kmz_bytes,
    import_kml_or_kmz_with_progress, inspect_kml_or_kmz, parse_kml_network_links,
};
pub use shp::{
    ShapefileInspection, ShapefileOptions, import_shapefile, import_shapefile_with_progress,
    import_shapefile_zip, import_shapefile_zip_with_progress, inspect_shapefile,
    inspect_shapefile_zip,
};

use rayon::prelude::*;
use rm_core::{
    AttrValue, Feature, Folder, LayerStyle, NodeId, SubtreeSnapshot, TreeNode, TreeNodeKind,
    VectorLayer,
};
use rm_crs::{CrsError, CrsSpec, Reprojector};
use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use thiserror::Error;

const PROGRESS_SCALE: u32 = 10_000;
const PROGRESS_NOTIFY_STEP: u32 = 50;

/// Progresso lock-free de importação vetorial (`0.0..=1.0`, granularidade `0,01%`),
/// com notificador opcional com throttling (`>= 0,5%` ou conclusão).
#[derive(Clone)]
pub struct ImportProgress {
    value: Arc<AtomicU32>,
    last_notified: Arc<AtomicU32>,
    notifier: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl Default for ImportProgress {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for ImportProgress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ImportProgress")
            .field("value", &self.value)
            .field("last_notified", &self.last_notified)
            .field("notifier", &self.notifier.as_ref().map(|_| "Fn()"))
            .finish()
    }
}

impl ImportProgress {
    /// Cria um indicador de progresso sem notificador, iniciando em `0.0`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            value: Arc::new(AtomicU32::new(0)),
            last_notified: Arc::new(AtomicU32::new(0)),
            notifier: None,
        }
    }

    /// Cria um indicador de progresso com função notificadora acionada com throttling.
    #[must_use]
    pub fn with_notifier<F>(notifier: F) -> Self
    where
        F: Fn() + Send + Sync + 'static,
    {
        Self {
            value: Arc::new(AtomicU32::new(0)),
            last_notified: Arc::new(AtomicU32::new(0)),
            notifier: Some(Arc::new(notifier)),
        }
    }

    /// Atualiza a fração de progresso (`0.0..=1.0`) de forma monotônica e lock-free.
    pub fn set_fraction(&self, fraction: f32) {
        if fraction.is_nan() {
            return;
        }
        let clamped = fraction.clamp(0.0, 1.0);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let target = ((clamped * 10_000.0).round() as u32).min(PROGRESS_SCALE);

        let prev = self.value.fetch_max(target, Ordering::Relaxed);
        if target <= prev {
            return;
        }

        if let Some(notifier) = &self.notifier {
            let mut last = self.last_notified.load(Ordering::Relaxed);
            loop {
                if target <= last {
                    break;
                }
                if target < PROGRESS_SCALE && target.saturating_sub(last) < PROGRESS_NOTIFY_STEP {
                    break;
                }
                match self.last_notified.compare_exchange_weak(
                    last,
                    target,
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => {
                        notifier();
                        break;
                    }
                    Err(actual) => last = actual,
                }
            }
        }
    }

    /// Helper rápido sem alocações para avançar o progresso por contagem (`current / total`).
    #[inline]
    pub fn set_step(&self, current: usize, total: usize) {
        if total > 0 {
            #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
            let fraction = ((current as f64) / (total as f64)) as f32;
            self.set_fraction(fraction);
        }
    }

    /// Mapeia `current / total` no subintervalo `[start, end]`.
    #[inline]
    pub(crate) fn set_range_step(&self, current: usize, total: usize, start: f32, end: f32) {
        if total > 0 {
            #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
            let t = ((current as f64) / (total as f64)).clamp(0.0, 1.0) as f32;
            self.set_fraction(start + t * (end - start));
        }
    }

    /// Garante progresso `1.0` (`10_000`) e notifica caso ainda não tenha notificado o valor final.
    pub fn finish(&self) {
        self.value.store(PROGRESS_SCALE, Ordering::Relaxed);
        if let Some(notifier) = &self.notifier {
            let prev = self.last_notified.swap(PROGRESS_SCALE, Ordering::Relaxed);
            if prev < PROGRESS_SCALE {
                notifier();
            }
        }
    }

    /// Retorna a fração atual de progresso em `0.0..=1.0`.
    #[inline]
    #[must_use]
    pub fn fraction(&self) -> f32 {
        #[allow(clippy::cast_precision_loss)]
        {
            (self.value.load(Ordering::Relaxed) as f32) / 10_000.0
        }
    }
}

/// Formatos de importação vetorial suportados no MVP.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportFormat {
    Shapefile,
    ZipShapefile,
    Kml,
    Kmz,
    GeoPackage,
    Csv,
}

/// Erros de leitura, inspeção ou reprojeção durante a importação.
#[derive(Debug, Error)]
pub enum ImportError {
    #[error("Formato de arquivo não suportado ou extensão desconhecida.")]
    UnsupportedFormat,
    #[error("Erro de E/S ao ler o arquivo: {0}")]
    Io(#[from] std::io::Error),
    #[error("Erro de SRC/reprojeção: {0}")]
    Crs(#[from] CrsError),
    #[error("Erro ao ler Shapefile: {0}")]
    Shapefile(String),
    #[error("Erro ao ler Shapefile compactado (.zip): {0}")]
    ZipShapefile(String),
    #[error("Erro ao ler KML/KMZ: {0}")]
    Kml(String),
    #[error("Erro ao ler GeoPackage: {0}")]
    GeoPackage(String),
    #[error("Erro ao ler CSV: {0}")]
    Csv(String),
    #[error("Nenhuma feição válida foi encontrada para importar.")]
    EmptyResult,
}

/// Resumo estatístico exibido ao usuário após concluir uma importação.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportStats {
    pub feature_count: usize,
    pub layer_count: usize,
    pub skipped_count: usize,
    pub source_crs_label: String,
}

/// Resultado completo de uma importação pronto para inserção em "Meus Lugares".
#[derive(Debug, Clone)]
pub struct ImportResult {
    pub root_node: NodeId,
    pub nodes: Vec<TreeNode>,
    pub layers: Vec<VectorLayer>,
    pub warnings: Vec<String>,
    pub stats: ImportStats,
}

impl ImportResult {
    /// Converte o resultado importado em um `SubtreeSnapshot` atômico para `WorkspaceCommand::ImportSubtree`.
    #[must_use]
    pub fn into_subtree_snapshot(self, parent: Option<NodeId>, index: usize) -> SubtreeSnapshot {
        let mut nodes = self.nodes;
        for node in &mut nodes {
            if node.id == self.root_node {
                node.parent = parent;
            }
        }
        SubtreeSnapshot {
            root_id: self.root_node,
            parent,
            index,
            nodes,
            layers: self.layers,
        }
    }
}

/// Resultado de pré-inspeção rápida para decidir se há necessidade de assistente interativo.
#[derive(Debug, Clone)]
pub enum FileInspection {
    Shapefile(ShapefileInspection),
    ZipShapefile(Vec<ShapefileInspection>),
    KmlKmz(KmlInspection),
    GeoPackage(GpkgInspection),
    Csv(CsvInspection),
}

/// Identifica o formato pela extensão do arquivo.
#[must_use]
pub fn detect_format(path: &Path) -> Option<ImportFormat> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "shp" => Some(ImportFormat::Shapefile),
        "zip" => Some(ImportFormat::ZipShapefile),
        "kml" => Some(ImportFormat::Kml),
        "kmz" => Some(ImportFormat::Kmz),
        "gpkg" => Some(ImportFormat::GeoPackage),
        "csv" | "tsv" | "txt" => Some(ImportFormat::Csv),
        _ => None,
    }
}

/// Executa inspeção rápida de metadados sem carregar todas as geometrias.
pub fn inspect_file(path: &Path) -> Result<FileInspection, ImportError> {
    match detect_format(path).ok_or(ImportError::UnsupportedFormat)? {
        ImportFormat::Shapefile => Ok(FileInspection::Shapefile(inspect_shapefile(path, None)?)),
        ImportFormat::ZipShapefile => {
            Ok(FileInspection::ZipShapefile(inspect_shapefile_zip(path)?))
        }
        ImportFormat::Kml | ImportFormat::Kmz => {
            Ok(FileInspection::KmlKmz(inspect_kml_or_kmz(path)?))
        }
        ImportFormat::GeoPackage => Ok(FileInspection::GeoPackage(inspect_gpkg(path)?)),
        ImportFormat::Csv => Ok(FileInspection::Csv(inspect_csv(path, None, None)?)),
    }
}

/// Escolhe o melhor nome legível para uma feição a partir dos atributos comuns.
#[must_use]
pub fn pick_feature_name(
    attrs: &BTreeMap<String, AttrValue>,
    fallback_prefix: &str,
    index: usize,
) -> String {
    const PREFERRED: &[&str] = &[
        "name",
        "nome",
        "nm_mun",
        "nm_uf",
        "titulo",
        "title",
        "label",
        "rotulo",
        "descricao",
        "description",
        "codigo",
        "code",
        "id",
    ];
    for candidate in PREFERRED {
        if let Some((_k, val)) = attrs
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(candidate))
            && let Some(text) = attr_as_nonempty_string(val)
        {
            return text;
        }
    }
    for val in attrs.values() {
        if let AttrValue::Text(s) = val {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return trimmed.to_owned();
            }
        }
    }
    format!("{fallback_prefix} {}", index + 1)
}

fn attr_as_nonempty_string(val: &AttrValue) -> Option<String> {
    match val {
        AttrValue::Null => None,
        AttrValue::Bool(b) => Some(b.to_string()),
        AttrValue::Int(i) => Some(i.to_string()),
        AttrValue::Float(f) => Some(f.to_string()),
        AttrValue::Text(s) => {
            let t = s.trim();
            (!t.is_empty()).then(|| t.to_owned())
        }
    }
}

/// Reprojeta um vetor de feições para `WGS 84` em paralelo usando `rayon`,
/// descartando e contabilizando eventuais geometrias inválidas.
pub fn reproject_features_to_wgs84(
    features: &mut Vec<Feature>,
    source_crs: &CrsSpec,
) -> Result<usize, ImportError> {
    reproject_features_to_wgs84_with_progress(features, source_crs, None, 0.0, 1.0)
}

pub(crate) fn reproject_features_to_wgs84_with_progress(
    features: &mut Vec<Feature>,
    source_crs: &CrsSpec,
    progress: Option<&ImportProgress>,
    start: f32,
    end: f32,
) -> Result<usize, ImportError> {
    if matches!(source_crs, CrsSpec::Epsg(4326)) || features.is_empty() {
        if let Some(p) = progress {
            p.set_fraction(end);
        }
        return Ok(0);
    }
    let _span =
        tracing::info_span!("reproject_features_to_wgs84", count = features.len()).entered();

    // Valida a definição uma vez antes de paralelizar nos chunks.
    let _ = Reprojector::to_wgs84(source_crs)?;

    let total = features.len();
    let done = AtomicUsize::new(0);
    let failed_flags: Result<Vec<bool>, CrsError> = features
        .par_chunks_mut(2048)
        .map(|chunk| {
            let reproj = Reprojector::to_wgs84(source_crs)?;
            let mut local_flags = Vec::with_capacity(chunk.len());
            for feat in chunk {
                let ok = reproj.transform_geometry(&mut feat.geometry).is_ok();
                local_flags.push(!ok);
            }
            if let Some(p) = progress {
                let completed =
                    done.fetch_add(local_flags.len(), Ordering::Relaxed) + local_flags.len();
                p.set_range_step(completed, total, start, end);
            }
            Ok(local_flags)
        })
        .collect::<Result<Vec<_>, _>>()
        .map(|nested| nested.into_iter().flatten().collect());

    let flags = failed_flags?;
    let mut skipped = 0usize;
    let mut idx = 0usize;
    features.retain(|_| {
        let drop_it = flags[idx];
        idx += 1;
        if drop_it {
            skipped += 1;
        }
        !drop_it
    });

    Ok(skipped)
}

pub(crate) fn single_layer_result(
    layer: VectorLayer,
    warnings: Vec<String>,
    skipped_count: usize,
    source_crs_label: String,
) -> ImportResult {
    let feature_count = layer.features.len();
    let root_node = NodeId::new();
    let node = TreeNode {
        id: root_node,
        parent: None,
        kind: TreeNodeKind::Layer(layer.id),
    };
    ImportResult {
        root_node,
        nodes: vec![node],
        layers: vec![layer],
        warnings,
        stats: ImportStats {
            feature_count,
            layer_count: 1,
            skipped_count,
            source_crs_label,
        },
    }
}

pub(crate) fn multi_layer_folder_result(
    folder_name: String,
    layers: Vec<VectorLayer>,
    warnings: Vec<String>,
    skipped_count: usize,
    source_crs_label: String,
) -> ImportResult {
    let folder_id = NodeId::new();
    let mut nodes = Vec::with_capacity(layers.len() + 1);
    let mut child_ids = Vec::with_capacity(layers.len());
    let mut feature_count = 0usize;

    for layer in &layers {
        feature_count += layer.features.len();
        let node_id = NodeId::new();
        child_ids.push(node_id);
        nodes.push(TreeNode {
            id: node_id,
            parent: Some(folder_id),
            kind: TreeNodeKind::Layer(layer.id),
        });
    }

    nodes.insert(
        0,
        TreeNode {
            id: folder_id,
            parent: None,
            kind: TreeNodeKind::Folder(Folder {
                id: folder_id,
                name: folder_name,
                visible: true,
                expanded: true,
                children: child_ids,
            }),
        },
    );

    let layer_count = layers.len();
    ImportResult {
        root_node: folder_id,
        nodes,
        layers,
        warnings,
        stats: ImportStats {
            feature_count,
            layer_count,
            skipped_count,
            source_crs_label,
        },
    }
}

pub(crate) fn default_style(index: usize) -> LayerStyle {
    LayerStyle::preset_for_index(index)
}
