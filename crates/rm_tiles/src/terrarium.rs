//! Suporte a tiles de elevação `AWS Terrarium DEM` (`PNG` codificado em `RGB`),
//! amostragem bilinear e provedor com cache `SQLite` + LRU em memória.

use crate::cache::{CacheError, TileCache};
use crate::source::{SourceCategory, TileScheme, TileSource};
use rm_crs::{LonLat, TileCoord, mercator};
use std::collections::VecDeque;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Identificador da fonte `AWS Terrarium DEM` no `TileCache`.
pub const TERRARIUM_SOURCE_ID: &str = "aws-terrarium-dem";

/// Template de URL `XYZ` dos tiles `AWS Terrarium DEM`.
pub const TERRARIUM_URL_TEMPLATE: &str =
    "https://s3.amazonaws.com/elevation-tiles-prod/terrarium/{z}/{x}/{y}.png";

/// Zoom máximo nativo dos tiles `AWS Terrarium`.
pub const TERRARIUM_MAX_ZOOM: u8 = 15;

/// Zoom padrão para amostragem de perfil altimétrico com `Terrarium`.
pub const DEFAULT_TERRARIUM_ZOOM: u8 = 12;

const DEFAULT_MEMORY_LRU_CAPACITY: usize = 32;

/// Constrói o descritor [`TileSource`] para a fonte `AWS Terrarium DEM`.
pub fn terrarium_source() -> TileSource {
    TileSource {
        id: TERRARIUM_SOURCE_ID.to_owned(),
        name: "AWS Terrarium DEM".to_owned(),
        category: SourceCategory::Overlay,
        url_template: TERRARIUM_URL_TEMPLATE.to_owned(),
        subdomains: Vec::new(),
        scheme: TileScheme::Xyz,
        min_zoom: 0,
        max_zoom: TERRARIUM_MAX_ZOOM,
        attribution: "AWS Terrain Tiles (Mapzen / SRTM / GMTED)".to_owned(),
        built_in: true,
    }
}

/// Decodifica um pixel `RGB` no formato `Terrarium` para altitude em metros.
pub fn decode_terrarium_rgb(r: u8, g: u8, b: u8) -> f64 {
    (f64::from(r) * 256.0 + f64::from(g) + f64::from(b) / 256.0) - 32_768.0
}

/// Codifica uma altitude em metros para `RGB` no formato `Terrarium`.
pub fn encode_terrarium_rgb(elevation_m: f64) -> [u8; 3] {
    if elevation_m.is_nan() {
        return [128, 0, 0];
    }
    let max_units = 256.0 * 256.0 * 256.0 - 1.0;
    let units = ((elevation_m + 32_768.0) * 256.0)
        .round()
        .clamp(0.0, max_units);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let packed = units as u32;
    let r = u8::try_from((packed >> 16) & 0xFF).unwrap_or(255);
    let g = u8::try_from((packed >> 8) & 0xFF).unwrap_or(255);
    let b = u8::try_from(packed & 0xFF).unwrap_or(255);
    [r, g, b]
}

/// Calcula a coordenada de tile `XYZ` do `Terrarium` que contém `ll` no nível `zoom`
/// (limitado a [`TERRARIUM_MAX_ZOOM`]).
pub fn terrarium_tile_for_lonlat(ll: LonLat, zoom: u8) -> TileCoord {
    let clamped_zoom = zoom.min(TERRARIUM_MAX_ZOOM);
    let grid = TileCoord::grid_size(clamped_zoom);
    let grid_f = f64::from(grid);
    let (raw_u, raw_v) = mercator::lonlat_to_unit(ll);
    let unit_u = raw_u.clamp(0.0, 1.0 - 1e-12);
    let unit_v = raw_v.clamp(0.0, 1.0 - 1e-12);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let x = ((unit_u * grid_f).floor() as u32).min(grid - 1);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let y = ((unit_v * grid_f).floor() as u32).min(grid - 1);
    TileCoord::new(clamped_zoom, x, y)
}

/// Amostra a altitude em metros em `ll` dentro de um tile `Terrarium` (`RgbaImage`),
/// aplicando interpolação bilinear sobre os 4 pixels vizinhos decodificados.
///
/// Retorna `None` se `rgba` for vazia ou se `ll` estiver fora do domínio de `coord`.
pub fn sample_terrarium_rgba(rgba: &image::RgbaImage, coord: TileCoord, ll: LonLat) -> Option<f64> {
    let width = rgba.width();
    let height = rgba.height();
    if width == 0 || height == 0 {
        return None;
    }

    let (unit_u, unit_v) = mercator::lonlat_to_unit(ll);
    let (left_u, top_v, right_u, bottom_v) = coord.unit_bounds();
    let eps = 1e-12;
    if unit_u < left_u - eps
        || unit_u > right_u + eps
        || unit_v < top_v - eps
        || unit_v > bottom_v + eps
    {
        return None;
    }

    let span_u = right_u - left_u;
    let span_v = bottom_v - top_v;
    if span_u <= 0.0 || span_v <= 0.0 {
        return None;
    }

    let frac_u = ((unit_u - left_u) / span_u).clamp(0.0, 1.0);
    let frac_v = ((unit_v - top_v) / span_v).clamp(0.0, 1.0);

    let px = (frac_u * f64::from(width) - 0.5).clamp(0.0, f64::from(width - 1));
    let py = (frac_v * f64::from(height) - 0.5).clamp(0.0, f64::from(height - 1));

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let x0 = (px.floor() as u32).min(width - 1);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let y0 = (py.floor() as u32).min(height - 1);
    let x1 = (x0 + 1).min(width - 1);
    let y1 = (y0 + 1).min(height - 1);

    let weight_x = px - f64::from(x0);
    let weight_y = py - f64::from(y0);

    let e00 = decode_pixel(rgba, x0, y0);
    let e10 = decode_pixel(rgba, x1, y0);
    let e01 = decode_pixel(rgba, x0, y1);
    let e11 = decode_pixel(rgba, x1, y1);

    let top = e00 * (1.0 - weight_x) + e10 * weight_x;
    let bottom = e01 * (1.0 - weight_x) + e11 * weight_x;
    Some(top * (1.0 - weight_y) + bottom * weight_y)
}

fn decode_pixel(rgba: &image::RgbaImage, x: u32, y: u32) -> f64 {
    let pixel = rgba.get_pixel(x, y).0;
    decode_terrarium_rgb(pixel[0], pixel[1], pixel[2])
}

/// Provedor de elevação baseado em tiles `AWS Terrarium` com cache `SQLite` (`TileCache`)
/// e cache LRU em memória de imagens decodificadas por sessão de perfil.
pub struct TerrariumProvider {
    cache: TileCache,
    max_cache_bytes: u64,
    allow_online: bool,
    base_url_override: Option<String>,
    default_zoom: u8,
    lru: VecDeque<(TileCoord, image::RgbaImage)>,
    lru_capacity: usize,
    runtime: tokio::runtime::Runtime,
    client: reqwest::Client,
}

impl TerrariumProvider {
    /// Abre (ou cria) o cache `SQLite` em `cache_path` (ou em memória quando `None`)
    /// e inicializa o provedor `Terrarium`.
    pub fn new(
        cache_path: Option<&Path>,
        max_cache_bytes: u64,
        allow_online: bool,
        base_url_override: Option<String>,
    ) -> Result<Self, CacheError> {
        let cache = match cache_path {
            Some(path) => TileCache::open(path)?,
            None => TileCache::open_in_memory()?,
        };
        Self::from_cache(cache, max_cache_bytes, allow_online, base_url_override)
    }

    /// Cria um provedor `Terrarium` reutilizando uma instância já aberta de [`TileCache`].
    pub fn from_cache(
        cache: TileCache,
        max_cache_bytes: u64,
        allow_online: bool,
        base_url_override: Option<String>,
    ) -> Result<Self, CacheError> {
        // `ring` evita dependência de CMake/NASM do `aws-lc-rs` no Windows.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(CacheError::Io)?;

        let client = reqwest::Client::builder()
            .user_agent(concat!(
                "RustMaps/",
                env!("CARGO_PKG_VERSION"),
                " (Desktop GIS)"
            ))
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|err| CacheError::Io(std::io::Error::other(err)))?;

        Ok(Self {
            cache,
            max_cache_bytes,
            allow_online,
            base_url_override,
            default_zoom: DEFAULT_TERRARIUM_ZOOM,
            lru: VecDeque::with_capacity(DEFAULT_MEMORY_LRU_CAPACITY),
            lru_capacity: DEFAULT_MEMORY_LRU_CAPACITY,
            runtime,
            client,
        })
    }

    /// Define se downloads `HTTP` em caso de miss no cache são permitidos.
    pub fn set_allow_online(&mut self, allow_online: bool) {
        self.allow_online = allow_online;
    }

    /// Indica se o provedor pode buscar tiles ausentes online.
    pub const fn allow_online(&self) -> bool {
        self.allow_online
    }

    /// Define o nível de zoom padrão usado em [`Self::sample_elevation`].
    pub fn set_default_zoom(&mut self, zoom: u8) {
        self.default_zoom = zoom.min(TERRARIUM_MAX_ZOOM);
    }

    /// Retorna o nível de zoom padrão do provedor.
    pub const fn default_zoom(&self) -> u8 {
        self.default_zoom
    }

    /// Limpa o cache LRU em memória (não apaga o banco `SQLite`).
    pub fn clear_memory_cache(&mut self) {
        self.lru.clear();
    }

    /// Amostra a elevação em metros em `ll` usando o zoom padrão do provedor.
    ///
    /// Retorna `Some((elevacao_m, from_cache))` ou `None` se indisponível.
    pub fn sample_elevation(&mut self, ll: LonLat) -> Option<(f64, bool)> {
        self.sample_elevation_at_zoom(ll, self.default_zoom)
    }

    /// Amostra a elevação em metros em `ll` no nível `zoom` (limitado a [`TERRARIUM_MAX_ZOOM`]).
    ///
    /// Retorna `Some((elevacao_m, from_cache))`, onde `from_cache` é `true` quando
    /// o tile já estava no cache em memória ou no `TileCache` `SQLite`.
    pub fn sample_elevation_at_zoom(&mut self, ll: LonLat, zoom: u8) -> Option<(f64, bool)> {
        let coord = terrarium_tile_for_lonlat(ll, zoom);
        let from_cache = self.ensure_tile_loaded(coord)?;
        let (front_coord, rgba) = self.lru.front()?;
        debug_assert_eq!(*front_coord, coord);
        let elev = sample_terrarium_rgba(rgba, coord, ll)?;
        Some((elev, from_cache))
    }

    fn ensure_tile_loaded(&mut self, coord: TileCoord) -> Option<bool> {
        if let Some(idx) = self.lru.iter().position(|(c, _)| *c == coord) {
            if idx > 0
                && let Some(entry) = self.lru.remove(idx)
            {
                self.lru.push_front(entry);
            }
            return Some(true);
        }

        let now = unix_now_secs();
        if let Ok(Some(cached)) = self.cache.get(TERRARIUM_SOURCE_ID, coord, now) {
            if let Ok(img) = image::load_from_memory(&cached.data) {
                self.insert_lru(coord, img.to_rgba8());
                return Some(true);
            }
            let _ = self.cache.delete(TERRARIUM_SOURCE_ID, coord);
        }

        if !self.allow_online {
            return None;
        }

        let url = self.format_tile_url(coord);
        let (bytes, etag) = self.fetch_tile_bytes(&url)?;
        let img = image::load_from_memory(&bytes).ok()?.to_rgba8();
        if let Err(err) = self.cache.put(
            TERRARIUM_SOURCE_ID,
            coord,
            &bytes,
            etag.as_deref(),
            now,
            self.max_cache_bytes,
        ) {
            tracing::warn!("Erro ao salvar tile Terrarium no cache: {err}");
        }
        self.insert_lru(coord, img);
        Some(false)
    }

    fn insert_lru(&mut self, coord: TileCoord, image: image::RgbaImage) {
        if self.lru_capacity == 0 {
            return;
        }
        while self.lru.len() >= self.lru_capacity {
            self.lru.pop_back();
        }
        self.lru.push_front((coord, image));
    }

    fn format_tile_url(&self, coord: TileCoord) -> String {
        if let Some(base) = &self.base_url_override {
            let trimmed = base.trim_end_matches('/');
            if trimmed.contains("{z}") && trimmed.contains("{x}") && trimmed.contains("{y}") {
                trimmed
                    .replace("{z}", &coord.z.to_string())
                    .replace("{x}", &coord.x.to_string())
                    .replace("{y}", &coord.y.to_string())
            } else {
                format!("{trimmed}/{}/{}/{}.png", coord.z, coord.x, coord.y)
            }
        } else {
            terrarium_source().format_url(coord)
        }
    }

    fn fetch_tile_bytes(&self, url: &str) -> Option<(Vec<u8>, Option<String>)> {
        let client = &self.client;
        self.runtime.block_on(async move {
            let resp = client.get(url).send().await.ok()?;
            if !resp.status().is_success() {
                return None;
            }
            let etag = resp
                .headers()
                .get(reqwest::header::ETAG)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            let bytes = resp.bytes().await.ok()?;
            Some((bytes.to_vec(), etag))
        })
    }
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
    use std::io::Cursor;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn fonte_terrarium_valida() {
        let src = terrarium_source();
        assert_eq!(src.id, TERRARIUM_SOURCE_ID);
        assert_eq!(src.min_zoom, 0);
        assert_eq!(src.max_zoom, TERRARIUM_MAX_ZOOM);
        assert_eq!(src.scheme, TileScheme::Xyz);
        assert_eq!(src.attribution, "AWS Terrain Tiles (Mapzen / SRTM / GMTED)");
        assert!(src.validate().is_ok());
    }

    #[test]
    fn roundtrip_encode_decode_terrarium_rgb() {
        for &elev in &[0.0, -120.0, 8848.5, -12.25, 1234.5625] {
            let [r, g, b] = encode_terrarium_rgb(elev);
            let decoded = decode_terrarium_rgb(r, g, b);
            assert!(
                (decoded - elev).abs() <= 1.0 / 256.0,
                "elev={elev}, rgb=[{r},{g},{b}], decoded={decoded}"
            );
        }
        assert_eq!(encode_terrarium_rgb(0.0), [128, 0, 0]);
        assert!((decode_terrarium_rgb(128, 0, 0) - 0.0).abs() < 1e-12);
    }

    #[test]
    fn interpolacao_bilinear_sample_terrarium_rgba() {
        let coord = TileCoord::new(10, 380, 580);
        let mut img = image::RgbaImage::new(2, 2);
        let p00 = encode_terrarium_rgb(100.0);
        let p10 = encode_terrarium_rgb(200.0);
        let p01 = encode_terrarium_rgb(300.0);
        let p11 = encode_terrarium_rgb(400.0);
        img.put_pixel(0, 0, image::Rgba([p00[0], p00[1], p00[2], 255]));
        img.put_pixel(1, 0, image::Rgba([p10[0], p10[1], p10[2], 255]));
        img.put_pixel(0, 1, image::Rgba([p01[0], p01[1], p01[2], 255]));
        img.put_pixel(1, 1, image::Rgba([p11[0], p11[1], p11[2], 255]));

        let (left_u, top_v, right_u, bottom_v) = coord.unit_bounds();
        let center_ll = mercator::unit_to_lonlat(
            f64::midpoint(left_u, right_u),
            f64::midpoint(top_v, bottom_v),
        );
        let center_elev = sample_terrarium_rgba(&img, coord, center_ll).expect("dentro do tile");
        assert!((center_elev - 250.0).abs() < 1e-3);

        // Ponto em frac_u = 0.375 -> px = 0.25, frac_v = 0.25 -> py = 0.0:
        // deve interpolar 75% de (0,0)=100 e 25% de (1,0)=200 => 125.0 m.
        let weighted_ll = mercator::unit_to_lonlat(
            left_u + 0.375 * (right_u - left_u),
            top_v + 0.25 * (bottom_v - top_v),
        );
        let weighted_elev =
            sample_terrarium_rgba(&img, coord, weighted_ll).expect("dentro do tile");
        assert!((weighted_elev - 125.0).abs() < 1e-3);

        // Fora do tile deve retornar None.
        let outside_ll = mercator::unit_to_lonlat(right_u + 0.01, top_v + 0.5 * (bottom_v - top_v));
        assert!(sample_terrarium_rgba(&img, coord, outside_ll).is_none());
    }

    #[test]
    fn terrarium_provider_online_e_fallback_offline_sqlite() {
        let dir = std::env::temp_dir().join("rustmaps_test_terrarium_provider");
        let _ = std::fs::remove_dir_all(&dir);
        let db_path = dir.join("terrarium_cache.sqlite");

        let elev_esperada = 1234.5;
        let [r, g, b] = encode_terrarium_rgb(elev_esperada);
        let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([r, g, b, 255]));
        let mut png_buf = Cursor::new(Vec::new());
        img.write_to(&mut png_buf, image::ImageFormat::Png)
            .expect("codificar png");
        let png_bytes = png_buf.into_inner();

        let target_ll = LonLat::new(-46.633_308, -23.550_520);
        let zoom = 12u8;
        let expected_coord = terrarium_tile_for_lonlat(target_ll, zoom);
        let expected_path = format!(
            "/{}/{}/{}.png",
            expected_coord.z, expected_coord.x, expected_coord.y
        );

        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("rt teste");
        let hit_count = Arc::new(AtomicUsize::new(0));
        let listener = rt.block_on(TcpListener::bind("127.0.0.1:0")).expect("bind");
        let addr = listener.local_addr().expect("addr");
        let hits = Arc::clone(&hit_count);
        let path_match = expected_path;
        let task = rt.spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let hits = Arc::clone(&hits);
                let png = png_bytes.clone();
                let expected = path_match.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");
                    if first_line.contains(&expected) {
                        hits.fetch_add(1, Ordering::SeqCst);
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nETag: \"terr-1\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            png.len()
                        );
                        let _ = sock.write_all(header.as_bytes()).await;
                        let _ = sock.write_all(&png).await;
                    } else {
                        let _ = sock
                            .write_all(
                                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            )
                            .await;
                    }
                });
            }
        });

        let base_url = format!("http://{addr}");
        {
            let mut provider = TerrariumProvider::new(
                Some(&db_path),
                DEFAULT_MAX_CACHE_BYTES,
                true,
                Some(base_url),
            )
            .expect("criar provider online");
            provider.set_default_zoom(zoom);

            let (elev, from_cache) = provider
                .sample_elevation(target_ll)
                .expect("amostra online");
            assert!(!from_cache);
            assert!((elev - elev_esperada).abs() < 1e-2);
            assert_eq!(hit_count.load(Ordering::SeqCst), 1);

            // Segunda leitura na mesma sessão vem do cache LRU em memória sem nova requisição HTTP.
            let (elev2, from_cache2) = provider
                .sample_elevation(target_ll)
                .expect("amostra lru memoria");
            assert!(from_cache2);
            assert!((elev2 - elev_esperada).abs() < 1e-2);
            assert_eq!(hit_count.load(Ordering::SeqCst), 1);
        }

        // Desliga o servidor HTTP e recria o provedor 100% offline usando apenas o SQLite salvo.
        task.abort();
        drop(rt);
        {
            let mut offline_provider =
                TerrariumProvider::new(Some(&db_path), DEFAULT_MAX_CACHE_BYTES, false, None)
                    .expect("criar provider offline");
            offline_provider.set_default_zoom(zoom);

            let (elev_off, from_cache_off) = offline_provider
                .sample_elevation(target_ll)
                .expect("amostra offline do sqlite");
            assert!(from_cache_off);
            assert!((elev_off - elev_esperada).abs() < 1e-2);

            // Tile não cacheado com allow_online = false deve retornar None.
            let uncached_ll = LonLat::new(139.6917, 35.6895);
            assert!(offline_provider.sample_elevation(uncached_ll).is_none());
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
