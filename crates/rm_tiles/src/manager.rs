//! Orquestrador assíncrono de tiles: cache local, fila HTTP com `ETag` e decodificação em `rayon`.

use crate::cache::{CacheError, CacheStats, TileCache};
use crate::geocode::{
    GeocodeProvider, GeocodeResult, build_geocode_url, geocode_cache_key, parse_nominatim_response,
    parse_photon_response,
};
use crate::http::{HttpClient, NetworkConfig};
use crate::metadata::{
    ImageryMetadata, build_esri_metadata_query_url, metadata_cache_key,
    parse_esri_metadata_response,
};
use crate::source::TileSource;
use crate::wayback::{
    WAYBACK_CONFIG_URL, WAYBACK_KV_CACHE_KEY, WAYBACK_TILEMAP_BASE, WaybackRelease,
    parse_tilemap_response, parse_wayback_config,
};
use crossbeam_channel::{Receiver, Sender, select};
use rm_crs::TileCoord;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::Semaphore;

const MAX_CONCURRENT_REQUESTS: usize = 6;
const AUTO_OFFLINE_THRESHOLD: u32 = 3;
const AUTO_OFFLINE_COOLDOWN: Duration = Duration::from_secs(15);
const GEOCODE_MIN_INTERVAL: Duration = Duration::from_millis(1100);

/// Estado atual de conectividade do gerenciador de tiles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConnectivityMode {
    #[default]
    Online,
    ManualOffline,
    AutoOffline,
}

/// Eventos entregues pelo `TileManager` para a thread de interface.
#[derive(Debug, Clone)]
pub enum TileEvent {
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
    StatusChanged {
        mode: ConnectivityMode,
        stats: CacheStats,
        last_error: Option<String>,
        active_backend: Option<String>,
    },
    ImageryMetadataReady {
        cache_key: String,
        metadata: Option<ImageryMetadata>,
    },
    WaybackCatalogReady {
        releases: Result<Vec<WaybackRelease>, String>,
        from_cache: bool,
    },
    WaybackLocalChangesReady {
        coord: TileCoord,
        release_nums: Vec<u32>,
    },
    GeocodeResultsReady {
        query: String,
        provider: GeocodeProvider,
        results: Result<Vec<GeocodeResult>, String>,
        from_cache: bool,
    },
    SourceAccessBlocked {
        source_id: String,
        status: u16,
        detail: String,
    },
}

/// Configuração inicial do `TileManager`.
#[derive(Debug, Clone, Default)]
pub struct ManagerConfig {
    pub cache_path: Option<PathBuf>,
    pub max_cache_bytes: u64,
    pub manual_offline: bool,
    pub network: NetworkConfig,
}

type TileKey = (String, TileCoord);

enum ManagerCmd {
    RequestTiles(Vec<(TileSource, TileCoord)>),
    SetManualOffline(bool),
    RetryOnline,
    UpdateNetworkConfig(NetworkConfig),
    SetMaxCacheBytes(u64),
    ClearCache,
    QueryImageryMetadata {
        source_id: String,
        metadata_url: String,
        lon: f64,
        lat: f64,
        zoom: u8,
    },
    LoadWaybackCatalog {
        force_refresh: bool,
    },
    QueryWaybackLocalChanges {
        release_nums: Vec<u32>,
        coord: TileCoord,
    },
    GeocodeSearch {
        query: String,
        provider: GeocodeProvider,
        base_override: Option<String>,
    },
    Shutdown,
}

enum FetchOutcome {
    Downloaded {
        data: Vec<u8>,
        etag: Option<String>,
        backend: &'static str,
    },
    NotModified {
        backend: &'static str,
    },
    HttpForbidden(String),
    HttpFailure,
    NetworkFailure(String),
}

struct FetchResult {
    key: TileKey,
    check_placeholder: bool,
    outcome: FetchOutcome,
}

struct DecodeResult {
    key: TileKey,
    from_cache: bool,
    raw_bytes: Vec<u8>,
    etag: Option<String>,
    decoded: Option<(u32, u32, Vec<u8>)>,
    is_placeholder: bool,
}

enum AuxFetchResult {
    Metadata {
        cache_key: String,
        metadata: Option<ImageryMetadata>,
    },
    WaybackCatalog {
        raw_json: Option<String>,
        releases: Result<Vec<WaybackRelease>, String>,
    },
    WaybackLocalChanges {
        coord: TileCoord,
        release_nums: Vec<u32>,
    },
    Geocode {
        query: String,
        provider: GeocodeProvider,
        cache_key: String,
        results: Result<Vec<GeocodeResult>, String>,
    },
}

/// Callback para acordar o loop de eventos da UI quando há novos tiles prontos.
pub type WakeupCallback = Arc<dyn Fn() + Send + Sync>;

/// Gerenciador de tiles não bloqueante (worker de cache + runtime `tokio` + pool `rayon`).
pub struct TileManager {
    cmd_tx: Sender<ManagerCmd>,
    event_rx: Receiver<TileEvent>,
    worker: Option<JoinHandle<()>>,
}

impl TileManager {
    /// Inicia o gerenciador em segundo plano.
    pub fn spawn(
        config: &ManagerConfig,
        wakeup: Option<WakeupCallback>,
    ) -> Result<Self, CacheError> {
        let cache = match &config.cache_path {
            Some(path) => TileCache::open(path)?,
            None => TileCache::open_in_memory()?,
        };

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("rm-http")
            .enable_all()
            .build()
            .map_err(CacheError::Io)?;

        let client = HttpClient::new(&config.network)
            .map_err(|err| CacheError::Io(std::io::Error::other(err)))?;
        let active_backend = Some(client.active_backend_label().to_owned());

        let (cmd_tx, cmd_rx) = crossbeam_channel::unbounded();
        let (event_tx, event_rx) = crossbeam_channel::unbounded();

        let max_cache_bytes = config.max_cache_bytes;
        let manual_offline = config.manual_offline;
        let worker = thread::Builder::new()
            .name("rm-tile-worker".to_owned())
            .spawn(move || {
                let mut state = WorkerState {
                    cache,
                    max_cache_bytes,
                    manual_offline,
                    consecutive_net_failures: 0,
                    auto_offline_until: None,
                    last_error: None,
                    active_backend,
                    in_flight: HashSet::new(),
                    revalidated: HashSet::new(),
                    last_geocode_at: None,
                    runtime,
                    client,
                    semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_REQUESTS)),
                    event_tx,
                    wakeup,
                };
                state.emit_status();
                state.run(&cmd_rx);
            })
            .map_err(CacheError::Io)?;

        Ok(Self {
            cmd_tx,
            event_rx,
            worker: Some(worker),
        })
    }

    /// Solicita o carregamento/cache de uma lista de tiles.
    pub fn request_tiles(&self, items: Vec<(TileSource, TileCoord)>) {
        if !items.is_empty() {
            let _ = self.cmd_tx.send(ManagerCmd::RequestTiles(items));
        }
    }

    /// Alterna o modo offline manual.
    pub fn set_manual_offline(&self, offline: bool) {
        let _ = self.cmd_tx.send(ManagerCmd::SetManualOffline(offline));
    }

    /// Tenta sair do modo offline automático imediatamente.
    pub fn retry_online(&self) {
        let _ = self.cmd_tx.send(ManagerCmd::RetryOnline);
    }

    /// Atualiza as configurações de rede (proxy/TLS/motor HTTP) em tempo real.
    pub fn update_network_config(&self, config: NetworkConfig) {
        let _ = self.cmd_tx.send(ManagerCmd::UpdateNetworkConfig(config));
    }

    /// Atualiza o limite máximo de tamanho do cache em bytes.
    pub fn set_max_cache_bytes(&self, max_bytes: u64) {
        let _ = self.cmd_tx.send(ManagerCmd::SetMaxCacheBytes(max_bytes));
    }

    /// Limpa todos os tiles armazenados no cache local.
    pub fn clear_cache(&self) {
        let _ = self.cmd_tx.send(ManagerCmd::ClearCache);
    }

    /// Consulta metadados da imagem de satélite sob uma coordenada e zoom.
    pub fn query_imagery_metadata(
        &self,
        source_id: String,
        metadata_url: String,
        lon: f64,
        lat: f64,
        zoom: u8,
    ) {
        let _ = self.cmd_tx.send(ManagerCmd::QueryImageryMetadata {
            source_id,
            metadata_url,
            lon,
            lat,
            zoom,
        });
    }

    /// Carrega (do cache local ou da rede) a lista de releases históricas do Esri Wayback.
    pub fn load_wayback_catalog(&self, force_refresh: bool) {
        let _ = self
            .cmd_tx
            .send(ManagerCmd::LoadWaybackCatalog { force_refresh });
    }

    /// Descobre quais releases do Esri Wayback têm alteração local para `coord`.
    pub fn query_wayback_local_changes(&self, release_nums: Vec<u32>, coord: TileCoord) {
        if !release_nums.is_empty() {
            let _ = self.cmd_tx.send(ManagerCmd::QueryWaybackLocalChanges {
                release_nums,
                coord,
            });
        }
    }

    /// Busca endereços ou lugares pelo provedor de geocodificação com cache `SQLite`.
    pub fn geocode_search(&self, query: &str, provider: GeocodeProvider) {
        let _ = self.cmd_tx.send(ManagerCmd::GeocodeSearch {
            query: query.to_owned(),
            provider,
            base_override: None,
        });
    }

    #[cfg(test)]
    fn geocode_search_with_base(
        &self,
        query: &str,
        provider: GeocodeProvider,
        base_override: &str,
    ) {
        let _ = self.cmd_tx.send(ManagerCmd::GeocodeSearch {
            query: query.to_owned(),
            provider,
            base_override: Some(base_override.to_owned()),
        });
    }

    /// Coleta todos os eventos pendentes sem bloquear.
    #[must_use]
    pub fn drain_events(&self) -> Vec<TileEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.event_rx.try_recv() {
            out.push(ev);
        }
        out
    }

    /// Tenta ler um evento com timeout (útil em testes).
    #[must_use]
    pub fn recv_timeout(&self, timeout: Duration) -> Option<TileEvent> {
        self.event_rx.recv_timeout(timeout).ok()
    }
}

impl Drop for TileManager {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(ManagerCmd::Shutdown);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

struct WorkerState {
    cache: TileCache,
    max_cache_bytes: u64,
    manual_offline: bool,
    consecutive_net_failures: u32,
    auto_offline_until: Option<Instant>,
    last_error: Option<String>,
    active_backend: Option<String>,
    in_flight: HashSet<TileKey>,
    revalidated: HashSet<TileKey>,
    last_geocode_at: Option<Instant>,
    runtime: tokio::runtime::Runtime,
    client: HttpClient,
    semaphore: Arc<Semaphore>,
    event_tx: Sender<TileEvent>,
    wakeup: Option<WakeupCallback>,
}

impl WorkerState {
    fn run(&mut self, cmd_rx: &Receiver<ManagerCmd>) {
        let (fetch_tx, fetch_rx) = crossbeam_channel::unbounded::<FetchResult>();
        let (decode_tx, decode_rx) = crossbeam_channel::unbounded::<DecodeResult>();
        let (aux_tx, aux_rx) = crossbeam_channel::unbounded::<AuxFetchResult>();

        loop {
            select! {
                recv(cmd_rx) -> msg => {
                    match msg {
                        Ok(ManagerCmd::RequestTiles(items)) => {
                            self.handle_requests(items, &fetch_tx, &decode_tx);
                        }
                        Ok(ManagerCmd::SetManualOffline(offline)) => {
                            self.manual_offline = offline;
                            if !offline {
                                self.consecutive_net_failures = 0;
                                self.auto_offline_until = None;
                                self.last_error = None;
                            }
                            self.emit_status();
                        }
                        Ok(ManagerCmd::RetryOnline) => {
                            self.consecutive_net_failures = 0;
                            self.auto_offline_until = None;
                            self.last_error = None;
                            self.emit_status();
                        }
                        Ok(ManagerCmd::UpdateNetworkConfig(cfg)) => {
                            match HttpClient::new(&cfg) {
                                Ok(new_client) => {
                                    self.active_backend =
                                        Some(new_client.active_backend_label().to_owned());
                                    self.client = new_client;
                                    self.consecutive_net_failures = 0;
                                    self.auto_offline_until = None;
                                    self.last_error = None;
                                }
                                Err(err) => {
                                    tracing::warn!("Falha ao aplicar configuração de rede: {err}");
                                    self.last_error = Some(err);
                                }
                            }
                            self.emit_status();
                        }
                        Ok(ManagerCmd::SetMaxCacheBytes(max_bytes)) => {
                            self.max_cache_bytes = max_bytes;
                            if self.cache.enforce_limit(max_bytes).is_ok() {
                                self.emit_status();
                            }
                        }
                        Ok(ManagerCmd::ClearCache) => {
                            self.revalidated.clear();
                            if self.cache.clear_all().is_ok() {
                                self.emit_status();
                            }
                        }
                        Ok(ManagerCmd::QueryImageryMetadata { source_id, metadata_url, lon, lat, zoom }) => {
                            self.handle_metadata_query(&source_id, &metadata_url, lon, lat, zoom, &aux_tx);
                        }
                        Ok(ManagerCmd::LoadWaybackCatalog { force_refresh }) => {
                            self.handle_wayback_catalog(force_refresh, &aux_tx);
                        }
                        Ok(ManagerCmd::QueryWaybackLocalChanges { release_nums, coord }) => {
                            self.handle_wayback_local_changes(release_nums, coord, &aux_tx);
                        }
                        Ok(ManagerCmd::GeocodeSearch {
                            query,
                            provider,
                            base_override,
                        }) => {
                            self.handle_geocode_search(
                                query,
                                provider,
                                base_override.as_deref(),
                                &aux_tx,
                            );
                        }
                        Ok(ManagerCmd::Shutdown) | Err(_) => break,
                    }
                }
                recv(fetch_rx) -> res => {
                    if let Ok(result) = res {
                        self.handle_fetch_result(result, &decode_tx);
                    }
                }
                recv(decode_rx) -> res => {
                    if let Ok(decoded) = res {
                        self.handle_decode_result(decoded);
                    }
                }
                recv(aux_rx) -> res => {
                    if let Ok(aux) = res {
                        self.handle_aux_result(aux);
                    }
                }
            }
        }
    }

    fn mode(&self) -> ConnectivityMode {
        if self.manual_offline {
            ConnectivityMode::ManualOffline
        } else if self
            .auto_offline_until
            .is_some_and(|until| Instant::now() < until)
        {
            ConnectivityMode::AutoOffline
        } else {
            ConnectivityMode::Online
        }
    }

    fn can_attempt_network(&mut self) -> bool {
        if self.manual_offline {
            return false;
        }
        if let Some(until) = self.auto_offline_until {
            if Instant::now() < until {
                return false;
            }
            // Cooldown expirou: tenta reconectar automaticamente.
            self.auto_offline_until = None;
            self.consecutive_net_failures = 0;
            self.emit_status();
        }
        true
    }

    fn handle_requests(
        &mut self,
        items: Vec<(TileSource, TileCoord)>,
        fetch_tx: &Sender<FetchResult>,
        decode_tx: &Sender<DecodeResult>,
    ) {
        let now = unix_now_secs();
        for (source, coord) in items {
            let key = (source.id.clone(), coord);
            if self.in_flight.contains(&key) {
                continue;
            }
            let check_placeholder = is_arcgis_url(&source.url_template);

            match self.cache.get(&source.id, coord, now) {
                Ok(Some(cached)) => {
                    Self::spawn_decode(
                        key.clone(),
                        true,
                        cached.data,
                        None,
                        check_placeholder,
                        decode_tx.clone(),
                    );
                    if let Some(etag) = cached.etag
                        && !self.revalidated.contains(&key)
                        && self.can_attempt_network()
                    {
                        self.revalidated.insert(key.clone());
                        self.spawn_http_fetch(&source, coord, Some(etag), fetch_tx.clone());
                    }
                }
                Ok(None) => {
                    if self.can_attempt_network() {
                        self.spawn_http_fetch(&source, coord, None, fetch_tx.clone());
                    } else {
                        self.send_event(TileEvent::TileUnavailable {
                            source_id: key.0,
                            coord: key.1,
                        });
                    }
                }
                Err(err) => {
                    tracing::warn!("Erro ao consultar cache de tiles: {err}");
                    self.send_event(TileEvent::TileUnavailable {
                        source_id: key.0,
                        coord: key.1,
                    });
                }
            }
        }
    }

    fn spawn_http_fetch(
        &mut self,
        source: &TileSource,
        coord: TileCoord,
        etag: Option<String>,
        fetch_tx: Sender<FetchResult>,
    ) {
        let key = (source.id.clone(), coord);
        self.in_flight.insert(key.clone());

        let url = source.format_url(coord);
        let check_placeholder = is_arcgis_url(&url);
        let client = self.client.clone();
        let semaphore = Arc::clone(&self.semaphore);

        self.runtime.spawn(async move {
            let Ok(_permit) = semaphore.acquire_owned().await else {
                return;
            };
            let outcome = fetch_once(&client, &url, etag.as_deref()).await;
            let _ = fetch_tx.send(FetchResult {
                key,
                check_placeholder,
                outcome,
            });
        });
    }

    fn handle_fetch_result(&mut self, result: FetchResult, decode_tx: &Sender<DecodeResult>) {
        let now = unix_now_secs();

        match result.outcome {
            FetchOutcome::Downloaded {
                data,
                etag,
                backend,
            } => {
                let backend_changed = self.active_backend.as_deref() != Some(backend);
                self.active_backend = Some(backend.to_owned());
                self.last_error = None;
                let emitted = self.record_network_success();
                if backend_changed && !emitted {
                    self.emit_status();
                }
                Self::spawn_decode(
                    result.key,
                    false,
                    data,
                    etag,
                    result.check_placeholder,
                    decode_tx.clone(),
                );
            }
            FetchOutcome::NotModified { backend } => {
                self.in_flight.remove(&result.key);
                let backend_changed = self.active_backend.as_deref() != Some(backend);
                self.active_backend = Some(backend.to_owned());
                self.last_error = None;
                let emitted = self.record_network_success();
                if backend_changed && !emitted {
                    self.emit_status();
                }
                let _ = self.cache.touch(&result.key.0, result.key.1, now);
            }
            FetchOutcome::HttpFailure => {
                self.in_flight.remove(&result.key);
                // Erro HTTP (ex.: 404 em oceano) indica servidor acessível, mas tile ausente.
                let _ = self.record_network_success();
                self.send_event(TileEvent::TileUnavailable {
                    source_id: result.key.0,
                    coord: result.key.1,
                });
            }
            FetchOutcome::HttpForbidden(detail) => {
                self.in_flight.remove(&result.key);
                // HTTP 403 indica bloqueio específico de política/proxy na fonte, não ausência global de rede.
                let _ = self.record_network_success();
                self.send_event(TileEvent::SourceAccessBlocked {
                    source_id: result.key.0.clone(),
                    status: 403,
                    detail,
                });
                self.send_event(TileEvent::TileUnavailable {
                    source_id: result.key.0,
                    coord: result.key.1,
                });
            }
            FetchOutcome::NetworkFailure(msg) => {
                self.in_flight.remove(&result.key);
                let err_changed = self.last_error.as_deref() != Some(msg.as_str());
                self.last_error = Some(msg);
                let emitted = self.record_network_failure();
                if err_changed && !emitted {
                    self.emit_status();
                }
                self.send_event(TileEvent::TileUnavailable {
                    source_id: result.key.0,
                    coord: result.key.1,
                });
            }
        }
    }

    fn handle_decode_result(&mut self, res: DecodeResult) {
        self.in_flight.remove(&res.key);
        let now = unix_now_secs();

        if res.is_placeholder || res.decoded.is_none() {
            if res.from_cache {
                let _ = self.cache.delete(&res.key.0, res.key.1);
                self.emit_status();
            }
            self.send_event(TileEvent::TileUnavailable {
                source_id: res.key.0,
                coord: res.key.1,
            });
            return;
        }

        if !res.from_cache {
            if let Err(err) = self.cache.put(
                &res.key.0,
                res.key.1,
                &res.raw_bytes,
                res.etag.as_deref(),
                now,
                self.max_cache_bytes,
            ) {
                tracing::warn!("Erro ao salvar tile no cache: {err}");
            }
            self.emit_status();
        }

        if let Some((width, height, rgba)) = res.decoded {
            self.send_event(TileEvent::TileReady {
                source_id: res.key.0,
                coord: res.key.1,
                width,
                height,
                rgba,
            });
        }
    }

    fn spawn_decode(
        key: TileKey,
        from_cache: bool,
        bytes: Vec<u8>,
        etag: Option<String>,
        check_placeholder: bool,
        decode_tx: Sender<DecodeResult>,
    ) {
        rayon::spawn(move || {
            let (decoded, is_placeholder) = match image::load_from_memory(&bytes) {
                Ok(img) => {
                    let rgba = img.to_rgba8();
                    let placeholder =
                        check_placeholder && is_esri_placeholder_image(&rgba, bytes.len());
                    if placeholder {
                        (None, true)
                    } else {
                        let (width, height) = rgba.dimensions();
                        (Some((width, height, rgba.into_raw())), false)
                    }
                }
                Err(_) => (None, false),
            };
            let _ = decode_tx.send(DecodeResult {
                key,
                from_cache,
                raw_bytes: bytes,
                etag,
                decoded,
                is_placeholder,
            });
        });
    }

    fn handle_metadata_query(
        &mut self,
        source_id: &str,
        metadata_url: &str,
        lon: f64,
        lat: f64,
        zoom: u8,
        aux_tx: &Sender<AuxFetchResult>,
    ) {
        let key = metadata_cache_key(source_id, lon, lat, zoom);
        if let Ok(Some(cached_json)) = self.cache.get_imagery_metadata(&key)
            && let Ok(meta) = serde_json::from_str::<ImageryMetadata>(&cached_json)
        {
            self.send_event(TileEvent::ImageryMetadataReady {
                cache_key: key,
                metadata: Some(meta),
            });
            return;
        }

        if !self.can_attempt_network() {
            self.send_event(TileEvent::ImageryMetadataReady {
                cache_key: key,
                metadata: None,
            });
            return;
        }

        let url = build_esri_metadata_query_url(metadata_url, lon, lat);
        let source_owned = source_id.to_owned();
        let client = self.client.clone();
        let tx = aux_tx.clone();

        self.runtime.spawn(async move {
            let metadata = match client.get(&url, None).await {
                Ok(resp) if (200..300).contains(&resp.status) => {
                    let body = String::from_utf8_lossy(&resp.body);
                    parse_esri_metadata_response(&source_owned, &body, zoom)
                }
                _ => None,
            };
            let _ = tx.send(AuxFetchResult::Metadata {
                cache_key: key,
                metadata,
            });
        });
    }

    fn handle_wayback_catalog(&mut self, force_refresh: bool, aux_tx: &Sender<AuxFetchResult>) {
        if !force_refresh
            && let Ok(Some(cached)) = self.cache.get_kv(WAYBACK_KV_CACHE_KEY)
            && let Ok(list) = parse_wayback_config(&cached)
        {
            self.send_event(TileEvent::WaybackCatalogReady {
                releases: Ok(list),
                from_cache: true,
            });
            return;
        }

        if !self.can_attempt_network() {
            self.send_event(TileEvent::WaybackCatalogReady {
                releases: Err(
                    "Catálogo Wayback indisponível offline (nenhum cache salvo ainda).".to_owned(),
                ),
                from_cache: false,
            });
            return;
        }

        let client = self.client.clone();
        let tx = aux_tx.clone();
        self.runtime.spawn(async move {
            let res = match client.get(WAYBACK_CONFIG_URL, None).await {
                Ok(resp) if (200..300).contains(&resp.status) => {
                    let body = String::from_utf8_lossy(&resp.body).into_owned();
                    match parse_wayback_config(&body) {
                        Ok(list) => (Some(body), Ok(list)),
                        Err(err) => (None, Err(err)),
                    }
                }
                Ok(resp) => (
                    None,
                    Err(format!("Servidor Wayback retornou HTTP {}", resp.status)),
                ),
                Err(e) => (None, Err(format!("Falha de rede ao buscar Wayback: {e}"))),
            };
            let _ = tx.send(AuxFetchResult::WaybackCatalog {
                raw_json: res.0,
                releases: res.1,
            });
        });
    }

    fn handle_wayback_local_changes(
        &mut self,
        release_nums: Vec<u32>,
        coord: TileCoord,
        aux_tx: &Sender<AuxFetchResult>,
    ) {
        let kv_key = format!("wb_local:{}:{}:{}", coord.z, coord.x, coord.y);
        if let Ok(Some(cached)) = self.cache.get_kv(&kv_key) {
            let parsed: Vec<u32> = cached
                .split(',')
                .filter_map(|s| s.trim().parse::<u32>().ok())
                .collect();
            if !parsed.is_empty() {
                self.send_event(TileEvent::WaybackLocalChangesReady {
                    coord,
                    release_nums: parsed,
                });
                return;
            }
        }

        if !self.can_attempt_network() {
            self.send_event(TileEvent::WaybackLocalChangesReady {
                coord,
                release_nums,
            });
            return;
        }

        let client = self.client.clone();
        let tx = aux_tx.clone();
        self.runtime.spawn(async move {
            let mut desc = release_nums;
            desc.sort_unstable_by(|a, b| b.cmp(a));
            let mut changed = Vec::new();
            let mut idx = 0usize;
            let mut steps = 0usize;

            while idx < desc.len() && steps < 24 {
                steps += 1;
                let rel = desc[idx];
                let url = format!(
                    "{WAYBACK_TILEMAP_BASE}/{rel}/{}/{}/{}",
                    coord.z, coord.y, coord.x
                );
                let Ok(resp) = client.get(&url, None).await else {
                    break;
                };
                if !(200..300).contains(&resp.status) {
                    idx += 1;
                    continue;
                }
                let body = String::from_utf8_lossy(&resp.body);
                let (present, prev) = parse_tilemap_response(&body);
                if present {
                    changed.push(rel);
                }
                if let Some(target_prev) = prev {
                    if let Some(next_idx) = desc.iter().position(|&r| r <= target_prev) {
                        if next_idx > idx {
                            idx = next_idx;
                        } else {
                            idx += 1;
                        }
                    } else {
                        break;
                    }
                } else {
                    idx += 1;
                }
            }

            if changed.is_empty() {
                changed = desc;
            }
            let _ = tx.send(AuxFetchResult::WaybackLocalChanges {
                coord,
                release_nums: changed,
            });
        });
    }

    fn handle_geocode_search(
        &mut self,
        query: String,
        provider: GeocodeProvider,
        base_override: Option<&str>,
        aux_tx: &Sender<AuxFetchResult>,
    ) {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            self.send_event(TileEvent::GeocodeResultsReady {
                query,
                provider,
                results: Ok(Vec::new()),
                from_cache: false,
            });
            return;
        }

        let cache_key = geocode_cache_key(provider, trimmed);
        if let Ok(Some(cached_json)) = self.cache.get_kv(&cache_key)
            && let Ok(results) = serde_json::from_str::<Vec<GeocodeResult>>(&cached_json)
        {
            self.send_event(TileEvent::GeocodeResultsReady {
                query,
                provider,
                results: Ok(results),
                from_cache: true,
            });
            return;
        }

        if !self.can_attempt_network() {
            self.send_event(TileEvent::GeocodeResultsReady {
                query,
                provider,
                results: Err(
                    "Busca online indisponível no modo offline (sem resultado em cache)."
                        .to_owned(),
                ),
                from_cache: false,
            });
            return;
        }

        let now = Instant::now();
        let scheduled_at = match self.last_geocode_at {
            Some(prev) => {
                let earliest = prev + GEOCODE_MIN_INTERVAL;
                if earliest > now { earliest } else { now }
            }
            None => now,
        };
        self.last_geocode_at = Some(scheduled_at);
        let wait_duration = scheduled_at.saturating_duration_since(now);

        let url = build_geocode_url(provider, base_override, trimmed);
        let client = self.client.clone();
        let tx = aux_tx.clone();
        self.runtime.spawn(async move {
            if !wait_duration.is_zero() {
                tokio::time::sleep(wait_duration).await;
            }
            let results = fetch_geocode(&client, &url, provider).await;
            let _ = tx.send(AuxFetchResult::Geocode {
                query,
                provider,
                cache_key,
                results,
            });
        });
    }

    fn handle_aux_result(&mut self, aux: AuxFetchResult) {
        let now = unix_now_secs();
        match aux {
            AuxFetchResult::Metadata {
                cache_key,
                metadata,
            } => {
                if let Some(ref meta) = metadata
                    && let Ok(json) = serde_json::to_string(meta)
                {
                    let _ = self.cache.put_imagery_metadata(&cache_key, &json, now);
                }
                self.send_event(TileEvent::ImageryMetadataReady {
                    cache_key,
                    metadata,
                });
            }
            AuxFetchResult::WaybackCatalog { raw_json, releases } => {
                if let Some(raw) = raw_json {
                    let _ = self.cache.put_kv(WAYBACK_KV_CACHE_KEY, &raw, now);
                }
                self.send_event(TileEvent::WaybackCatalogReady {
                    releases,
                    from_cache: false,
                });
            }
            AuxFetchResult::WaybackLocalChanges {
                coord,
                release_nums,
            } => {
                let kv_key = format!("wb_local:{}:{}:{}", coord.z, coord.x, coord.y);
                let joined: Vec<String> = release_nums.iter().map(u32::to_string).collect();
                let _ = self.cache.put_kv(&kv_key, &joined.join(","), now);
                self.send_event(TileEvent::WaybackLocalChangesReady {
                    coord,
                    release_nums,
                });
            }
            AuxFetchResult::Geocode {
                query,
                provider,
                cache_key,
                results,
            } => {
                if let Ok(ref list) = results
                    && let Ok(json) = serde_json::to_string(list)
                {
                    let _ = self.cache.put_kv(&cache_key, &json, now);
                }
                self.send_event(TileEvent::GeocodeResultsReady {
                    query,
                    provider,
                    results,
                    from_cache: false,
                });
            }
        }
    }

    fn record_network_success(&mut self) -> bool {
        let changed = self.consecutive_net_failures > 0 || self.auto_offline_until.is_some();
        self.consecutive_net_failures = 0;
        self.auto_offline_until = None;
        if changed {
            self.emit_status();
        }
        changed
    }

    fn record_network_failure(&mut self) -> bool {
        if self.manual_offline {
            return false;
        }
        self.consecutive_net_failures = self.consecutive_net_failures.saturating_add(1);
        if self.consecutive_net_failures >= AUTO_OFFLINE_THRESHOLD
            && self.auto_offline_until.is_none()
        {
            self.auto_offline_until = Some(Instant::now() + AUTO_OFFLINE_COOLDOWN);
            self.emit_status();
            return true;
        }
        false
    }

    fn emit_status(&self) {
        self.send_event(TileEvent::StatusChanged {
            mode: self.mode(),
            stats: self.cache.stats(),
            last_error: self.last_error.clone(),
            active_backend: self.active_backend.clone(),
        });
    }

    fn send_event(&self, ev: TileEvent) {
        if self.event_tx.send(ev).is_ok()
            && let Some(cb) = &self.wakeup
        {
            cb();
        }
    }
}

async fn fetch_geocode(
    client: &HttpClient,
    url: &str,
    provider: GeocodeProvider,
) -> Result<Vec<GeocodeResult>, String> {
    let resp = client
        .get(url, None)
        .await
        .map_err(|e| format!("Falha de rede na geocodificação: {e}"))?;
    if !(200..300).contains(&resp.status) {
        return Err(format!(
            "Servidor de geocodificação retornou HTTP {}",
            resp.status
        ));
    }
    let body = String::from_utf8_lossy(&resp.body);
    match provider {
        GeocodeProvider::Nominatim => parse_nominatim_response(&body),
        GeocodeProvider::Photon => parse_photon_response(&body),
    }
}

async fn fetch_once(client: &HttpClient, url: &str, etag: Option<&str>) -> FetchOutcome {
    match client.get(url, etag).await {
        Ok(resp) => {
            if resp.status == 304 {
                FetchOutcome::NotModified {
                    backend: resp.backend_used,
                }
            } else if (200..300).contains(&resp.status) {
                FetchOutcome::Downloaded {
                    data: resp.body,
                    etag: resp.etag,
                    backend: resp.backend_used,
                }
            } else if resp.status == 403 {
                tracing::warn!("Acesso HTTP 403 ao buscar {url}");
                FetchOutcome::HttpForbidden(
                    "Acesso bloqueado pelo proxy/firewall (HTTP 403). Verifique User-Agent compatível ou políticas da rede.".to_owned(),
                )
            } else {
                FetchOutcome::HttpFailure
            }
        }
        Err(err) => {
            tracing::warn!("Falha HTTP ao buscar {url}: {err}");
            FetchOutcome::NetworkFailure(err.message)
        }
    }
}

fn is_arcgis_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.contains("arcgisonline.com")
        || lower.contains("arcgis.com")
        || lower.contains("mapserver/tile")
}

/// Detecta tiles placeholder padrão do `ArcGIS`/`Esri` ("Map data not yet available")
/// retornados com `HTTP 200` quando não há imagens na escala solicitada.
#[must_use]
pub fn is_esri_placeholder_image(rgba: &image::RgbaImage, raw_len: usize) -> bool {
    if rgba.dimensions() != (256, 256) || raw_len >= 16_000 {
        return false;
    }

    let pixel_stats = |x: u32, y: u32| -> (u32, u8) {
        let p = rgba.get_pixel(x, y).0;
        let max_c = p[0].max(p[1]).max(p[2]);
        let min_c = p[0].min(p[1]).min(p[2]);
        let luma = (u32::from(p[0]) * 299 + u32::from(p[1]) * 587 + u32::from(p[2]) * 114) / 1000;
        (luma, max_c - min_c)
    };

    let (bg_luma, bg_chroma) = pixel_stats(0, 0);

    // O placeholder do Esri tem fundo cinza claro com baixo chroma.
    let is_light_bg = (150..=255).contains(&bg_luma) && bg_chroma <= 15;

    if !is_light_bg {
        return false;
    }

    // Verifica se os cantos têm a mesma cor do fundo (sem texto nas bordas).
    for (cx, cy) in [(255, 0), (0, 255), (255, 255), (0, 0)] {
        let (luma, chroma) = pixel_stats(cx, cy);
        if chroma > 12 || luma.abs_diff(bg_luma) > 10 {
            return false;
        }
    }

    // Conta pixels: fundo (próximo ao bg), texto escuro (bastante menor que bg), outros.
    let mut bg_count: u32 = 0;
    let mut dark_count: u32 = 0;

    for chunk in rgba.as_raw().as_chunks::<4>().0 {
        let max_c = chunk[0].max(chunk[1]).max(chunk[2]);
        let min_c = chunk[0].min(chunk[1]).min(chunk[2]);
        let chroma = max_c - min_c;
        let luma =
            (u32::from(chunk[0]) * 299 + u32::from(chunk[1]) * 587 + u32::from(chunk[2]) * 114)
                / 1000;

        if luma.abs_diff(bg_luma) <= 15 && chroma <= 15 {
            bg_count += 1;
        } else if luma + 40 <= bg_luma && chroma <= 25 {
            dark_count += 1;
        }
    }

    let total: u32 = 256 * 256;

    // Pelo menos 90% dos pixels são fundo ou texto escuro (sem cores vivas).
    let mostly_bg_or_text = (bg_count + dark_count) * 1000 >= total * 990;

    // Pelo menos 0.1% dos pixels é texto escuro.
    let has_dark_text = dark_count * 1000 >= total;

    mostly_bg_or_text && has_dark_text
}

#[allow(clippy::cast_possible_wrap)]
fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::DEFAULT_MAX_CACHE_BYTES;
    use crate::source::{SourceCategory, TileScheme};
    use std::io::Cursor;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn sample_png_bytes() -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([20, 140, 220, 255]));
        let mut buf = Cursor::new(Vec::new());
        img.write_to(&mut buf, image::ImageFormat::Png)
            .expect("codifica png");
        buf.into_inner()
    }

    fn wait_for_ready(mgr: &TileManager) -> (u32, u32, Vec<u8>) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Some(TileEvent::TileReady {
                width,
                height,
                rgba,
                ..
            }) = mgr.recv_timeout(Duration::from_millis(200))
            {
                return (width, height, rgba);
            }
        }
        panic!("timeout aguardando TileReady");
    }

    struct TestServer {
        addr: std::net::SocketAddr,
        hit_count: Arc<AtomicUsize>,
        not_modified_count: Arc<AtomicUsize>,
        rt: tokio::runtime::Runtime,
        task: tokio::task::JoinHandle<()>,
    }

    fn start_test_tile_server(body: Vec<u8>) -> TestServer {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("rt teste");
        let hit_count = Arc::new(AtomicUsize::new(0));
        let not_modified_count = Arc::new(AtomicUsize::new(0));

        let listener = rt.block_on(TcpListener::bind("127.0.0.1:0")).expect("bind");
        let addr = listener.local_addr().expect("addr");

        let hits = Arc::clone(&hit_count);
        let nm = Arc::clone(&not_modified_count);
        let task = rt.spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let hits = Arc::clone(&hits);
                let nm = Arc::clone(&nm);
                let png = body.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    hits.fetch_add(1, Ordering::SeqCst);
                    let has_etag = req.lines().any(|l| {
                        l.to_ascii_lowercase().starts_with("if-none-match:")
                            && l.contains("\"t1\"")
                    });
                    if has_etag {
                        nm.fetch_add(1, Ordering::SeqCst);
                        let _ = sock
                            .write_all(b"HTTP/1.1 304 Not Modified\r\nETag: \"t1\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                    } else {
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nETag: \"t1\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            png.len()
                        );
                        let _ = sock.write_all(header.as_bytes()).await;
                        let _ = sock.write_all(&png).await;
                    }
                });
            }
        });

        TestServer {
            addr,
            hit_count,
            not_modified_count,
            rt,
            task,
        }
    }

    #[test]
    fn fluxo_online_etag_e_offline_sqlite() {
        let dir = std::env::temp_dir().join("rustmaps_test_manager");
        let _ = std::fs::remove_dir_all(&dir);
        let db_path = dir.join("cache.sqlite");
        let server = start_test_tile_server(sample_png_bytes());

        let source = TileSource {
            id: "local-test".to_owned(),
            name: "Teste Local".to_owned(),
            category: SourceCategory::Basemap,
            url_template: format!("http://{}/{{z}}/{{x}}/{{y}}.png", server.addr),
            subdomains: Vec::new(),
            scheme: TileScheme::Xyz,
            min_zoom: 0,
            max_zoom: 5,
            attribution: "© Teste".to_owned(),
            built_in: false,
        };
        let coord = TileCoord::new(1, 0, 1);

        // 1. Primeira execução online: baixa do servidor HTTP e grava no SQLite.
        {
            let mgr = TileManager::spawn(
                &ManagerConfig {
                    cache_path: Some(db_path.clone()),
                    max_cache_bytes: DEFAULT_MAX_CACHE_BYTES,
                    manual_offline: false,
                    ..Default::default()
                },
                None,
            )
            .expect("spawn 1");
            mgr.request_tiles(vec![(source.clone(), coord)]);
            let (w, h, rgba) = wait_for_ready(&mgr);
            assert_eq!((w, h), (2, 2));
            assert_eq!(&rgba[..4], &[20, 140, 220, 255]);
            assert_eq!(server.hit_count.load(Ordering::SeqCst), 1);
        }

        // 2. Segunda execução online: entrega imediato do cache e revalida com If-None-Match -> 304.
        {
            let mgr = TileManager::spawn(
                &ManagerConfig {
                    cache_path: Some(db_path.clone()),
                    max_cache_bytes: DEFAULT_MAX_CACHE_BYTES,
                    manual_offline: false,
                    ..Default::default()
                },
                None,
            )
            .expect("spawn 2");
            mgr.request_tiles(vec![(source.clone(), coord)]);
            let (w, h, _) = wait_for_ready(&mgr);
            assert_eq!((w, h), (2, 2));

            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline && server.not_modified_count.load(Ordering::SeqCst) == 0
            {
                thread::sleep(Duration::from_millis(25));
            }
            assert_eq!(server.not_modified_count.load(Ordering::SeqCst), 1);
        }

        // 3. Desliga o servidor e abre em modo offline manual: continua servindo do SQLite.
        server.task.abort();
        drop(server.rt);
        {
            let mgr = TileManager::spawn(
                &ManagerConfig {
                    cache_path: Some(db_path),
                    max_cache_bytes: DEFAULT_MAX_CACHE_BYTES,
                    manual_offline: true,
                    ..Default::default()
                },
                None,
            )
            .expect("spawn offline");
            mgr.request_tiles(vec![(source, coord)]);
            let (w, h, rgba) = wait_for_ready(&mgr);
            assert_eq!((w, h), (2, 2));
            assert_eq!(&rgba[..4], &[20, 140, 220, 255]);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn detecta_e_descarta_placeholder_esri_sem_gravar_no_cache() {
        let dir = std::env::temp_dir().join("rustmaps_test_placeholder");
        let _ = std::fs::remove_dir_all(&dir);
        let db_path = dir.join("cache.sqlite");

        // Gera tile 256x256 cinza claro uniforme com leve texto escuro simulado ("Map data not yet available").
        let mut img = image::RgbaImage::from_pixel(256, 256, image::Rgba([204, 204, 204, 255]));
        for y in 120..136 {
            for x in 40..216 {
                if (x + y) % 5 == 0 {
                    img.put_pixel(x, y, image::Rgba([130, 130, 130, 255]));
                }
            }
        }
        let mut buf = Cursor::new(Vec::new());
        img.write_to(&mut buf, image::ImageFormat::Png).unwrap();
        let placeholder_bytes = buf.into_inner();
        assert!(is_esri_placeholder_image(&img, placeholder_bytes.len()));

        // Um tile de satélite colorido real não deve ser marcado como placeholder.
        let mut real_img = image::RgbaImage::from_pixel(256, 256, image::Rgba([32, 95, 45, 255]));
        real_img.put_pixel(10, 10, image::Rgba([180, 110, 40, 255]));
        assert!(!is_esri_placeholder_image(&real_img, 4500));

        let server = start_test_tile_server(placeholder_bytes);
        let arcgis_like_source = TileSource {
            id: "esri-sim".to_owned(),
            name: "Esri Simulado".to_owned(),
            category: SourceCategory::Basemap,
            // Contém MapServer/tile para disparar detecção ArcGIS.
            url_template: format!("http://{}/MapServer/tile/{{z}}/{{y}}/{{x}}", server.addr),
            subdomains: Vec::new(),
            scheme: TileScheme::Xyz,
            min_zoom: 0,
            max_zoom: 19,
            attribution: "© Esri".to_owned(),
            built_in: true,
        };
        let coord = TileCoord::new(19, 100, 100);

        {
            let mgr = TileManager::spawn(
                &ManagerConfig {
                    cache_path: Some(db_path.clone()),
                    max_cache_bytes: DEFAULT_MAX_CACHE_BYTES,
                    manual_offline: false,
                    ..Default::default()
                },
                None,
            )
            .expect("spawn");
            mgr.request_tiles(vec![(arcgis_like_source, coord)]);

            let deadline = Instant::now() + Duration::from_secs(5);
            let mut got_unavailable = false;
            while Instant::now() < deadline {
                match mgr.recv_timeout(Duration::from_millis(150)) {
                    Some(TileEvent::TileUnavailable { coord: c, .. }) if c == coord => {
                        got_unavailable = true;
                        break;
                    }
                    Some(TileEvent::TileReady { .. }) => {
                        panic!("tile placeholder não deve gerar TileReady");
                    }
                    _ => {}
                }
            }
            assert!(got_unavailable, "esperava TileUnavailable para placeholder");
        }

        // Verifica que nada foi gravado no cache SQLite.
        let mut cache = TileCache::open(&db_path).expect("abrir cache");
        assert!(cache.get("esri-sim", coord, 0).unwrap().is_none());

        server.task.abort();
        drop(server.rt);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn wait_for_geocode(
        mgr: &TileManager,
    ) -> (
        String,
        GeocodeProvider,
        Result<Vec<GeocodeResult>, String>,
        bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Some(TileEvent::GeocodeResultsReady {
                query,
                provider,
                results,
                from_cache,
            }) = mgr.recv_timeout(Duration::from_millis(200))
            {
                return (query, provider, results, from_cache);
            }
        }
        panic!("timeout aguardando GeocodeResultsReady");
    }

    #[test]
    fn geocode_consulta_online_e_cache_offline_sqlite() {
        let dir = std::env::temp_dir().join("rustmaps_test_geocode");
        let _ = std::fs::remove_dir_all(&dir);
        let db_path = dir.join("cache.sqlite");

        let json_body = r#"[{
            "lat": "-23.5506507",
            "lon": "-46.6333824",
            "display_name": "São Paulo, Brasil",
            "type": "administrative",
            "addresstype": "city",
            "boundingbox": ["-24.0", "-23.3", "-46.8", "-46.3"]
        }]"#
        .to_owned();

        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("rt teste");
        let hit_count = Arc::new(AtomicUsize::new(0));
        let listener = rt.block_on(TcpListener::bind("127.0.0.1:0")).expect("bind");
        let addr = listener.local_addr().expect("addr");
        let hits = Arc::clone(&hit_count);
        let task = rt.spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let hits = Arc::clone(&hits);
                let payload = json_body.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = sock.read(&mut buf).await;
                    hits.fetch_add(1, Ordering::SeqCst);
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        payload.len()
                    );
                    let _ = sock.write_all(header.as_bytes()).await;
                    let _ = sock.write_all(payload.as_bytes()).await;
                });
            }
        });

        // 1. Consulta online: busca HTTP, parseia e grava no kv_cache SQLite.
        {
            let mgr = TileManager::spawn(
                &ManagerConfig {
                    cache_path: Some(db_path.clone()),
                    max_cache_bytes: DEFAULT_MAX_CACHE_BYTES,
                    manual_offline: false,
                    ..Default::default()
                },
                None,
            )
            .expect("spawn online");
            let base = format!("http://{addr}/search");
            mgr.geocode_search_with_base("  São Paulo  ", GeocodeProvider::Nominatim, &base);
            let (_, prov, res, from_cache) = wait_for_geocode(&mgr);
            assert_eq!(prov, GeocodeProvider::Nominatim);
            assert!(!from_cache);
            let list = res.expect("geocode online ok");
            assert_eq!(list.len(), 1);
            assert_eq!(list[0].display_name, "São Paulo, Brasil");
            assert_eq!(hit_count.load(Ordering::SeqCst), 1);
        }

        // Desliga servidor e verifica recuperação 100% offline pelo cache normalizado.
        task.abort();
        drop(rt);
        {
            let mgr = TileManager::spawn(
                &ManagerConfig {
                    cache_path: Some(db_path),
                    max_cache_bytes: DEFAULT_MAX_CACHE_BYTES,
                    manual_offline: true,
                    ..Default::default()
                },
                None,
            )
            .expect("spawn offline");
            mgr.geocode_search("são paulo", GeocodeProvider::Nominatim);
            let (_, prov, res, from_cache) = wait_for_geocode(&mgr);
            assert_eq!(prov, GeocodeProvider::Nominatim);
            assert!(from_cache);
            let list = res.expect("geocode offline cache ok");
            assert_eq!(list.len(), 1);
            assert_eq!(list[0].display_name, "São Paulo, Brasil");

            // Consulta sem cache em modo offline retorna erro amigável.
            mgr.geocode_search("Manaus", GeocodeProvider::Nominatim);
            let (_, _, err_res, err_cache) = wait_for_geocode(&mgr);
            assert!(!err_cache);
            assert!(err_res.is_err());
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn fallback_solicita_tile_pai_quando_filho_eh_placeholder() {
        // Simula área rural no Esri World Imagery: tiles em z=19 são placeholders
        // (sem imagem real), mas o tile pai z=18 está disponível. O gerenciador deve
        // detectar o placeholder, marcar TileUnavailable e solicitar o tile pai como
        // fallback para a imagem nunca sumir.
        let dir = std::env::temp_dir().join("rustmaps_test_fallback");
        let _ = std::fs::remove_dir_all(&dir);
        let db_path = dir.join("cache.sqlite");

        // Tile real colorido (verde).
        let real_tile: std::sync::Arc<Vec<u8>> = std::sync::Arc::new({
            let img = image::RgbaImage::from_pixel(256, 256, image::Rgba([32, 160, 60, 255]));
            let mut buf = std::io::Cursor::new(Vec::new());
            img.write_to(&mut buf, image::ImageFormat::Png).unwrap();
            buf.into_inner()
        });

        let requested_coords: std::sync::Arc<std::sync::Mutex<Vec<(u8, u32, u32)>>> =
            std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let coords_clone = requested_coords.clone();

        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("rt teste");
        let listener = rt.block_on(TcpListener::bind("127.0.0.1:0")).expect("bind");
        let addr = listener.local_addr().expect("addr");
        let task = rt.spawn(async move {
            let r_arc = real_tile.clone();
            while let Ok((mut sock, _)) = listener.accept().await {
                let coords = coords_clone.clone();
                let r = r_arc.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    // Extrai z/x/y de URLs tipo .../MapServer/tile/{z}/{y}/{x}
                    if let Some(rest) = req.split("MapServer/tile/").nth(1)
                        && let Some(path) = rest.split_whitespace().next()
                    {
                        let parts: Vec<&str> = path.split('/').collect();
                        if parts.len() == 3
                            && let Ok(z) = parts[0].parse::<u8>()
                            && let Ok(y) = parts[1].parse::<u32>()
                            && let Ok(x) = parts[2].parse::<u32>()
                        {
                            coords.lock().unwrap().push((z, x, y));
                        }
                    }
                    if req.contains("/MapServer/tile/19/") {
                        // Retorna 404 para simular tile ausente (área rural sem cobertura).
                        let header = "HTTP/1.1 404 Not Found\r\nContent-Type: image/png\r\nETag: \"fb\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                        let _ = sock.write_all(header.as_bytes()).await;
                    }
                    let body = &r;
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nETag: \"fb\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = sock.write_all(header.as_bytes()).await;
                    let _ = sock.write_all(body).await;
                });
            }
        });

        let source = TileSource {
            id: "esri-rural".to_owned(),
            name: "Esri Rural".to_owned(),
            category: SourceCategory::Basemap,
            url_template: format!("http://{addr}/MapServer/tile/{{z}}/{{y}}/{{x}}"),
            subdomains: Vec::new(),
            scheme: TileScheme::Xyz,
            min_zoom: 0,
            max_zoom: 19,
            attribution: "© Esri".to_owned(),
            built_in: true,
        };

        // Tile em z=19 sobre área rural (placeholder esperado).
        let coord_19 = TileCoord::new(19, 1000, 1000);
        // Tile pai direto em z=18.
        let coord_18 = coord_19.parent().expect("z=19 tem pai");

        {
            let mgr = TileManager::spawn(
                &ManagerConfig {
                    cache_path: Some(db_path.clone()),
                    max_cache_bytes: DEFAULT_MAX_CACHE_BYTES,
                    manual_offline: false,
                    ..Default::default()
                },
                None,
            )
            .expect("spawn");
            mgr.request_tiles(vec![(source.clone(), coord_19)]);

            // Deve receber TileUnavailable para o tile z=19 (placeholder detectado).
            let mut got_unavailable_19 = false;
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while std::time::Instant::now() < deadline {
                match mgr.recv_timeout(std::time::Duration::from_millis(200)) {
                    Some(TileEvent::TileUnavailable { coord, .. }) if coord == coord_19 => {
                        got_unavailable_19 = true;
                        break;
                    }
                    Some(TileEvent::TileReady { coord, .. }) if coord == coord_19 => {
                        panic!("tile placeholder z=19 não deve gerar TileReady");
                    }
                    _ => {}
                }
            }
            assert!(
                got_unavailable_19,
                "esperava TileUnavailable para z=19 placeholder"
            );

            // O tile pai z=18 (real) é entregue normalmente quando solicitado.
            mgr.request_tiles(vec![(source.clone(), coord_18)]);
            let mut got_ready_18 = false;
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while std::time::Instant::now() < deadline {
                match mgr.recv_timeout(std::time::Duration::from_millis(200)) {
                    Some(TileEvent::TileReady { coord, .. }) if coord == coord_18 => {
                        got_ready_18 = true;
                        break;
                    }
                    _ => {}
                }
            }
            assert!(
                got_ready_18,
                "tile pai z=18 deve ser entregue como TileReady"
            );

            // Verifica que o gerenciador solicitou ambos os tiles do servidor.
            let requested = requested_coords.lock().unwrap().clone();
            assert!(
                requested
                    .iter()
                    .any(|&(z, x, y)| (z, x, y) == (19, coord_19.x, coord_19.y)),
                "esperava solicitação do tile z=19 ({},{},{}), obtido: {:?}",
                coord_19.z,
                coord_19.x,
                coord_19.y,
                requested
            );
            assert!(
                requested
                    .iter()
                    .any(|&(z, x, y)| (z, x, y) == (18, coord_18.x, coord_18.y)),
                "esperava solicitação do tile pai z=18 ({},{},{}), obtido: {:?}",
                coord_18.z,
                coord_18.x,
                coord_18.y,
                requested
            );
        }

        task.abort();
        drop(rt);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn detecta_placeholder_esri_map_data_not_yet_available() {
        // Cria uma imagem simulando o placeholder "Map data not yet available" do Esri:
        // fundo cinza claro (luma ~200) com texto cinza escuro em alguma área.
        let mut img = image::RgbaImage::from_pixel(256, 256, image::Rgba([200, 200, 200, 255]));

        // Adiciona texto escuro simulado (blocos de pixels escuros em padrão de texto).
        for y in 100..160 {
            for x in 50..200 {
                // Padrão simplificado de texto: linhas horizontais escuras.
                if (y - 100) % 8 < 3 && x % 10 < 5 {
                    img.put_pixel(x, y, image::Rgba([80, 80, 80, 255]));
                }
            }
        }

        let mut buf = std::io::Cursor::new(Vec::new());
        img.write_to(&mut buf, image::ImageFormat::Png).unwrap();
        let placeholder_bytes = buf.into_inner();

        // Deve ser detectado como placeholder.
        assert!(
            is_esri_placeholder_image(&img, placeholder_bytes.len()),
            "placeholder cinza com texto escuro deve ser detectado"
        );

        // Um tile colorido real não deve ser placeholder.
        let mut real_img = image::RgbaImage::from_pixel(256, 256, image::Rgba([32, 160, 60, 255]));
        real_img.put_pixel(10, 10, image::Rgba([180, 110, 40, 255]));
        let mut real_buf = std::io::Cursor::new(Vec::new());
        real_img
            .write_to(&mut real_buf, image::ImageFormat::Png)
            .unwrap();
        let real_bytes = real_buf.into_inner();
        assert!(
            !is_esri_placeholder_image(&real_img, real_bytes.len()),
            "tile colorido real não deve ser placeholder"
        );

        // Um cinza puro sem texto não deve ser placeholder.
        let plain_img = image::RgbaImage::from_pixel(256, 256, image::Rgba([200, 200, 200, 255]));
        let mut plain_buf = std::io::Cursor::new(Vec::new());
        plain_img
            .write_to(&mut plain_buf, image::ImageFormat::Png)
            .unwrap();
        let plain_bytes = plain_buf.into_inner();
        assert!(
            !is_esri_placeholder_image(&plain_img, plain_bytes.len()),
            "cinza puro sem texto não deve ser placeholder"
        );
    }

    fn start_forbidden_tile_server() -> TestServer {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("rt 403");
        let hit_count = Arc::new(AtomicUsize::new(0));
        let not_modified_count = Arc::new(AtomicUsize::new(0));
        let listener = rt
            .block_on(TcpListener::bind("127.0.0.1:0"))
            .expect("bind 403");
        let addr = listener.local_addr().expect("addr 403");
        let hits = Arc::clone(&hit_count);
        let task = rt.spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let hits = Arc::clone(&hits);
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = sock.read(&mut buf).await;
                    hits.fetch_add(1, Ordering::SeqCst);
                    let _ = sock
                        .write_all(
                            b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        )
                        .await;
                });
            }
        });
        TestServer {
            addr,
            hit_count,
            not_modified_count,
            rt,
            task,
        }
    }

    #[test]
    fn http_403_isolado_por_fonte_nao_derruba_app_para_offline() {
        let forbidden_server = start_forbidden_tile_server();
        let ok_server = start_test_tile_server(sample_png_bytes());

        let mgr = TileManager::spawn(
            &ManagerConfig {
                cache_path: None,
                max_cache_bytes: DEFAULT_MAX_CACHE_BYTES,
                manual_offline: false,
                network: NetworkConfig {
                    proxy_mode: crate::http::ProxyMode::Direct,
                    ..NetworkConfig::default()
                },
            },
            None,
        )
        .expect("spawn manager");

        let wayback_source = TileSource {
            id: "esri-wayback-10".to_owned(),
            name: "Esri Wayback (20/02/2014)".to_owned(),
            category: SourceCategory::Basemap,
            url_template: format!("http://{}/tile/10/{{z}}/{{y}}/{{x}}", forbidden_server.addr),
            subdomains: Vec::new(),
            scheme: TileScheme::Xyz,
            min_zoom: 0,
            max_zoom: 19,
            attribution: "© Esri Wayback".to_owned(),
            built_in: true,
        };

        let coords: Vec<(TileSource, TileCoord)> = (0..6)
            .map(|x| (wayback_source.clone(), TileCoord::new(3, x, 2)))
            .collect();
        mgr.request_tiles(coords);

        let mut unavailable_count = 0usize;
        let mut blocked_events = Vec::new();
        let mut saw_auto_offline = false;
        let deadline = Instant::now() + Duration::from_secs(6);
        while Instant::now() < deadline && unavailable_count < 6 {
            let events: Vec<TileEvent> = mgr
                .recv_timeout(Duration::from_millis(200))
                .into_iter()
                .chain(mgr.drain_events())
                .collect();
            for ev in events {
                match ev {
                    TileEvent::TileUnavailable { source_id, .. }
                        if source_id == "esri-wayback-10" =>
                    {
                        unavailable_count += 1;
                    }
                    TileEvent::SourceAccessBlocked {
                        source_id,
                        status,
                        detail,
                    } => blocked_events.push((source_id, status, detail)),
                    TileEvent::StatusChanged {
                        mode: ConnectivityMode::AutoOffline,
                        ..
                    } => saw_auto_offline = true,
                    _ => {}
                }
            }
        }

        assert_eq!(unavailable_count, 6);
        assert!(
            !saw_auto_offline,
            "HTTP 403 isolado não deve ativar ConnectivityMode::AutoOffline"
        );
        assert!(
            blocked_events
                .iter()
                .any(|(id, st, d)| id == "esri-wayback-10" && *st == 403 && d.contains("403")),
            "esperava TileEvent::SourceAccessBlocked para esri-wayback-10, obtido: {blocked_events:?}"
        );

        let ok_source = TileSource {
            id: "esri-world-imagery".to_owned(),
            name: "Esri Satélite".to_owned(),
            category: SourceCategory::Basemap,
            url_template: format!("http://{}/{{z}}/{{x}}/{{y}}.png", ok_server.addr),
            subdomains: Vec::new(),
            scheme: TileScheme::Xyz,
            min_zoom: 0,
            max_zoom: 19,
            attribution: "© Esri".to_owned(),
            built_in: true,
        };
        mgr.request_tiles(vec![(ok_source, TileCoord::new(1, 0, 1))]);
        let (w, h, _) = wait_for_ready(&mgr);
        assert_eq!((w, h), (2, 2));

        forbidden_server.task.abort();
        drop(forbidden_server.rt);
        ok_server.task.abort();
        drop(ok_server.rt);
    }

    #[test]
    fn falhas_de_transporte_consecutivas_ainda_ativam_auto_offline() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind temp");
        let closed_addr = listener.local_addr().expect("addr temp");
        drop(listener);

        let mgr = TileManager::spawn(
            &ManagerConfig {
                cache_path: None,
                max_cache_bytes: DEFAULT_MAX_CACHE_BYTES,
                manual_offline: false,
                network: NetworkConfig {
                    proxy_mode: crate::http::ProxyMode::Direct,
                    ..NetworkConfig::default()
                },
            },
            None,
        )
        .expect("spawn manager");

        let source = TileSource {
            id: "dead-server".to_owned(),
            name: "Servidor Indisponível".to_owned(),
            category: SourceCategory::Basemap,
            url_template: format!("http://{closed_addr}/{{z}}/{{x}}/{{y}}.png"),
            subdomains: Vec::new(),
            scheme: TileScheme::Xyz,
            min_zoom: 0,
            max_zoom: 19,
            attribution: "© Teste".to_owned(),
            built_in: false,
        };

        let coords: Vec<(TileSource, TileCoord)> = (0..4)
            .map(|x| (source.clone(), TileCoord::new(2, x, 1)))
            .collect();
        mgr.request_tiles(coords);

        let mut saw_auto_offline = false;
        let deadline = Instant::now() + Duration::from_secs(6);
        while Instant::now() < deadline {
            if let Some(TileEvent::StatusChanged {
                mode: ConnectivityMode::AutoOffline,
                ..
            }) = mgr.recv_timeout(Duration::from_millis(200))
            {
                saw_auto_offline = true;
                break;
            }
        }
        assert!(
            saw_auto_offline,
            "falhas reais de transporte devem continuar ativando AutoOffline"
        );
    }
}
