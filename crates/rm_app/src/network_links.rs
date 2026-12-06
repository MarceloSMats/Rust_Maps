//! Gerenciadores assíncronos de `KML <NetworkLink>` e camadas vetoriais `WFS` em tiles
//! com cache offline persistente em `SQLite`.

use crate::settings::PersistedNetworkLink;
use crossbeam_channel::{Receiver, Sender};
use rm_core::{
    AttrValue, Feature, GroundOverlay, LayerId, LayerStyle, NodeId, TreeNode, TreeNodeKind,
    VectorLayer, WorkspaceState,
};
use rm_crs::TileCoord;
use rm_io::{ImportError, KmlOptions, import_kml_or_kmz_bytes, parse_kml_network_links};
use rm_render::Camera2D;
use rm_tiles::{
    TileCache, WfsLayerConfig, WfsRawFeature, fetch_bytes_online, fetch_wfs_tile_cached,
};
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const MAX_WFS_TILES_PER_FRAME: usize = 12;

/// Estado atual de uma assinatura `KML <NetworkLink>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetworkLinkStatus {
    Idle,
    Loading,
    Loaded {
        feature_count: usize,
        from_cache: bool,
        nested_links: usize,
    },
    Error(String),
}

/// Entrada gerenciada para um `KML <NetworkLink>`.
#[derive(Debug, Clone)]
pub struct NetworkLinkEntry {
    pub config: PersistedNetworkLink,
    pub layer_id: Option<LayerId>,
    pub node_id: Option<NodeId>,
    pub status: NetworkLinkStatus,
    pub last_refresh: Option<Instant>,
}

struct NetworkLinkFetchEvent {
    id: String,
    result: Result<NetworkLinkPayload, String>,
}

struct NetworkLinkPayload {
    name: String,
    features: Vec<Feature>,
    embedded_icons: BTreeMap<String, Vec<u8>>,
    ground_overlays: Vec<GroundOverlay>,
    nested_links: usize,
    from_cache: bool,
}

/// Gerencia assinaturas `KML <NetworkLink>` com atualização periódica e cache offline em `SQLite`.
pub struct NetworkLinkManager {
    pub entries: Vec<NetworkLinkEntry>,
    pending_ids: HashSet<String>,
    tx: Sender<NetworkLinkFetchEvent>,
    rx: Receiver<NetworkLinkFetchEvent>,
    cache_path: Option<PathBuf>,
}

impl NetworkLinkManager {
    /// Cria o gerenciador com caminho opcional para o cache `SQLite`.
    #[must_use]
    pub fn new(cache_path: Option<PathBuf>) -> Self {
        let (tx, rx) = crossbeam_channel::unbounded();
        Self {
            entries: Vec::new(),
            pending_ids: HashSet::new(),
            tx,
            rx,
            cache_path,
        }
    }

    /// Sincroniza a lista de assinaturas a partir das configurações persistidas.
    pub fn sync_from_persisted(&mut self, configs: &[PersistedNetworkLink]) {
        for cfg in configs {
            if let Some(existing) = self.entries.iter_mut().find(|e| e.config.id == cfg.id) {
                existing.config = cfg.clone();
            } else {
                self.entries.push(NetworkLinkEntry {
                    config: cfg.clone(),
                    layer_id: None,
                    node_id: None,
                    status: NetworkLinkStatus::Idle,
                    last_refresh: None,
                });
            }
        }
        self.entries
            .retain(|e| configs.iter().any(|c| c.id == e.config.id));
    }

    /// Dispara imediatamente a atualização de um `NetworkLink` específico (ou fallback em cache offline).
    pub fn trigger_refresh(&mut self, id: &str, allow_online: bool, ctx: &egui::Context) {
        if self.pending_ids.contains(id) {
            return;
        }
        let Some(entry) = self.entries.iter_mut().find(|e| e.config.id == id) else {
            return;
        };
        entry.status = NetworkLinkStatus::Loading;
        self.pending_ids.insert(id.to_owned());

        let cfg = entry.config.clone();
        let cache_path = self.cache_path.clone();
        let tx = self.tx.clone();
        let wakeup = ctx.clone();

        std::thread::spawn(move || {
            let result = fetch_network_link_cached(&cfg, cache_path.as_deref(), allow_online);
            let _ = tx.send(NetworkLinkFetchEvent { id: cfg.id, result });
            wakeup.request_repaint();
        });
    }

    /// Verifica intervalos configurados para disparar atualizações periódicas ou carga inicial.
    pub fn tick_auto_refresh(&mut self, allow_online: bool, ctx: &egui::Context) {
        let mut to_refresh = Vec::new();
        for entry in &self.entries {
            if self.pending_ids.contains(&entry.config.id) {
                continue;
            }
            let due_initial = entry.last_refresh.is_none();
            let due_interval = allow_online
                && entry.config.refresh_interval_secs > 0
                && entry
                    .last_refresh
                    .is_some_and(|t| t.elapsed().as_secs() >= entry.config.refresh_interval_secs);
            if due_initial || due_interval {
                to_refresh.push(entry.config.id.clone());
            }
        }
        for id in to_refresh {
            self.trigger_refresh(&id, allow_online, ctx);
        }
    }

    /// Consome respostas concluídas e atualiza a camada correspondente em `WorkspaceState`.
    pub fn poll_updates(&mut self, workspace: &mut WorkspaceState) -> bool {
        let mut changed = false;
        while let Ok(ev) = self.rx.try_recv() {
            self.pending_ids.remove(&ev.id);
            let Some(idx) = self.entries.iter().position(|e| e.config.id == ev.id) else {
                continue;
            };
            self.entries[idx].last_refresh = Some(Instant::now());

            match ev.result {
                Ok(payload) => {
                    let existing = self.entries[idx].layer_id.zip(self.entries[idx].node_id);
                    let (lid, nid) =
                        ensure_workspace_layer(workspace, existing, &payload.name, idx + 2);
                    if let Some(layer) = workspace.layers.get_mut(&lid) {
                        layer.features = payload.features;
                        layer.embedded_icons = payload.embedded_icons;
                        layer.ground_overlays = payload.ground_overlays;
                        layer.bump_revision();
                    }
                    let feat_count = workspace.layers.get(&lid).map_or(0, |l| l.features.len());
                    self.entries[idx].layer_id = Some(lid);
                    self.entries[idx].node_id = Some(nid);
                    self.entries[idx].status = NetworkLinkStatus::Loaded {
                        feature_count: feat_count,
                        from_cache: payload.from_cache,
                        nested_links: payload.nested_links,
                    };
                    changed = true;
                }
                Err(err) => {
                    self.entries[idx].status = NetworkLinkStatus::Error(err);
                }
            }
        }
        changed
    }

    /// Remove uma assinatura `NetworkLink` e sua camada associada em `WorkspaceState`.
    pub fn remove_entry(&mut self, id: &str, workspace: &mut WorkspaceState) -> bool {
        self.pending_ids.remove(id);
        let Some(pos) = self.entries.iter().position(|e| e.config.id == id) else {
            return false;
        };
        let entry = self.entries.remove(pos);
        remove_workspace_layer(workspace, entry.layer_id, entry.node_id)
    }
}

/// Estado em tempo de execução de uma camada vetorial `WFS` em tiles.
#[derive(Debug, Clone)]
pub struct WfsLayerState {
    pub config: WfsLayerConfig,
    pub layer_id: Option<LayerId>,
    pub node_id: Option<NodeId>,
    pub feature_count: usize,
    pub from_cache: bool,
    pub last_error: Option<String>,
    requested_tiles: HashSet<TileCoord>,
    seen_keys: HashSet<String>,
}

struct WfsTileFetchEvent {
    id: String,
    coord: TileCoord,
    result: Result<rm_tiles::WfsTileFetchResult, String>,
}

/// Gerencia camadas vetoriais `WFS` carregadas por tile com cache `SQLite`.
pub struct WfsLayerManager {
    pub entries: Vec<WfsLayerState>,
    in_flight: HashSet<(String, TileCoord)>,
    tx: Sender<WfsTileFetchEvent>,
    rx: Receiver<WfsTileFetchEvent>,
    cache_path: Option<PathBuf>,
}

impl WfsLayerManager {
    /// Cria o gerenciador `WFS` com caminho opcional de cache `SQLite`.
    #[must_use]
    pub fn new(cache_path: Option<PathBuf>) -> Self {
        let (tx, rx) = crossbeam_channel::unbounded();
        Self {
            entries: Vec::new(),
            in_flight: HashSet::new(),
            tx,
            rx,
            cache_path,
        }
    }

    /// Sincroniza as camadas `WFS` configuradas a partir de `AppSettings`.
    pub fn sync_from_persisted(&mut self, configs: &[WfsLayerConfig]) {
        for cfg in configs {
            if let Some(existing) = self.entries.iter_mut().find(|e| e.config.id == cfg.id) {
                existing.config = cfg.clone();
            } else {
                self.entries.push(WfsLayerState {
                    config: cfg.clone(),
                    layer_id: None,
                    node_id: None,
                    feature_count: 0,
                    from_cache: false,
                    last_error: None,
                    requested_tiles: HashSet::new(),
                    seen_keys: HashSet::new(),
                });
            }
        }
        self.entries
            .retain(|e| configs.iter().any(|c| c.id == e.config.id));
    }

    /// Limpa os tiles já solicitados para forçar nova carga da camada `WFS`.
    pub fn refresh_layer(&mut self, id: &str, workspace: &mut WorkspaceState) -> bool {
        let Some(entry) = self.entries.iter_mut().find(|e| e.config.id == id) else {
            return false;
        };
        entry.requested_tiles.clear();
        entry.seen_keys.clear();
        entry.feature_count = 0;
        entry.last_error = None;
        if let Some(lid) = entry.layer_id
            && let Some(layer) = workspace.layers.get_mut(&lid)
        {
            layer.features.clear();
            layer.bump_revision();
            return true;
        }
        false
    }

    /// Solicita os tiles `WFS` visíveis no nível configurado da camada.
    pub fn request_visible_tiles(
        &mut self,
        camera: &Camera2D,
        allow_online: bool,
        ctx: &egui::Context,
    ) {
        let mut dispatched = 0usize;
        for entry in &mut self.entries {
            let z = entry.config.tile_zoom;
            if camera.zoom < f64::from(z.saturating_sub(3)) {
                continue;
            }
            let (_, visible) = camera.visible_tiles(z, z);
            for pt in visible {
                if dispatched >= MAX_WFS_TILES_PER_FRAME {
                    return;
                }
                if entry.requested_tiles.contains(&pt.coord)
                    || self
                        .in_flight
                        .contains(&(entry.config.id.clone(), pt.coord))
                {
                    continue;
                }
                entry.requested_tiles.insert(pt.coord);
                self.in_flight.insert((entry.config.id.clone(), pt.coord));
                dispatched += 1;

                let cfg = entry.config.clone();
                let coord = pt.coord;
                let cache_path = self.cache_path.clone();
                let tx = self.tx.clone();
                let wakeup = ctx.clone();

                std::thread::spawn(move || {
                    let result =
                        fetch_wfs_tile_cached(&cfg, coord, cache_path.as_deref(), allow_online);
                    let _ = tx.send(WfsTileFetchEvent {
                        id: cfg.id,
                        coord,
                        result,
                    });
                    wakeup.request_repaint();
                });
            }
        }
    }

    /// Consome tiles `WFS` concluídos, deduplica feições e atualiza `WorkspaceState`.
    pub fn poll_updates(&mut self, workspace: &mut WorkspaceState) -> bool {
        let mut changed = false;
        while let Ok(ev) = self.rx.try_recv() {
            self.in_flight.remove(&(ev.id.clone(), ev.coord));
            let Some(idx) = self.entries.iter().position(|e| e.config.id == ev.id) else {
                continue;
            };

            match ev.result {
                Ok(tile_res) => {
                    self.entries[idx].last_error = None;
                    self.entries[idx].from_cache = tile_res.from_cache;
                    let existing = self.entries[idx].layer_id.zip(self.entries[idx].node_id);
                    let name = self.entries[idx].config.name.clone();
                    let (lid, nid) = ensure_workspace_layer(workspace, existing, &name, idx + 4);
                    self.entries[idx].layer_id = Some(lid);
                    self.entries[idx].node_id = Some(nid);

                    let mut added_any = false;
                    if let Some(layer) = workspace.layers.get_mut(&lid) {
                        for raw in tile_res.features {
                            let dedup_key = wfs_feature_dedup_key(&raw);
                            if self.entries[idx].seen_keys.insert(dedup_key) {
                                layer.features.push(raw_wfs_to_feature(raw));
                                added_any = true;
                            }
                        }
                        if added_any {
                            layer.bump_revision();
                        }
                        self.entries[idx].feature_count = layer.features.len();
                    }
                    if added_any {
                        changed = true;
                    }
                }
                Err(err) => {
                    self.entries[idx].last_error = Some(err);
                }
            }
        }
        changed
    }

    /// Remove uma camada `WFS` e suas feições carregadas do `WorkspaceState`.
    pub fn remove_entry(&mut self, id: &str, workspace: &mut WorkspaceState) -> bool {
        self.in_flight.retain(|(eid, _)| eid != id);
        let Some(pos) = self.entries.iter().position(|e| e.config.id == id) else {
            return false;
        };
        let entry = self.entries.remove(pos);
        remove_workspace_layer(workspace, entry.layer_id, entry.node_id)
    }
}

fn fetch_network_link_cached(
    cfg: &PersistedNetworkLink,
    cache_path: Option<&Path>,
    allow_online: bool,
) -> Result<NetworkLinkPayload, String> {
    let cache_key = format!("netlink::{}", cfg.id);
    let mut from_cache = false;

    let bytes_opt = if allow_online {
        match fetch_bytes_online(&cfg.href) {
            Ok(bytes) => {
                if let Some(path) = cache_path
                    && let Ok(mut cache) = TileCache::open(path)
                {
                    let encoded = format!("HEX:{}", encode_hex(&bytes));
                    let _ = cache.put_kv(&cache_key, &encoded, now_unix_secs());
                }
                Some(bytes)
            }
            Err(online_err) => {
                let cached = load_cached_bytes(cache_path, &cache_key);
                if cached.is_some() {
                    from_cache = true;
                    cached
                } else {
                    return Err(online_err);
                }
            }
        }
    } else {
        from_cache = true;
        load_cached_bytes(cache_path, &cache_key)
    };

    let bytes = bytes_opt
        .ok_or_else(|| "Modo offline sem cópia em cache para este KML NetworkLink.".to_owned())?;

    let kml_text = String::from_utf8_lossy(&bytes);
    let nested_links = parse_kml_network_links(&kml_text).len();

    let opts = KmlOptions {
        style_index: 0,
        layer_name: Some(cfg.name.clone()),
    };

    match import_kml_or_kmz_bytes(&bytes, &opts) {
        Ok(res) => {
            let mut features = Vec::new();
            let mut embedded_icons = BTreeMap::new();
            let mut ground_overlays = Vec::new();
            for layer in res.layers {
                features.extend(layer.features);
                embedded_icons.extend(layer.embedded_icons);
                ground_overlays.extend(layer.ground_overlays);
            }
            Ok(NetworkLinkPayload {
                name: cfg.name.clone(),
                features,
                embedded_icons,
                ground_overlays,
                nested_links,
                from_cache,
            })
        }
        Err(ImportError::EmptyResult) if nested_links > 0 => Ok(NetworkLinkPayload {
            name: cfg.name.clone(),
            features: Vec::new(),
            embedded_icons: BTreeMap::new(),
            ground_overlays: Vec::new(),
            nested_links,
            from_cache,
        }),
        Err(err) => Err(err.to_string()),
    }
}

fn load_cached_bytes(cache_path: Option<&Path>, key: &str) -> Option<Vec<u8>> {
    let path = cache_path?;
    let cache = TileCache::open(path).ok()?;
    let val = cache.get_kv(key).ok()??;
    val.strip_prefix("HEX:").and_then(decode_hex)
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn decode_hex(hex: &str) -> Option<Vec<u8>> {
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(hex.len() / 2);
    for chunk in hex.as_bytes().as_chunks::<2>().0 {
        let s = std::str::from_utf8(chunk).ok()?;
        let byte = u8::from_str_radix(s, 16).ok()?;
        out.push(byte);
    }
    Some(out)
}

fn wfs_feature_dedup_key(raw: &WfsRawFeature) -> String {
    if let Some(fid) = &raw.fid
        && !fid.trim().is_empty()
    {
        return format!("fid:{fid}");
    }
    format!("geom:{:?}:{}", raw.geometry, raw.name)
}

fn raw_wfs_to_feature(raw: WfsRawFeature) -> Feature {
    let mut feat = Feature::new(raw.name, raw.geometry);
    for (k, v) in raw.properties {
        feat.attributes.insert(k, AttrValue::Text(v));
    }
    feat
}

fn ensure_workspace_layer(
    workspace: &mut WorkspaceState,
    existing: Option<(LayerId, NodeId)>,
    name: &str,
    style_idx: usize,
) -> (LayerId, NodeId) {
    if let Some((lid, nid)) = existing
        && workspace.layers.contains_key(&lid)
        && workspace.nodes.contains_key(&nid)
    {
        return (lid, nid);
    }
    let layer = VectorLayer::new_empty(name, LayerStyle::preset_for_index(style_idx));
    let lid = layer.id;
    let nid = NodeId::new();
    workspace.layers.insert(lid, layer);
    workspace.nodes.insert(
        nid,
        TreeNode {
            id: nid,
            parent: None,
            kind: TreeNodeKind::Layer(lid),
        },
    );
    workspace.root_children.push(nid);
    (lid, nid)
}

fn remove_workspace_layer(
    workspace: &mut WorkspaceState,
    layer_id: Option<LayerId>,
    node_id: Option<NodeId>,
) -> bool {
    let mut removed = false;
    if let Some(nid) = node_id {
        workspace.root_children.retain(|id| *id != nid);
        if workspace.nodes.remove(&nid).is_some() {
            removed = true;
        }
    }
    if let Some(lid) = layer_id
        && workspace.layers.remove(&lid).is_some()
    {
        removed = true;
    }
    removed
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}
