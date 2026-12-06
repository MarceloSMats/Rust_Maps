//! Motor assíncrono de pirâmide de tiles raster com cache persistente em `SQLite` (`rm_tiles::TileCache`).

use crate::geotiff::{
    GeoTiffDataset, GeoTiffMeta, RasterError, RasterRenderStyle, suggest_zoom_range,
};
use crossbeam_channel::{Receiver, Sender, select};
use image::codecs::png::PngEncoder;
use image::{ColorType, ImageEncoder, ImageFormat};
use rm_crs::TileCoord;
use rm_tiles::{CacheStats, DEFAULT_MAX_CACHE_BYTES, TileCache};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{SystemTime, UNIX_EPOCH};

const TILE_DIM: u32 = 256;

/// Callback opcional para acordar a thread principal quando houver novos tiles prontos.
pub type WakeupCallback = Arc<dyn Fn() + Send + Sync>;

/// Configuração persistível de uma camada raster (`GeoTIFF`) registrada no motor de pirâmide.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RasterLayerConfig {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub visible: bool,
    pub opacity: f32,
    pub is_dem: bool,
    pub style: RasterRenderStyle,
    pub bounds_wgs84: (f64, f64, f64, f64),
    pub min_zoom: u8,
    pub max_zoom: u8,
    pub source_id: String,
}

impl RasterLayerConfig {
    /// Constrói uma configuração de camada a partir dos metadados já lidos de um `GeoTIFF`.
    pub fn from_meta(
        id: String,
        name: String,
        meta: &GeoTiffMeta,
        style: RasterRenderStyle,
    ) -> Result<Self, RasterError> {
        let (min_zoom, max_zoom) = suggest_zoom_range(meta.bounds_wgs84, meta.width, meta.height);
        let source_id = compute_raster_source_id(&meta.path, style)?;
        Ok(Self {
            id,
            name,
            path: meta.path.clone(),
            visible: true,
            opacity: 1.0,
            is_dem: meta.is_likely_dem || style.is_dem(),
            style,
            bounds_wgs84: meta.bounds_wgs84,
            min_zoom,
            max_zoom,
            source_id,
        })
    }

    /// Recalcula o `source_id` usando tamanho, `mtime` atual do arquivo no disco e estilo.
    pub fn refresh_source_id(&mut self) -> Result<(), RasterError> {
        self.source_id = compute_raster_source_id(&self.path, self.style)?;
        Ok(())
    }
}

/// Calcula o identificador único da pirâmide incluindo caminho, tamanho, `mtime` e estilo.
pub fn compute_raster_source_id(
    path: &Path,
    style: RasterRenderStyle,
) -> Result<String, RasterError> {
    let meta = fs::metadata(path).map_err(|source| RasterError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let size = meta.len();
    let mtime_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0u128, |d| d.as_nanos());
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let path_hash = fnv1a_64(canonical.to_string_lossy().as_bytes());
    let style_tag = match style {
        RasterRenderStyle::Rgb => "rgb",
        RasterRenderStyle::DemHypsometric => "dem_hyp",
        RasterRenderStyle::DemTerrain => "dem_ter",
        RasterRenderStyle::DemGrayscale => "dem_gray",
    };
    Ok(format!(
        "raster:{path_hash:016x}:{size}:{mtime_ns}:{style_tag}"
    ))
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// Eventos emitidos pelo `RasterTileEngine`.
#[derive(Debug, Clone)]
pub enum RasterTileEvent {
    TileReady {
        source_id: String,
        coord: TileCoord,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
    TileUnavailable {
        source_id: String,
        coord: TileCoord,
    },
}

enum EngineCmd {
    RegisterLayer(RasterLayerConfig),
    UpdateLayer(RasterLayerConfig),
    RemoveLayer(String),
    RequestTiles(Vec<(String, TileCoord)>),
    SetMaxCacheBytes(u64),
    ClearCache,
    QueryStats(Sender<CacheStats>),
    Shutdown,
}

enum RenderOutcome {
    Ready {
        source_id: String,
        coord: TileCoord,
        rgba: Vec<u8>,
        png: Vec<u8>,
    },
    Unavailable {
        source_id: String,
        coord: TileCoord,
    },
}

struct RegisteredLayer {
    config: RasterLayerConfig,
    dataset: Arc<Mutex<GeoTiffDataset>>,
}

/// Motor assíncrono de renderização e cache de pirâmide para camadas `GeoTIFF`.
pub struct RasterTileEngine {
    cmd_tx: Sender<EngineCmd>,
    event_rx: Receiver<RasterTileEvent>,
    render_count: Arc<AtomicU64>,
    worker: Option<JoinHandle<()>>,
}

impl RasterTileEngine {
    /// Inicia o motor com cache `SQLite` persistente (ou em memória se `cache_path` for `None`).
    pub fn spawn(
        cache_path: Option<&Path>,
        max_cache_bytes: u64,
        wakeup: Option<WakeupCallback>,
    ) -> Result<Self, RasterError> {
        let cache = match cache_path {
            Some(path) => TileCache::open(path)?,
            None => TileCache::open_in_memory()?,
        };
        let max_bytes = if max_cache_bytes == 0 {
            DEFAULT_MAX_CACHE_BYTES
        } else {
            max_cache_bytes
        };

        let (cmd_tx, cmd_rx) = crossbeam_channel::unbounded();
        let (event_tx, event_rx) = crossbeam_channel::unbounded();
        let (outcome_tx, outcome_rx) = crossbeam_channel::unbounded();
        let render_count = Arc::new(AtomicU64::new(0));
        let worker_render_count = Arc::clone(&render_count);

        let worker = thread::Builder::new()
            .name("rm-raster-pyramid".to_owned())
            .spawn(move || {
                let mut state = EngineWorker {
                    cache,
                    max_cache_bytes: max_bytes,
                    layers_by_source: HashMap::new(),
                    source_by_id: HashMap::new(),
                    in_flight: HashSet::new(),
                    outcome_tx,
                    event_tx,
                    wakeup,
                    render_count: worker_render_count,
                };
                state.run(&cmd_rx, &outcome_rx);
            })
            .map_err(|source| RasterError::Io {
                path: cache_path
                    .unwrap_or_else(|| Path::new("in-memory"))
                    .to_path_buf(),
                source,
            })?;

        Ok(Self {
            cmd_tx,
            event_rx,
            render_count,
            worker: Some(worker),
        })
    }

    /// Registra uma nova camada raster no motor.
    pub fn register_layer(&self, config: RasterLayerConfig) {
        let _ = self.cmd_tx.send(EngineCmd::RegisterLayer(config));
    }

    /// Atualiza uma camada existente (invalidando automaticamente se o `source_id` mudar).
    pub fn update_layer(&self, config: RasterLayerConfig) {
        let _ = self.cmd_tx.send(EngineCmd::UpdateLayer(config));
    }

    /// Remove uma camada pelo `id` ou `source_id`.
    pub fn remove_layer(&self, id_or_source: &str) {
        let _ = self
            .cmd_tx
            .send(EngineCmd::RemoveLayer(id_or_source.to_owned()));
    }

    /// Solicita uma lista de `(source_id_ou_layer_id, TileCoord)` ao motor.
    pub fn request_tiles(&self, items: Vec<(String, TileCoord)>) {
        if !items.is_empty() {
            let _ = self.cmd_tx.send(EngineCmd::RequestTiles(items));
        }
    }

    /// Atualiza o limite máximo de bytes do cache `SQLite`.
    pub fn set_max_cache_bytes(&self, max_bytes: u64) {
        let _ = self.cmd_tx.send(EngineCmd::SetMaxCacheBytes(max_bytes));
    }

    /// Limpa todos os tiles armazenados no cache.
    pub fn clear_cache(&self) {
        let _ = self.cmd_tx.send(EngineCmd::ClearCache);
    }

    /// Drena todos os eventos já concluídos sem bloquear.
    #[must_use]
    pub fn poll_events(&self) -> Vec<RasterTileEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.event_rx.try_recv() {
            out.push(ev);
        }
        out
    }

    /// Aguarda o próximo evento (útil em testes ou consumidores síncronos).
    #[must_use]
    pub fn recv_event(&self) -> Option<RasterTileEvent> {
        self.event_rx.recv().ok()
    }

    /// Quantidade de tiles efetivamente renderizados via `rayon` (misses de cache) desde a criação.
    #[must_use]
    pub fn render_count(&self) -> u64 {
        self.render_count.load(Ordering::Relaxed)
    }

    /// Consulta as estatísticas atuais do cache `SQLite`.
    #[must_use]
    pub fn cache_stats(&self) -> Option<CacheStats> {
        let (tx, rx) = crossbeam_channel::bounded(1);
        self.cmd_tx.send(EngineCmd::QueryStats(tx)).ok()?;
        rx.recv().ok()
    }

    /// Encerra a thread trabalhadora de forma limpa.
    pub fn shutdown(&mut self) {
        let _ = self.cmd_tx.send(EngineCmd::Shutdown);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for RasterTileEngine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct EngineWorker {
    cache: TileCache,
    max_cache_bytes: u64,
    layers_by_source: HashMap<String, RegisteredLayer>,
    source_by_id: HashMap<String, String>,
    in_flight: HashSet<(String, TileCoord)>,
    outcome_tx: Sender<RenderOutcome>,
    event_tx: Sender<RasterTileEvent>,
    wakeup: Option<WakeupCallback>,
    render_count: Arc<AtomicU64>,
}

impl EngineWorker {
    fn run(&mut self, cmd_rx: &Receiver<EngineCmd>, outcome_rx: &Receiver<RenderOutcome>) {
        loop {
            select! {
                recv(cmd_rx) -> msg => {
                    match msg {
                        Ok(cmd) => {
                            if !self.handle_cmd(cmd) {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
                recv(outcome_rx) -> msg => {
                    if let Ok(outcome) = msg {
                        self.handle_outcome(outcome);
                    }
                }
            }
        }
    }

    fn handle_cmd(&mut self, cmd: EngineCmd) -> bool {
        match cmd {
            EngineCmd::RegisterLayer(cfg) | EngineCmd::UpdateLayer(cfg) => {
                self.upsert_layer(cfg);
            }
            EngineCmd::RemoveLayer(id_or_src) => {
                self.remove_layer(&id_or_src);
            }
            EngineCmd::RequestTiles(items) => {
                for (key, coord) in items {
                    self.request_single_tile(&key, coord);
                }
            }
            EngineCmd::SetMaxCacheBytes(max_bytes) => {
                self.max_cache_bytes = max_bytes;
                let _ = self.cache.enforce_limit(max_bytes);
            }
            EngineCmd::ClearCache => {
                let _ = self.cache.clear_all();
            }
            EngineCmd::QueryStats(reply) => {
                let _ = reply.send(self.cache.stats());
            }
            EngineCmd::Shutdown => return false,
        }
        true
    }

    fn upsert_layer(&mut self, cfg: RasterLayerConfig) {
        if let Some(old_source) = self.source_by_id.get(&cfg.id).cloned()
            && old_source != cfg.source_id
        {
            self.layers_by_source.remove(&old_source);
        }

        let reuse_dataset = self
            .layers_by_source
            .get(&cfg.source_id)
            .map(|existing| Arc::clone(&existing.dataset));

        let dataset = if let Some(ds) = reuse_dataset {
            ds
        } else {
            match GeoTiffDataset::open(&cfg.path) {
                Ok(ds) => Arc::new(Mutex::new(ds)),
                Err(err) => {
                    tracing::warn!(
                        "Falha ao abrir GeoTIFF '{}' ({}): {err}",
                        cfg.name,
                        cfg.path.display()
                    );
                    return;
                }
            }
        };

        self.source_by_id
            .insert(cfg.id.clone(), cfg.source_id.clone());
        self.layers_by_source.insert(
            cfg.source_id.clone(),
            RegisteredLayer {
                config: cfg,
                dataset,
            },
        );
    }

    fn remove_layer(&mut self, id_or_src: &str) {
        if let Some(source_id) = self.source_by_id.remove(id_or_src) {
            self.layers_by_source.remove(&source_id);
        } else if let Some(removed) = self.layers_by_source.remove(id_or_src) {
            self.source_by_id.remove(&removed.config.id);
        }
    }

    fn request_single_tile(&mut self, key: &str, coord: TileCoord) {
        let resolved_source = if self.layers_by_source.contains_key(key) {
            key.to_owned()
        } else if let Some(mapped) = self.source_by_id.get(key) {
            mapped.clone()
        } else {
            let _ = self.event_tx.send(RasterTileEvent::TileUnavailable {
                source_id: key.to_owned(),
                coord,
            });
            return;
        };

        let Some(layer) = self.layers_by_source.get(&resolved_source) else {
            return;
        };
        if !layer.config.visible
            || coord.z < layer.config.min_zoom
            || coord.z > layer.config.max_zoom
        {
            let _ = self.event_tx.send(RasterTileEvent::TileUnavailable {
                source_id: resolved_source,
                coord,
            });
            return;
        }

        let now_secs = now_unix_secs();
        if let Ok(Some(cached)) = self.cache.get(&resolved_source, coord, now_secs)
            && let Ok(img) = image::load_from_memory_with_format(&cached.data, ImageFormat::Png)
        {
            let rgba_img = img.to_rgba8();
            let (width, height) = rgba_img.dimensions();
            let _ = self.event_tx.send(RasterTileEvent::TileReady {
                source_id: resolved_source,
                coord,
                width,
                height,
                rgba: rgba_img.into_raw(),
            });
            self.trigger_wakeup();
            return;
        }

        let flight_key = (resolved_source.clone(), coord);
        if !self.in_flight.insert(flight_key) {
            return;
        }

        let dataset = Arc::clone(&layer.dataset);
        let style = layer.config.style;
        let outcome_tx = self.outcome_tx.clone();
        let render_count = Arc::clone(&self.render_count);

        rayon::spawn(move || {
            let rendered = {
                match dataset.lock() {
                    Ok(mut ds) => ds.render_mercator_tile(coord, style),
                    Err(_) => None,
                }
            };
            render_count.fetch_add(1, Ordering::Relaxed);

            let outcome = if let Some(rgba) = rendered {
                match encode_rgba_png(&rgba, TILE_DIM, TILE_DIM) {
                    Ok(png) => RenderOutcome::Ready {
                        source_id: resolved_source,
                        coord,
                        rgba,
                        png,
                    },
                    Err(_) => RenderOutcome::Unavailable {
                        source_id: resolved_source,
                        coord,
                    },
                }
            } else {
                RenderOutcome::Unavailable {
                    source_id: resolved_source,
                    coord,
                }
            };
            let _ = outcome_tx.send(outcome);
        });
    }

    fn handle_outcome(&mut self, outcome: RenderOutcome) {
        match outcome {
            RenderOutcome::Ready {
                source_id,
                coord,
                rgba,
                png,
            } => {
                self.in_flight.remove(&(source_id.clone(), coord));
                let now_secs = now_unix_secs();
                if let Err(err) = self.cache.put(
                    &source_id,
                    coord,
                    &png,
                    None,
                    now_secs,
                    self.max_cache_bytes,
                ) {
                    tracing::warn!("Falha ao gravar tile raster no cache SQLite: {err}");
                }
                let _ = self.event_tx.send(RasterTileEvent::TileReady {
                    source_id,
                    coord,
                    width: TILE_DIM,
                    height: TILE_DIM,
                    rgba,
                });
                self.trigger_wakeup();
            }
            RenderOutcome::Unavailable { source_id, coord } => {
                self.in_flight.remove(&(source_id.clone(), coord));
                let _ = self
                    .event_tx
                    .send(RasterTileEvent::TileUnavailable { source_id, coord });
                self.trigger_wakeup();
            }
        }
    }

    fn trigger_wakeup(&self) {
        if let Some(cb) = &self.wakeup {
            cb();
        }
    }
}

fn encode_rgba_png(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, RasterError> {
    let mut out = Vec::new();
    let encoder = PngEncoder::new(&mut out);
    encoder.write_image(rgba, width, height, ColorType::Rgba8.into())?;
    Ok(out)
}

#[allow(clippy::cast_possible_wrap)]
fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}
