//! Serviço assíncrono de consulta pontual de elevação (cursor e marcadores).
//!
//! Prioriza `GeoTIFF`s locais marcados como DEM ativos em "Meus Lugares" e
//! utiliza `AWS Terrarium DEM` (cache `SQLite`/LRU e rede opcional com *debounce*)
//! como fallback.

use crate::strings;
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use rm_core::{FeatureId, LayerId};
use rm_crs::LonLat;
use rm_raster::{ElevationSourceKind, GeoTiffDataset};
use rm_tiles::{DEFAULT_TERRARIUM_ZOOM, TerrariumProvider};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Debounce padrão antes de disparar download HTTP de tile `Terrarium` para o cursor.
#[allow(dead_code)]
pub const DEFAULT_ONLINE_DEBOUNCE_MS: u64 = 150;

/// Callback invocado pela thread trabalhadora para solicitar repintura da UI.
pub type WakeupCallback = Arc<dyn Fn() + Send + Sync + 'static>;

/// Estado exibido para a altitude do terreno sob o cursor.
#[derive(Debug, Clone, PartialEq)]
pub enum CursorElevationState {
    Loading,
    Ready {
        elevation_m: f64,
        source: ElevationSourceKind,
    },
    Unavailable,
}

/// Evento assíncrono emitido pelo [`ElevationService`].
#[derive(Debug, Clone, PartialEq)]
pub enum ElevationEvent {
    CursorUpdated {
        lonlat: LonLat,
        state: CursorElevationState,
    },
    MarkerReady {
        layer_id: LayerId,
        feature_id: FeatureId,
        lonlat: LonLat,
        elevation_m: Option<f64>,
        source: ElevationSourceKind,
    },
}

enum ElevationCmd {
    SetAllowOnline(bool),
    SetLocalDems(Vec<PathBuf>),
    QueryCursor(LonLat),
    QueryMarker {
        layer_id: LayerId,
        feature_id: FeatureId,
        lonlat: LonLat,
    },
    Shutdown,
}

/// Serviço em thread dedicada para consultas pontuais de elevação.
pub struct ElevationService {
    cmd_tx: Sender<ElevationCmd>,
    event_rx: Receiver<ElevationEvent>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl ElevationService {
    /// Inicia a thread do serviço de elevação com o debounce online padrão.
    #[allow(dead_code)]
    pub fn spawn(
        cache_path: Option<PathBuf>,
        max_cache_bytes: u64,
        allow_online: bool,
        base_url_override: Option<String>,
        wakeup: Option<WakeupCallback>,
    ) -> Self {
        Self::spawn_with_debounce(
            cache_path,
            max_cache_bytes,
            allow_online,
            base_url_override,
            Duration::from_millis(DEFAULT_ONLINE_DEBOUNCE_MS),
            wakeup,
        )
    }

    /// Inicia a thread do serviço com um intervalo de *debounce* online configurável.
    pub fn spawn_with_debounce(
        cache_path: Option<PathBuf>,
        max_cache_bytes: u64,
        allow_online: bool,
        base_url_override: Option<String>,
        online_debounce: Duration,
        wakeup: Option<WakeupCallback>,
    ) -> Self {
        let (cmd_tx, cmd_rx) = crossbeam_channel::unbounded();
        let (event_tx, event_rx) = crossbeam_channel::unbounded();
        let worker = std::thread::Builder::new()
            .name("rm-elevation".to_owned())
            .spawn(move || {
                let mut state = WorkerState::new(
                    cache_path.as_deref(),
                    max_cache_bytes,
                    allow_online,
                    base_url_override,
                    online_debounce,
                    event_tx,
                    wakeup,
                );
                state.run(&cmd_rx);
            })
            .ok();
        Self {
            cmd_tx,
            event_rx,
            worker,
        }
    }

    /// Atualiza se downloads HTTP são permitidos em misses de cache.
    #[allow(dead_code)]
    pub fn set_allow_online(&self, allow_online: bool) {
        let _ = self.cmd_tx.send(ElevationCmd::SetAllowOnline(allow_online));
    }

    /// Atualiza a lista ordenada de `GeoTIFF`s locais usados como DEM prioritário.
    pub fn set_local_dems(&self, paths: Vec<PathBuf>) {
        let _ = self.cmd_tx.send(ElevationCmd::SetLocalDems(paths));
    }

    /// Agenda uma consulta efêmera de elevação para o ponto sob o cursor (*latest-wins*).
    pub fn query_cursor(&self, lonlat: LonLat) {
        let _ = self.cmd_tx.send(ElevationCmd::QueryCursor(lonlat));
    }

    /// Enfileira uma consulta prioritária de elevação para um marcador.
    pub fn query_marker(&self, layer_id: LayerId, feature_id: FeatureId, lonlat: LonLat) {
        let _ = self.cmd_tx.send(ElevationCmd::QueryMarker {
            layer_id,
            feature_id,
            lonlat,
        });
    }

    /// Drena todos os eventos pendentes sem bloquear a thread de UI.
    pub fn drain_events(&self) -> Vec<ElevationEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.event_rx.try_recv() {
            out.push(ev);
        }
        out
    }
}

impl Drop for ElevationService {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(ElevationCmd::Shutdown);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

struct WorkerState {
    dem_paths: Vec<PathBuf>,
    opened_dems: Vec<(String, GeoTiffDataset)>,
    terrarium: Option<TerrariumProvider>,
    allow_online: bool,
    online_debounce: Duration,
    pending_online_cursor: Option<(LonLat, Instant)>,
    latest_cursor: Option<LonLat>,
    marker_queue: VecDeque<(LayerId, FeatureId, LonLat)>,
    event_tx: Sender<ElevationEvent>,
    wakeup: Option<WakeupCallback>,
    shutdown: bool,
}

impl WorkerState {
    fn new(
        cache_path: Option<&Path>,
        max_cache_bytes: u64,
        allow_online: bool,
        base_url_override: Option<String>,
        online_debounce: Duration,
        event_tx: Sender<ElevationEvent>,
        wakeup: Option<WakeupCallback>,
    ) -> Self {
        let terrarium = match TerrariumProvider::new(
            cache_path,
            max_cache_bytes,
            allow_online,
            base_url_override,
        ) {
            Ok(mut provider) => {
                provider.set_default_zoom(DEFAULT_TERRARIUM_ZOOM);
                Some(provider)
            }
            Err(err) => {
                tracing::warn!("Falha ao inicializar TerrariumProvider de elevação: {err}");
                None
            }
        };
        Self {
            dem_paths: Vec::new(),
            opened_dems: Vec::new(),
            terrarium,
            allow_online,
            online_debounce,
            pending_online_cursor: None,
            latest_cursor: None,
            marker_queue: VecDeque::new(),
            event_tx,
            wakeup,
            shutdown: false,
        }
    }

    fn run(&mut self, cmd_rx: &Receiver<ElevationCmd>) {
        loop {
            self.drain_commands(cmd_rx);
            if self.shutdown {
                break;
            }

            if let Some((layer_id, feature_id, lonlat)) = self.marker_queue.pop_front() {
                self.process_marker(layer_id, feature_id, lonlat);
                continue;
            }

            if let Some(lonlat) = self.latest_cursor.take() {
                self.process_cursor_fast_path(lonlat);
                continue;
            }

            if let Some((lonlat, deadline)) = self.pending_online_cursor {
                let now = Instant::now();
                if now >= deadline {
                    self.pending_online_cursor = None;
                    self.process_cursor_online(lonlat);
                    continue;
                }
                match cmd_rx.recv_deadline(deadline) {
                    Ok(cmd) => self.apply_cmd(cmd),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            } else {
                match cmd_rx.recv() {
                    Ok(cmd) => self.apply_cmd(cmd),
                    Err(_) => break,
                }
            }
        }
    }

    fn drain_commands(&mut self, cmd_rx: &Receiver<ElevationCmd>) {
        while let Ok(cmd) = cmd_rx.try_recv() {
            self.apply_cmd(cmd);
        }
    }

    fn apply_cmd(&mut self, cmd: ElevationCmd) {
        match cmd {
            ElevationCmd::SetAllowOnline(allow) => {
                self.allow_online = allow;
                if !allow {
                    self.pending_online_cursor = None;
                }
                if let Some(provider) = &mut self.terrarium {
                    provider.set_allow_online(allow);
                }
            }
            ElevationCmd::SetLocalDems(paths) => {
                if self.dem_paths != paths {
                    self.reload_local_dems(paths);
                }
            }
            ElevationCmd::QueryCursor(lonlat) => {
                self.latest_cursor = Some(lonlat);
            }
            ElevationCmd::QueryMarker {
                layer_id,
                feature_id,
                lonlat,
            } => {
                self.marker_queue.push_back((layer_id, feature_id, lonlat));
            }
            ElevationCmd::Shutdown => {
                self.shutdown = true;
            }
        }
    }

    fn reload_local_dems(&mut self, paths: Vec<PathBuf>) {
        let mut opened = Vec::with_capacity(paths.len());
        for path in &paths {
            match GeoTiffDataset::open(path) {
                Ok(ds) => {
                    let label = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("DEM local")
                        .to_owned();
                    opened.push((label, ds));
                }
                Err(err) => {
                    tracing::warn!("Falha ao abrir DEM local {}: {err}", path.display());
                }
            }
        }
        self.dem_paths = paths;
        self.opened_dems = opened;
    }

    fn sample_local_dem(&mut self, lonlat: LonLat) -> Option<(f64, ElevationSourceKind)> {
        for (label, ds) in &mut self.opened_dems {
            if let Some(elev) = ds.sample_elevation_wgs84(lonlat)
                && elev.is_finite()
            {
                return Some((elev, ElevationSourceKind::LocalDem(label.clone())));
            }
        }
        None
    }

    fn sample_terrarium(
        &mut self,
        lonlat: LonLat,
        allow_online: bool,
    ) -> Option<(f64, ElevationSourceKind)> {
        let provider = self.terrarium.as_mut()?;
        let prev = provider.allow_online();
        provider.set_allow_online(allow_online);
        let sampled = provider.sample_elevation(lonlat);
        provider.set_allow_online(prev);
        sampled.and_then(|(elev, from_cache)| {
            elev.is_finite().then_some((
                elev,
                if from_cache {
                    ElevationSourceKind::TerrariumCache
                } else {
                    ElevationSourceKind::TerrariumOnline
                },
            ))
        })
    }

    fn process_marker(&mut self, layer_id: LayerId, feature_id: FeatureId, lonlat: LonLat) {
        let result = self
            .sample_local_dem(lonlat)
            .or_else(|| self.sample_terrarium(lonlat, self.allow_online));
        let (elevation_m, source) = match result {
            Some((elev, src)) => (Some(elev), src),
            None => (None, ElevationSourceKind::Unavailable),
        };
        self.emit(ElevationEvent::MarkerReady {
            layer_id,
            feature_id,
            lonlat,
            elevation_m,
            source,
        });
    }

    fn process_cursor_fast_path(&mut self, lonlat: LonLat) {
        if let Some((elevation_m, source)) = self
            .sample_local_dem(lonlat)
            .or_else(|| self.sample_terrarium(lonlat, false))
        {
            self.pending_online_cursor = None;
            self.emit(ElevationEvent::CursorUpdated {
                lonlat,
                state: CursorElevationState::Ready {
                    elevation_m,
                    source,
                },
            });
            return;
        }

        if self.allow_online {
            self.pending_online_cursor = Some((lonlat, Instant::now() + self.online_debounce));
            self.emit(ElevationEvent::CursorUpdated {
                lonlat,
                state: CursorElevationState::Loading,
            });
        } else {
            self.pending_online_cursor = None;
            self.emit(ElevationEvent::CursorUpdated {
                lonlat,
                state: CursorElevationState::Unavailable,
            });
        }
    }

    fn process_cursor_online(&mut self, lonlat: LonLat) {
        if !self.allow_online {
            self.emit(ElevationEvent::CursorUpdated {
                lonlat,
                state: CursorElevationState::Unavailable,
            });
            return;
        }
        let state = match self.sample_terrarium(lonlat, true) {
            Some((elevation_m, source)) => CursorElevationState::Ready {
                elevation_m,
                source,
            },
            None => CursorElevationState::Unavailable,
        };
        self.emit(ElevationEvent::CursorUpdated { lonlat, state });
    }

    fn emit(&self, ev: ElevationEvent) {
        let _ = self.event_tx.send(ev);
        if let Some(cb) = &self.wakeup {
            cb();
        }
    }
}

/// Formata a altitude do cursor para exibição compacta na barra de status (`Alt: 760 m`).
#[must_use]
pub fn format_cursor_altitude(state: &CursorElevationState) -> String {
    match state {
        CursorElevationState::Ready { elevation_m, .. } => {
            let rounded = elevation_m.round();
            let normalized = if rounded == 0.0 { 0.0 } else { rounded };
            format!("{}: {normalized:.0} m", strings::STATUS_ALT_PREFIX)
        }
        CursorElevationState::Loading => {
            format!(
                "{}: {}",
                strings::STATUS_ALT_PREFIX,
                strings::STATUS_ALT_LOADING
            )
        }
        CursorElevationState::Unavailable => {
            format!(
                "{}: {}",
                strings::STATUS_ALT_PREFIX,
                strings::STATUS_ALT_UNAVAILABLE
            )
        }
    }
}

/// Monta o tooltip PT-BR descritivo da fonte altimétrica do cursor.
#[must_use]
pub fn cursor_altitude_tooltip(state: &CursorElevationState, online_allowed: bool) -> String {
    let detail = match state {
        CursorElevationState::Ready { source, .. } => match source {
            ElevationSourceKind::LocalDem(name) => {
                format!("{}: {name}", strings::STATUS_ALT_TOOLTIP_LOCAL_DEM)
            }
            ElevationSourceKind::TerrariumCache => {
                strings::STATUS_ALT_TOOLTIP_TERRARIUM_CACHE.to_owned()
            }
            ElevationSourceKind::TerrariumOnline => {
                strings::STATUS_ALT_TOOLTIP_TERRARIUM_ONLINE.to_owned()
            }
            ElevationSourceKind::Unavailable => strings::STATUS_ALT_TOOLTIP_UNAVAILABLE.to_owned(),
        },
        CursorElevationState::Loading => strings::STATUS_ALT_TOOLTIP_LOADING.to_owned(),
        CursorElevationState::Unavailable => {
            if online_allowed {
                strings::STATUS_ALT_TOOLTIP_UNAVAILABLE.to_owned()
            } else {
                strings::STATUS_ALT_TOOLTIP_OFFLINE.to_owned()
            }
        }
    };
    format!("{}\n{detail}", strings::STATUS_ALT_TOOLTIP_TITLE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rm_tiles::{
        DEFAULT_MAX_CACHE_BYTES, DEFAULT_TERRARIUM_ZOOM, encode_terrarium_rgb,
        terrarium_tile_for_lonlat,
    };
    use std::fs;
    use std::io::{Cursor, Read, Write};
    use std::net::TcpListener;
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Instant;

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("rm_elev_svc_test_{name}_{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("criar dir temporario");
            Self(path)
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Escreve um `TIFF` `Gray32Float` 2×2 não comprimido acompanhado de `.tfw` e `.prj` (`WGS 84`).
    fn write_synthetic_dem_tiff(path: &Path, elev: f32) {
        let mut buf = Vec::with_capacity(160);
        buf.extend_from_slice(b"II");
        buf.extend_from_slice(&42u16.to_le_bytes());
        buf.extend_from_slice(&8u32.to_le_bytes());

        let strip_offset = 10u32 + 10 * 12 + 4; // 134
        buf.extend_from_slice(&10u16.to_le_bytes());
        let write_entry = |out: &mut Vec<u8>, tag: u16, field_type: u16, val: u32| {
            out.extend_from_slice(&tag.to_le_bytes());
            out.extend_from_slice(&field_type.to_le_bytes());
            out.extend_from_slice(&1u32.to_le_bytes());
            out.extend_from_slice(&val.to_le_bytes());
        };
        write_entry(&mut buf, 256, 3, 2); // ImageWidth
        write_entry(&mut buf, 257, 3, 2); // ImageLength
        write_entry(&mut buf, 258, 3, 32); // BitsPerSample
        write_entry(&mut buf, 259, 3, 1); // Compression = None
        write_entry(&mut buf, 262, 3, 1); // Photometric = BlackIsZero
        write_entry(&mut buf, 273, 4, strip_offset); // StripOffsets
        write_entry(&mut buf, 277, 3, 1); // SamplesPerPixel
        write_entry(&mut buf, 278, 3, 2); // RowsPerStrip
        write_entry(&mut buf, 279, 4, 16); // StripByteCounts
        write_entry(&mut buf, 339, 3, 3); // SampleFormat = IEEEFloat
        buf.extend_from_slice(&0u32.to_le_bytes()); // next IFD

        for _ in 0..4 {
            buf.extend_from_slice(&elev.to_le_bytes());
        }
        fs::write(path, buf).expect("escrever tif");

        // Cobre [-47.01, -23.01] .. [-46.99, -22.99]
        let tfw_path = path.with_extension("tfw");
        fs::write(&tfw_path, "0.01\n0.0\n0.0\n-0.01\n-47.005\n-22.995\n").expect("escrever tfw");
        let prj_path = path.with_extension("prj");
        fs::write(
            &prj_path,
            r#"GEOGCS["WGS 84",DATUM["WGS_1984",SPHEROID["WGS 84",6378137,298.257223563]],PRIMEM["Greenwich",0],UNIT["degree",0.0174532925199433]]"#,
        )
        .expect("escrever prj");
    }

    fn make_terrarium_png(elev_m: f64) -> Vec<u8> {
        let [r, g, b] = encode_terrarium_rgb(elev_m);
        let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([r, g, b, 255]));
        let mut cursor = Cursor::new(Vec::new());
        img.write_to(&mut cursor, image::ImageFormat::Png)
            .expect("codificar png");
        cursor.into_inner()
    }

    struct MockTileServer {
        base_url: String,
        hits: Arc<AtomicUsize>,
        stop: Arc<AtomicBool>,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl MockTileServer {
        fn start(elev_m: f64) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock");
            listener.set_nonblocking(true).expect("nonblocking");
            let addr = listener.local_addr().expect("local addr");
            let png = Arc::new(make_terrarium_png(elev_m));
            let hits = Arc::new(AtomicUsize::new(0));
            let stop = Arc::new(AtomicBool::new(false));

            let hits_c = Arc::clone(&hits);
            let stop_c = Arc::clone(&stop);
            let handle = std::thread::spawn(move || {
                while !stop_c.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((mut sock, _)) => {
                            let _ = sock.set_nonblocking(false);
                            let mut req_buf = [0u8; 1024];
                            let _ = sock.set_read_timeout(Some(Duration::from_millis(500)));
                            let _ = sock.read(&mut req_buf);
                            hits_c.fetch_add(1, Ordering::SeqCst);
                            let header = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                png.len()
                            );
                            let _ = sock.write_all(header.as_bytes());
                            let _ = sock.write_all(&png);
                            let _ = sock.flush();
                        }
                        Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        Err(_) => break,
                    }
                }
            });

            Self {
                base_url: format!("http://{addr}"),
                hits,
                stop,
                handle: Some(handle),
            }
        }
    }

    impl Drop for MockTileServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
    }

    fn wait_for_events<F>(
        svc: &ElevationService,
        timeout: Duration,
        mut pred: F,
    ) -> Vec<ElevationEvent>
    where
        F: FnMut(&[ElevationEvent]) -> bool,
    {
        let start = Instant::now();
        let mut all = Vec::new();
        while start.elapsed() < timeout {
            all.extend(svc.drain_events());
            if pred(&all) {
                return all;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        all.extend(svc.drain_events());
        all
    }

    #[test]
    fn formata_altitude_e_tooltips_em_pt_br() {
        assert_eq!(
            format_cursor_altitude(&CursorElevationState::Ready {
                elevation_m: 760.4,
                source: ElevationSourceKind::TerrariumCache,
            }),
            "Alt: 760 m"
        );
        assert_eq!(
            format_cursor_altitude(&CursorElevationState::Ready {
                elevation_m: -12.2,
                source: ElevationSourceKind::TerrariumOnline,
            }),
            "Alt: -12 m"
        );
        assert_eq!(
            format_cursor_altitude(&CursorElevationState::Ready {
                elevation_m: -0.2,
                source: ElevationSourceKind::LocalDem("meu_dem.tif".to_owned()),
            }),
            "Alt: 0 m"
        );
        assert_eq!(
            format_cursor_altitude(&CursorElevationState::Loading),
            "Alt: …"
        );
        assert_eq!(
            format_cursor_altitude(&CursorElevationState::Unavailable),
            "Alt: —"
        );

        let local_tip = cursor_altitude_tooltip(
            &CursorElevationState::Ready {
                elevation_m: 500.0,
                source: ElevationSourceKind::LocalDem("fazenda.tif".to_owned()),
            },
            true,
        );
        assert!(local_tip.contains("fazenda.tif"), "{local_tip}");
        assert!(local_tip.contains("DEM local"), "{local_tip}");

        let cache_tip = cursor_altitude_tooltip(
            &CursorElevationState::Ready {
                elevation_m: 500.0,
                source: ElevationSourceKind::TerrariumCache,
            },
            false,
        );
        assert!(cache_tip.contains("cache offline"), "{cache_tip}");

        let online_tip = cursor_altitude_tooltip(
            &CursorElevationState::Ready {
                elevation_m: 500.0,
                source: ElevationSourceKind::TerrariumOnline,
            },
            true,
        );
        assert!(online_tip.contains("online"), "{online_tip}");

        let load_tip = cursor_altitude_tooltip(&CursorElevationState::Loading, true);
        assert!(load_tip.contains("Carregando"), "{load_tip}");

        let unavail_online_tip = cursor_altitude_tooltip(&CursorElevationState::Unavailable, true);
        assert!(
            unavail_online_tip.contains("indisponível"),
            "{unavail_online_tip}"
        );

        let unavail_offline_tip =
            cursor_altitude_tooltip(&CursorElevationState::Unavailable, false);
        assert!(
            unavail_offline_tip.contains("offline"),
            "{unavail_offline_tip}"
        );
    }

    #[test]
    fn prioriza_dem_local_sobre_terrarium() {
        let dir = TempDirGuard::new("dem_priority");
        let dem_path = dir.0.join("local_dem.tif");
        write_synthetic_dem_tiff(&dem_path, 912.5);

        let server = MockTileServer::start(321.0);
        let svc = ElevationService::spawn_with_debounce(
            None,
            DEFAULT_MAX_CACHE_BYTES,
            true,
            Some(server.base_url.clone()),
            Duration::from_millis(20),
            None,
        );
        svc.set_local_dems(vec![dem_path]);

        let inside = LonLat::new(-47.0, -23.0);
        svc.query_cursor(inside);

        let events = wait_for_events(&svc, Duration::from_secs(2), |evs| {
            evs.iter().any(|e| {
                matches!(
                    e,
                    ElevationEvent::CursorUpdated {
                        state: CursorElevationState::Ready { .. },
                        ..
                    }
                )
            })
        });
        assert!(
            events.iter().any(|e| matches!(
                e,
                ElevationEvent::CursorUpdated {
                    state: CursorElevationState::Ready {
                        elevation_m,
                        source: ElevationSourceKind::LocalDem(name),
                    },
                    ..
                } if (*elevation_m - 912.5).abs() < 0.1 && name == "local_dem.tif"
            )),
            "esperava DEM local, recebido: {events:?}"
        );
        assert_eq!(server.hits.load(Ordering::SeqCst), 0);

        // Fora do DEM deve recorrer ao Terrarium online
        let outside = LonLat::new(-46.5, -23.5);
        svc.query_cursor(outside);
        let out_events = wait_for_events(&svc, Duration::from_secs(2), |evs| {
            evs.iter().any(|e| {
                matches!(
                    e,
                    ElevationEvent::CursorUpdated {
                        state: CursorElevationState::Ready {
                            source: ElevationSourceKind::TerrariumOnline,
                            ..
                        },
                        ..
                    }
                )
            })
        });
        assert!(
            out_events.iter().any(|e| matches!(
                e,
                ElevationEvent::CursorUpdated {
                    state: CursorElevationState::Ready {
                        elevation_m,
                        source: ElevationSourceKind::TerrariumOnline,
                    },
                    ..
                } if (*elevation_m - 321.0).abs() < 0.1
            )),
            "esperava Terrarium online fora do DEM, recebido: {out_events:?}"
        );
        assert_eq!(server.hits.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn modo_offline_usa_cache_sqlite_e_nao_acessa_rede() {
        let dir = TempDirGuard::new("offline_sqlite");
        let db_path = dir.0.join("elev_cache.sqlite");
        let cached_ll = LonLat::new(-46.6333, -23.5505);
        let uncached_ll = LonLat::new(-40.0, -15.0);
        assert_ne!(
            terrarium_tile_for_lonlat(cached_ll, DEFAULT_TERRARIUM_ZOOM),
            terrarium_tile_for_lonlat(uncached_ll, DEFAULT_TERRARIUM_ZOOM)
        );

        let server = MockTileServer::start(765.0);
        // 1ª sessão online: aquece o cache SQLite para `cached_ll`
        {
            let svc = ElevationService::spawn_with_debounce(
                Some(db_path.clone()),
                DEFAULT_MAX_CACHE_BYTES,
                true,
                Some(server.base_url.clone()),
                Duration::from_millis(20),
                None,
            );
            svc.query_cursor(cached_ll);
            let evs = wait_for_events(&svc, Duration::from_secs(2), |evs| {
                evs.iter().any(|e| {
                    matches!(
                        e,
                        ElevationEvent::CursorUpdated {
                            state: CursorElevationState::Ready { .. },
                            ..
                        }
                    )
                })
            });
            assert!(
                evs.iter().any(|e| matches!(
                    e,
                    ElevationEvent::CursorUpdated {
                        state: CursorElevationState::Ready { .. },
                        ..
                    }
                )),
                "esperava aquecer cache online: {evs:?}"
            );
        }
        let hits_after_seed = server.hits.load(Ordering::SeqCst);
        assert_eq!(hits_after_seed, 1);

        // 2ª sessão offline: lê `cached_ll` do SQLite e retorna Unavailable em `uncached_ll` sem HTTP
        let offline = ElevationService::spawn_with_debounce(
            Some(db_path),
            DEFAULT_MAX_CACHE_BYTES,
            false,
            Some(server.base_url.clone()),
            Duration::from_millis(20),
            None,
        );
        offline.query_cursor(cached_ll);
        let cached_evs = wait_for_events(&offline, Duration::from_secs(2), |evs| {
            evs.iter().any(|e| {
                matches!(
                    e,
                    ElevationEvent::CursorUpdated {
                        state: CursorElevationState::Ready {
                            source: ElevationSourceKind::TerrariumCache,
                            ..
                        },
                        ..
                    }
                )
            })
        });
        assert!(
            cached_evs.iter().any(|e| matches!(
                e,
                ElevationEvent::CursorUpdated {
                    state: CursorElevationState::Ready {
                        elevation_m,
                        source: ElevationSourceKind::TerrariumCache,
                    },
                    ..
                } if (*elevation_m - 765.0).abs() < 0.1
            )),
            "esperava hit do SQLite offline: {cached_evs:?}"
        );

        offline.query_cursor(uncached_ll);
        let miss_evs = wait_for_events(&offline, Duration::from_secs(2), |evs| {
            evs.iter().any(|e| {
                matches!(
                    e,
                    ElevationEvent::CursorUpdated {
                        state: CursorElevationState::Unavailable,
                        ..
                    }
                )
            })
        });
        assert!(
            miss_evs.iter().any(|e| matches!(
                e,
                ElevationEvent::CursorUpdated {
                    state: CursorElevationState::Unavailable,
                    ..
                }
            )),
            "esperava Unavailable offline sem cache: {miss_evs:?}"
        );
        assert_eq!(server.hits.load(Ordering::SeqCst), hits_after_seed);
    }

    #[test]
    fn coalescencia_e_debounce_no_cursor_e_fila_prioritaria_de_marcadores() {
        let server = MockTileServer::start(482.5);
        let wakeups = Arc::new(AtomicUsize::new(0));
        let wake_c = Arc::clone(&wakeups);
        let svc = ElevationService::spawn_with_debounce(
            None,
            DEFAULT_MAX_CACHE_BYTES,
            true,
            Some(server.base_url.clone()),
            Duration::from_millis(80),
            Some(Arc::new(move || {
                wake_c.fetch_add(1, Ordering::Relaxed);
            })),
        );

        let p1 = LonLat::new(-46.0, -23.0);
        let p2 = LonLat::new(-45.0, -22.0);
        let p3 = LonLat::new(-44.0, -21.0);
        let marker_ll = LonLat::new(-43.0, -20.0);
        let lid = LayerId::new();
        let fid = FeatureId::new();

        // Rajada rápida de cursor + 1 consulta prioritária de marcador
        svc.query_cursor(p1);
        svc.query_cursor(p2);
        svc.query_marker(lid, fid, marker_ll);
        svc.query_cursor(p3);

        let evs = wait_for_events(&svc, Duration::from_secs(3), |evs| {
            let has_marker = evs
                .iter()
                .any(|e| matches!(e, ElevationEvent::MarkerReady { .. }));
            let has_cursor_ready = evs.iter().any(|e| {
                matches!(
                    e,
                    ElevationEvent::CursorUpdated {
                        lonlat,
                        state: CursorElevationState::Ready { .. },
                    } if (lonlat.lon - p3.lon).abs() < 1e-6 && (lonlat.lat - p3.lat).abs() < 1e-6
                )
            });
            has_marker && has_cursor_ready
        });

        assert!(
            evs.iter().any(|e| matches!(
                e,
                ElevationEvent::CursorUpdated {
                    state: CursorElevationState::Loading,
                    ..
                }
            )),
            "esperava estado Loading antes do download: {evs:?}"
        );
        assert!(
            evs.iter().any(|e| matches!(
                e,
                ElevationEvent::MarkerReady {
                    layer_id,
                    feature_id,
                    elevation_m: Some(elev),
                    ..
                } if *layer_id == lid && *feature_id == fid && (*elev - 482.5).abs() < 0.1
            )),
            "esperava MarkerReady preservado: {evs:?}"
        );
        // Apenas 1 tile para marcador + 1 tile final do cursor (p1 e p2 coalescidos)
        assert_eq!(server.hits.load(Ordering::SeqCst), 2);
        assert!(wakeups.load(Ordering::Relaxed) >= 2);

        // Nova consulta no mesmo ponto p3 deve vir do cache imediatamente sem nova requisição HTTP
        svc.query_cursor(p3);
        let warm_evs = wait_for_events(&svc, Duration::from_secs(1), |evs| {
            evs.iter().any(|e| {
                matches!(
                    e,
                    ElevationEvent::CursorUpdated {
                        state: CursorElevationState::Ready {
                            source: ElevationSourceKind::TerrariumCache,
                            ..
                        },
                        ..
                    }
                )
            })
        });
        assert!(
            warm_evs.iter().any(|e| matches!(
                e,
                ElevationEvent::CursorUpdated {
                    state: CursorElevationState::Ready {
                        source: ElevationSourceKind::TerrariumCache,
                        ..
                    },
                    ..
                }
            )),
            "esperava cache hit imediato: {warm_evs:?}"
        );
        assert_eq!(server.hits.load(Ordering::SeqCst), 2);
    }
}
