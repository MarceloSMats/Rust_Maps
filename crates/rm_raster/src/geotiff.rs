//! Leitura `GeoTIFF` sob demanda (blocos/strips, overviews e cache LRU em RAM) e reprojeção para tiles Web Mercator.

use geographiclib_rs::{Geodesic, InverseGeodesic};
use rm_crs::mercator::{ground_resolution, unit_to_lonlat};
use rm_crs::{CrsSpec, LonLat, Reprojector, TileCoord, lookup_epsg, parse_wkt_crs};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use thiserror::Error;
use tiff::ColorType;
use tiff::decoder::{ChunkType, Decoder, DecodingResult};
use tiff::tags::{PlanarConfiguration, Tag};

const MAX_CACHED_CHUNKS: usize = 64;
const TILE_SIZE: usize = 256;
const REPROJ_GRID_STEP: usize = 16;
const REPROJ_GRID_N: usize = TILE_SIZE / REPROJ_GRID_STEP + 1;

/// Erros de leitura, reprojeção ou renderização de arquivos raster/`GeoTIFF`.
#[derive(Debug, Error)]
pub enum RasterError {
    #[error("Erro de E/S no arquivo raster '{path}': {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("Erro ao decodificar TIFF/GeoTIFF: {0}")]
    Tiff(#[from] tiff::TiffError),
    #[error("Erro de sistema de coordenadas (SRC): {0}")]
    Crs(#[from] rm_crs::CrsError),
    #[error("Erro ao processar imagem raster: {0}")]
    Image(#[from] image::ImageError),
    #[error("Erro no cache SQLite da pirâmide raster: {0}")]
    Cache(#[from] rm_tiles::CacheError),
    #[error("Georreferenciamento inválido ou ausente: {0}")]
    InvalidGeoTransform(String),
    #[error("Formato raster não suportado: {0}")]
    UnsupportedFormat(String),
    #[error("Geometria inválida ou insuficiente: {0}")]
    EmptyGeometry(String),
}

/// Estilo de renderização de camadas raster no mapa.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum RasterRenderStyle {
    #[default]
    Rgb,
    DemHypsometric,
    DemTerrain,
    DemGrayscale,
}

impl RasterRenderStyle {
    /// Nome legível em PT-BR para exibição na interface.
    #[must_use]
    pub const fn label_pt(self) -> &'static str {
        match self {
            Self::Rgb => "Imagem RGB/Ortofoto",
            Self::DemHypsometric => "Hipsométrico (DEM)",
            Self::DemTerrain => "Relevo Sombreado (DEM)",
            Self::DemGrayscale => "Escala de Cinza (DEM)",
        }
    }

    /// Indica se o estilo representa um modelo digital de elevação (`DEM`).
    #[must_use]
    pub const fn is_dem(self) -> bool {
        !matches!(self, Self::Rgb)
    }
}

/// Transformação afim de 6 parâmetros mapeando coordenadas de pixel `(col, row)` para o `SRC` do raster.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GeoTransform {
    /// Coordenada X do canto superior esquerdo do pixel `(0, 0)`.
    pub origin_x: f64,
    /// Largura do pixel no eixo X (parâmetro `A`).
    pub pixel_width: f64,
    /// Rotação/cisalhamento em X por linha (parâmetro `B`).
    pub row_rot_x: f64,
    /// Coordenada Y do canto superior esquerdo do pixel `(0, 0)`.
    pub origin_y: f64,
    /// Rotação/cisalhamento em Y por coluna (parâmetro `D`).
    pub col_rot_y: f64,
    /// Altura do pixel no eixo Y (parâmetro `E`, tipicamente negativo).
    pub pixel_height: f64,
}

impl GeoTransform {
    /// Cria uma transformação afim simples sem rotação a partir da origem e resolução do pixel.
    #[must_use]
    pub const fn from_origin_scale(
        origin_x: f64,
        origin_y: f64,
        pixel_width: f64,
        pixel_height: f64,
    ) -> Self {
        Self {
            origin_x,
            pixel_width,
            row_rot_x: 0.0,
            origin_y,
            col_rot_y: 0.0,
            pixel_height,
        }
    }

    /// Converte coordenada contínua de pixel `(col, row)` para coordenada geográfica `(x, y)` no `SRC`.
    #[must_use]
    pub fn pixel_to_geo(self, col: f64, row: f64) -> (f64, f64) {
        let gx = self.origin_x + col * self.pixel_width + row * self.row_rot_x;
        let gy = self.origin_y + col * self.col_rot_y + row * self.pixel_height;
        (gx, gy)
    }

    /// Converte coordenada `(x, y)` no `SRC` para coordenada contínua de pixel `(col, row)`.
    #[must_use]
    pub fn geo_to_pixel(self, geo_x: f64, geo_y: f64) -> Option<(f64, f64)> {
        let det = self.pixel_width * self.pixel_height - self.row_rot_x * self.col_rot_y;
        if !det.is_finite() || det.abs() < 1e-24 {
            return None;
        }
        let dx = geo_x - self.origin_x;
        let dy = geo_y - self.origin_y;
        let col = (dx * self.pixel_height - dy * self.row_rot_x) / det;
        let row = (self.pixel_width * dy - self.col_rot_y * dx) / det;
        if col.is_finite() && row.is_finite() {
            Some((col, row))
        } else {
            None
        }
    }

    /// Verifica se todos os parâmetros são finitos e a matriz afim é inversível.
    #[must_use]
    pub fn is_valid(self) -> bool {
        let det = self.pixel_width * self.pixel_height - self.row_rot_x * self.col_rot_y;
        self.origin_x.is_finite()
            && self.pixel_width.is_finite()
            && self.row_rot_x.is_finite()
            && self.origin_y.is_finite()
            && self.col_rot_y.is_finite()
            && self.pixel_height.is_finite()
            && det.is_finite()
            && det.abs() >= 1e-24
    }
}

/// Informações de um nível (`IFD`) ou pirâmide (`overview`) presente no arquivo `GeoTIFF`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct OverviewInfo {
    pub ifd_index: usize,
    pub width: u32,
    pub height: u32,
    pub chunk_width: u32,
    pub chunk_height: u32,
    pub is_tiled: bool,
    pub scale_x: f64,
    pub scale_y: f64,
    pub band_count: u16,
    pub is_planar: bool,
}

/// Metadados extraídos de um arquivo `GeoTIFF`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GeoTiffMeta {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub band_count: u16,
    pub sample_type_label: String,
    pub crs: CrsSpec,
    pub crs_label: String,
    pub geo_transform: GeoTransform,
    pub nodata: Option<f64>,
    pub bounds_crs: (f64, f64, f64, f64),
    pub bounds_wgs84: (f64, f64, f64, f64),
    pub overviews: Vec<OverviewInfo>,
    pub is_likely_dem: bool,
    pub dem_range_m: Option<(f64, f64)>,
}

#[derive(Debug, Clone)]
enum ChunkSamples {
    U8(Vec<u8>),
    I8(Vec<i8>),
    U16(Vec<u16>),
    I16(Vec<i16>),
    U32(Vec<u32>),
    I32(Vec<i32>),
    U64(Vec<u64>),
    I64(Vec<i64>),
    F32(Vec<f32>),
    F64(Vec<f64>),
}

impl ChunkSamples {
    fn from_decoding_result(res: DecodingResult) -> Self {
        match res {
            DecodingResult::U8(v) => Self::U8(v),
            DecodingResult::I8(v) => Self::I8(v),
            DecodingResult::U16(v) => Self::U16(v),
            DecodingResult::I16(v) => Self::I16(v),
            DecodingResult::U32(v) => Self::U32(v),
            DecodingResult::I32(v) => Self::I32(v),
            DecodingResult::U64(v) => Self::U64(v),
            DecodingResult::I64(v) => Self::I64(v),
            DecodingResult::F32(v) => Self::F32(v),
            DecodingResult::F64(v) => Self::F64(v),
            DecodingResult::F16(v) => Self::F32(v.into_iter().map(f32::from).collect()),
        }
    }

    #[allow(clippy::cast_precision_loss)]
    fn get_f64(&self, idx: usize) -> Option<f64> {
        match self {
            Self::U8(v) => v.get(idx).map(|&x| f64::from(x)),
            Self::I8(v) => v.get(idx).map(|&x| f64::from(x)),
            Self::U16(v) => v.get(idx).map(|&x| f64::from(x)),
            Self::I16(v) => v.get(idx).map(|&x| f64::from(x)),
            Self::U32(v) => v.get(idx).map(|&x| f64::from(x)),
            Self::I32(v) => v.get(idx).map(|&x| f64::from(x)),
            Self::U64(v) => v.get(idx).map(|&x| x as f64),
            Self::I64(v) => v.get(idx).map(|&x| x as f64),
            Self::F32(v) => v.get(idx).map(|&x| f64::from(x)),
            Self::F64(v) => v.get(idx).copied(),
        }
    }

    fn normalize_u8(&self, idx: usize) -> u8 {
        match self {
            Self::U8(v) => v.get(idx).copied().unwrap_or(0),
            Self::U16(v) => v.get(idx).map_or(0, |&x| (x >> 8) as u8),
            Self::I16(v) => v.get(idx).map_or(0, |&x| {
                u8::try_from((i32::from(x).clamp(0, 32767) * 255) / 32767).unwrap_or(0)
            }),
            Self::F32(v) => v.get(idx).map_or(0, |&x| float_to_u8(f64::from(x))),
            Self::F64(v) => v.get(idx).map_or(0, |&x| float_to_u8(x)),
            other => other.get_f64(idx).map_or(0, float_to_u8),
        }
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn float_to_u8(val: f64) -> u8 {
    if !val.is_finite() {
        return 0;
    }
    if (0.0..=1.0).contains(&val) {
        (val * 255.0).round().clamp(0.0, 255.0) as u8
    } else {
        val.round().clamp(0.0, 255.0) as u8
    }
}

#[derive(Debug, Clone)]
struct DecodedChunk {
    width: u32,
    height: u32,
    channels: usize,
    samples: ChunkSamples,
}

impl DecodedChunk {
    fn sample_f64(&self, lx: u32, ly: u32, channel: usize) -> Option<f64> {
        if lx >= self.width || ly >= self.height || channel >= self.channels {
            return None;
        }
        let idx = (ly as usize * self.width as usize + lx as usize) * self.channels + channel;
        self.samples.get_f64(idx)
    }

    fn sample_u8(&self, lx: u32, ly: u32, channel: usize) -> u8 {
        if lx >= self.width || ly >= self.height || channel >= self.channels {
            return 0;
        }
        let idx = (ly as usize * self.width as usize + lx as usize) * self.channels + channel;
        self.samples.normalize_u8(idx)
    }
}

struct ChunkLruCache {
    capacity: usize,
    order: VecDeque<(usize, u32)>,
    map: HashMap<(usize, u32), Arc<DecodedChunk>>,
}

impl ChunkLruCache {
    fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            order: VecDeque::with_capacity(capacity.max(1)),
            map: HashMap::with_capacity(capacity.max(1)),
        }
    }

    fn get(&mut self, key: (usize, u32)) -> Option<Arc<DecodedChunk>> {
        let entry = self.map.get(&key).cloned()?;
        if let Some(pos) = self.order.iter().position(|&item| item == key) {
            self.order.remove(pos);
        }
        self.order.push_back(key);
        Some(entry)
    }

    fn insert(&mut self, key: (usize, u32), chunk: Arc<DecodedChunk>) {
        if self.map.contains_key(&key) {
            if let Some(pos) = self.order.iter().position(|&item| item == key) {
                self.order.remove(pos);
            }
            self.order.push_back(key);
            self.map.insert(key, chunk);
            return;
        }
        while self.map.len() >= self.capacity {
            if let Some(oldest) = self.order.pop_front() {
                self.map.remove(&oldest);
            } else {
                break;
            }
        }
        self.order.push_back(key);
        self.map.insert(key, chunk);
    }
}

/// Leitor `GeoTIFF` com decodificação sob demanda por blocos/strips e cache LRU em RAM.
pub struct GeoTiffDataset {
    decoder: Decoder<BufReader<File>>,
    current_ifd: usize,
    meta: GeoTiffMeta,
    chunk_cache: ChunkLruCache,
    wgs84_to_crs: Reprojector,
    chunks_decoded_count: u64,
}

impl GeoTiffDataset {
    /// Abre um arquivo `GeoTIFF`, lê suas tags espaciais e enumera os `IFD`s/`overviews` sem carregar os pixels.
    pub fn open(path: &Path) -> Result<Self, RasterError> {
        let file = File::open(path).map_err(|source| RasterError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let mut decoder = Decoder::new(BufReader::new(file))?;
        let (width, height) = decoder.dimensions()?;
        let color_type = decoder.colortype()?;
        let band_count = color_type.num_samples();
        let sample_type_label = format_sample_label(&mut decoder, color_type)?;
        let geo_keys = read_geokeys(&mut decoder)?;
        let (crs, crs_label) = detect_crs(path, &geo_keys);
        let geo_transform = read_geo_transform(path, &mut decoder, &geo_keys)?;
        let nodata = read_gdal_nodata(&mut decoder);

        let overviews = enumerate_overviews(&mut decoder, width, height)?;
        decoder.seek_to_image(0)?;

        let bounds_crs = compute_bounds_crs(geo_transform, width, height);
        let crs_to_wgs84 = Reprojector::to_wgs84(&crs)?;
        let bounds_wgs84 = compute_bounds_wgs84(geo_transform, width, height, &crs_to_wgs84)?;
        let wgs84_to_crs = Reprojector::from_wgs84(&crs)?;

        let is_likely_dem = band_count == 1
            && (sample_type_label.starts_with('f')
                || sample_type_label.starts_with('i')
                || sample_type_label == "u16"
                || nodata.is_some());

        let meta = GeoTiffMeta {
            path: path.to_path_buf(),
            width,
            height,
            band_count,
            sample_type_label,
            crs,
            crs_label,
            geo_transform,
            nodata,
            bounds_crs,
            bounds_wgs84,
            overviews,
            is_likely_dem,
            dem_range_m: None,
        };

        let mut dataset = Self {
            decoder,
            current_ifd: 0,
            meta,
            chunk_cache: ChunkLruCache::new(MAX_CACHED_CHUNKS),
            wgs84_to_crs,
            chunks_decoded_count: 0,
        };

        if dataset.meta.is_likely_dem {
            dataset.meta.dem_range_m = dataset.estimate_dem_range();
        }
        Ok(dataset)
    }

    /// Retorna os metadados do `GeoTIFF`.
    #[must_use]
    pub const fn meta(&self) -> &GeoTiffMeta {
        &self.meta
    }

    /// Total de blocos/strips efetivamente decodificados do disco nesta instância (útil para diagnóstico/testes).
    #[must_use]
    pub const fn chunks_decoded_count(&self) -> u64 {
        self.chunks_decoded_count
    }

    /// Quantidade de blocos atualmente armazenados no cache LRU em RAM.
    #[must_use]
    pub fn cached_chunk_count(&self) -> usize {
        self.chunk_cache.map.len()
    }

    /// Escolhe o índice de `IFD`/`overview` mais adequado para a escala alvo (pixels base por pixel de saída).
    #[must_use]
    pub fn choose_overview(&self, target_scale_x: f64, target_scale_y: f64) -> usize {
        let target = target_scale_x.min(target_scale_y).max(1.0);
        let mut best_idx = 0usize;
        let mut best_scale = 1.0_f64;

        for ov in &self.meta.overviews {
            let ov_scale = ov.scale_x.min(ov.scale_y);
            if ov_scale <= target * 1.15 && ov_scale > best_scale {
                best_scale = ov_scale;
                best_idx = ov.ifd_index;
            }
        }
        best_idx
    }

    /// Amostra a elevação (em metros/unidade vertical do DEM) na coordenada `WGS84` usando apenas os blocos tocados no `IFD` 0 com interpolação bilinear.
    pub fn sample_elevation_wgs84(&mut self, ll: LonLat) -> Option<f64> {
        let (min_lon, min_lat, max_lon, max_lat) = self.meta.bounds_wgs84;
        let pad = 1e-3;
        if ll.lon < min_lon - pad
            || ll.lon > max_lon + pad
            || ll.lat < min_lat - pad
            || ll.lat > max_lat + pad
        {
            return None;
        }

        let mapped = self
            .wgs84_to_crs
            .transform_coord(geo_types::Coord {
                x: ll.lon,
                y: ll.lat,
            })
            .ok()?;
        let (col, row) = self.meta.geo_transform.geo_to_pixel(mapped.x, mapped.y)?;

        let width_f = f64::from(self.meta.width);
        let height_f = f64::from(self.meta.height);
        if col < 0.0 || col >= width_f || row < 0.0 || row >= height_f {
            return None;
        }

        self.sample_scalar_bilinear(0, col, row, 0)
    }

    /// Renderiza um tile `WebMercator` `256×256` RGBA sob demanda a partir do overview adequado e grade `17×17`.
    pub fn render_mercator_tile(
        &mut self,
        coord: TileCoord,
        style: RasterRenderStyle,
    ) -> Option<Vec<u8>> {
        let (left_u, top_v, right_u, bottom_v) = coord.unit_bounds();
        if !tile_intersects_wgs84(left_u, top_v, right_u, bottom_v, self.meta.bounds_wgs84) {
            return None;
        }

        let grid = self.build_reproj_grid(left_u, top_v, right_u, bottom_v)?;
        let (scale_x, scale_y) = estimate_grid_pixel_scale(&grid);
        let ifd_idx = self.choose_overview(scale_x, scale_y);
        let ov = self.meta.overviews.get(ifd_idx).copied()?;

        let scaled_grid = scale_grid_to_overview(&grid, ov.scale_x, ov.scale_y);

        if style.is_dem() {
            self.render_dem_tile(coord, ov, &scaled_grid, style)
        } else {
            self.render_rgb_tile(ov, &scaled_grid)
        }
    }

    #[allow(clippy::cast_precision_loss)]
    fn build_reproj_grid(
        &self,
        left_u: f64,
        top_v: f64,
        right_u: f64,
        bottom_v: f64,
    ) -> Option<[Option<(f64, f64)>; REPROJ_GRID_N * REPROJ_GRID_N]> {
        let mut grid = [None; REPROJ_GRID_N * REPROJ_GRID_N];
        let mut any_in_bounds = false;
        let width_f = f64::from(self.meta.width);
        let height_f = f64::from(self.meta.height);
        let span_u = right_u - left_u;
        let span_v = bottom_v - top_v;
        let denom = (REPROJ_GRID_N - 1) as f64;

        let mut col_min = f64::INFINITY;
        let mut col_max = f64::NEG_INFINITY;
        let mut row_min = f64::INFINITY;
        let mut row_max = f64::NEG_INFINITY;

        for gy in 0..REPROJ_GRID_N {
            let fy = (gy as f64) / denom;
            let v = top_v + fy * span_v;
            for gx in 0..REPROJ_GRID_N {
                let fx = (gx as f64) / denom;
                let u = left_u + fx * span_u;
                let ll = unit_to_lonlat(u, v);
                if let Ok(mapped) = self.wgs84_to_crs.transform_coord(geo_types::Coord {
                    x: ll.lon,
                    y: ll.lat,
                }) && let Some((px, py)) =
                    self.meta.geo_transform.geo_to_pixel(mapped.x, mapped.y)
                {
                    grid[gy * REPROJ_GRID_N + gx] = Some((px, py));
                    col_min = col_min.min(px);
                    col_max = col_max.max(px);
                    row_min = row_min.min(py);
                    row_max = row_max.max(py);
                    if px >= 0.0 && px < width_f && py >= 0.0 && py < height_f {
                        any_in_bounds = true;
                    }
                }
            }
        }

        let overlaps_raster = any_in_bounds
            || (col_max >= 0.0 && col_min < width_f && row_max >= 0.0 && row_min < height_f);
        if overlaps_raster { Some(grid) } else { None }
    }

    #[allow(clippy::cast_precision_loss)]
    fn render_rgb_tile(
        &mut self,
        ov: OverviewInfo,
        grid: &[Option<(f64, f64)>; REPROJ_GRID_N * REPROJ_GRID_N],
    ) -> Option<Vec<u8>> {
        let mut rgba = vec![0u8; TILE_SIZE * TILE_SIZE * 4];
        let mut has_opaque = false;
        let ov_w = f64::from(ov.width);
        let ov_h = f64::from(ov.height);
        let channels = usize::from(ov.band_count);

        for cell_y in 0..(REPROJ_GRID_N - 1) {
            for cell_x in 0..(REPROJ_GRID_N - 1) {
                let Some(corners) = cell_corners(grid, cell_x, cell_y) else {
                    continue;
                };
                for dy in 0..REPROJ_GRID_STEP {
                    let ty = (dy as f64 + 0.5) / (REPROJ_GRID_STEP as f64);
                    let out_y = cell_y * REPROJ_GRID_STEP + dy;
                    for dx in 0..REPROJ_GRID_STEP {
                        let tx = (dx as f64 + 0.5) / (REPROJ_GRID_STEP as f64);
                        let (px, py) = bilerp_point(corners, tx, ty);
                        if px < 0.0 || px >= ov_w || py < 0.0 || py >= ov_h {
                            continue;
                        }
                        if let Some(pixel) =
                            self.sample_rgba_nearest_or_bilinear(ov, px, py, channels)
                        {
                            let out_x = cell_x * REPROJ_GRID_STEP + dx;
                            let off = (out_y * TILE_SIZE + out_x) * 4;
                            rgba[off..off + 4].copy_from_slice(&pixel);
                            if pixel[3] > 0 {
                                has_opaque = true;
                            }
                        }
                    }
                }
            }
        }

        if has_opaque { Some(rgba) } else { None }
    }

    #[allow(clippy::cast_precision_loss)]
    fn render_dem_tile(
        &mut self,
        coord: TileCoord,
        ov: OverviewInfo,
        grid: &[Option<(f64, f64)>; REPROJ_GRID_N * REPROJ_GRID_N],
        style: RasterRenderStyle,
    ) -> Option<Vec<u8>> {
        let mut elev_buf = vec![f64::NAN; TILE_SIZE * TILE_SIZE];
        let mut has_valid = false;
        let ov_w = f64::from(ov.width);
        let ov_h = f64::from(ov.height);

        for cell_y in 0..(REPROJ_GRID_N - 1) {
            for cell_x in 0..(REPROJ_GRID_N - 1) {
                let Some(corners) = cell_corners(grid, cell_x, cell_y) else {
                    continue;
                };
                for dy in 0..REPROJ_GRID_STEP {
                    let ty = (dy as f64 + 0.5) / (REPROJ_GRID_STEP as f64);
                    let out_y = cell_y * REPROJ_GRID_STEP + dy;
                    for dx in 0..REPROJ_GRID_STEP {
                        let tx = (dx as f64 + 0.5) / (REPROJ_GRID_STEP as f64);
                        let (px, py) = bilerp_point(corners, tx, ty);
                        if px < 0.0 || px >= ov_w || py < 0.0 || py >= ov_h {
                            continue;
                        }
                        if let Some(elev) = self.sample_scalar_bilinear(ov.ifd_index, px, py, 0) {
                            elev_buf[out_y * TILE_SIZE + out_x_for(cell_x, dx)] = elev;
                            has_valid = true;
                        }
                    }
                }
            }
        }

        if !has_valid {
            return None;
        }

        let (_, top_v, _, bottom_v) = coord.unit_bounds();
        let center_lat = unit_to_lonlat(0.5, f64::midpoint(top_v, bottom_v)).lat;
        let meters_per_px =
            ground_resolution(center_lat, f64::from(coord.z), TILE_SIZE as f64).max(0.1);
        let (range_min, range_max) = self.meta.dem_range_m.unwrap_or((0.0, 2500.0));
        Some(shade_dem_buffer(
            &elev_buf,
            meters_per_px,
            range_min,
            range_max,
            style,
        ))
    }

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn estimate_dem_range(&mut self) -> Option<(f64, f64)> {
        let ov_idx = self.meta.overviews.last().map_or(0, |ov| ov.ifd_index);
        let ov = self.meta.overviews.get(ov_idx).copied()?;
        let steps = 12u32;
        let mut min_v = f64::INFINITY;
        let mut max_v = f64::NEG_INFINITY;

        for sy in 0..steps {
            let py = ((f64::from(sy) + 0.5) / f64::from(steps)) * f64::from(ov.height);
            for sx in 0..steps {
                let px = ((f64::from(sx) + 0.5) / f64::from(steps)) * f64::from(ov.width);
                if let Some(val) = self.sample_scalar_raw(ov_idx, px as u32, py as u32, 0) {
                    min_v = min_v.min(val);
                    max_v = max_v.max(val);
                }
            }
        }

        if min_v.is_finite() && max_v.is_finite() {
            let span = (max_v - min_v).max(1.0);
            Some((min_v, min_v + span))
        } else {
            None
        }
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    fn sample_scalar_bilinear(
        &mut self,
        ifd_index: usize,
        col: f64,
        row: f64,
        channel: usize,
    ) -> Option<f64> {
        let ov = self.meta.overviews.get(ifd_index).copied()?;
        if ov.width == 0 || ov.height == 0 {
            return None;
        }
        let max_x = f64::from(ov.width - 1);
        let max_y = f64::from(ov.height - 1);
        let cx = (col - 0.5).clamp(0.0, max_x);
        let cy = (row - 0.5).clamp(0.0, max_y);

        let x0 = cx.floor() as u32;
        let y0 = cy.floor() as u32;
        let x1 = (x0 + 1).min(ov.width - 1);
        let y1 = (y0 + 1).min(ov.height - 1);
        let fx = cx - f64::from(x0);
        let fy = cy - f64::from(y0);

        let near_x = if fx >= 0.5 { x1 } else { x0 };
        let near_y = if fy >= 0.5 { y1 } else { y0 };
        let nearest = self.sample_scalar_raw(ifd_index, near_x, near_y, channel)?;

        let v00 = self.sample_scalar_raw(ifd_index, x0, y0, channel);
        let v10 = self.sample_scalar_raw(ifd_index, x1, y0, channel);
        let v01 = self.sample_scalar_raw(ifd_index, x0, y1, channel);
        let v11 = self.sample_scalar_raw(ifd_index, x1, y1, channel);

        if let (Some(a), Some(b), Some(c), Some(d)) = (v00, v10, v01, v11) {
            let top = a + (b - a) * fx;
            let bot = c + (d - c) * fx;
            Some(top + (bot - top) * fy)
        } else {
            Some(nearest)
        }
    }

    fn sample_scalar_raw(
        &mut self,
        ifd_index: usize,
        px: u32,
        py: u32,
        channel: usize,
    ) -> Option<f64> {
        let ov = self.meta.overviews.get(ifd_index).copied()?;
        if px >= ov.width || py >= ov.height {
            return None;
        }
        let (chunk, lx, ly) = self.chunk_for_pixel(ov, px, py).ok()?;
        let val = chunk.sample_f64(lx, ly, channel)?;
        if is_nodata(val, self.meta.nodata) {
            None
        } else {
            Some(val)
        }
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    fn sample_rgba_nearest_or_bilinear(
        &mut self,
        ov: OverviewInfo,
        col: f64,
        row: f64,
        channels: usize,
    ) -> Option<[u8; 4]> {
        if ov.width == 0 || ov.height == 0 || channels == 0 {
            return None;
        }
        let max_x = f64::from(ov.width - 1);
        let max_y = f64::from(ov.height - 1);
        let cx = (col - 0.5).clamp(0.0, max_x);
        let cy = (row - 0.5).clamp(0.0, max_y);

        let x0 = cx.floor() as u32;
        let y0 = cy.floor() as u32;
        let x1 = (x0 + 1).min(ov.width - 1);
        let y1 = (y0 + 1).min(ov.height - 1);
        let fx = cx - f64::from(x0);
        let fy = cy - f64::from(y0);

        let near_x = if fx >= 0.5 { x1 } else { x0 };
        let near_y = if fy >= 0.5 { y1 } else { y0 };
        let near = self.sample_pixel_rgba(ov, near_x, near_y, channels)?;
        if near[3] == 0 {
            return None;
        }

        let p00 = self.sample_pixel_rgba(ov, x0, y0, channels);
        let p10 = self.sample_pixel_rgba(ov, x1, y0, channels);
        let p01 = self.sample_pixel_rgba(ov, x0, y1, channels);
        let p11 = self.sample_pixel_rgba(ov, x1, y1, channels);

        if let (Some(a), Some(b), Some(c), Some(d)) = (p00, p10, p01, p11)
            && a[3] > 0
            && b[3] > 0
            && c[3] > 0
            && d[3] > 0
        {
            Some(bilerp_rgba(a, b, c, d, fx, fy))
        } else {
            Some(near)
        }
    }

    fn sample_pixel_rgba(
        &mut self,
        ov: OverviewInfo,
        px: u32,
        py: u32,
        channels: usize,
    ) -> Option<[u8; 4]> {
        let (chunk, lx, ly) = self.chunk_for_pixel(ov, px, py).ok()?;
        let nodata = self.meta.nodata;

        let rgba = match channels {
            1 => {
                if let Some(nd) = nodata
                    && let Some(raw) = chunk.sample_f64(lx, ly, 0)
                    && is_nodata(raw, Some(nd))
                {
                    return Some([0, 0, 0, 0]);
                }
                let gray = chunk.sample_u8(lx, ly, 0);
                [gray, gray, gray, 255]
            }
            2 => {
                let gray = chunk.sample_u8(lx, ly, 0);
                let alpha = chunk.sample_u8(lx, ly, 1);
                [gray, gray, gray, alpha]
            }
            3 => {
                if let Some(nd) = nodata
                    && let (Some(r), Some(g), Some(b)) = (
                        chunk.sample_f64(lx, ly, 0),
                        chunk.sample_f64(lx, ly, 1),
                        chunk.sample_f64(lx, ly, 2),
                    )
                    && is_nodata(r, Some(nd))
                    && is_nodata(g, Some(nd))
                    && is_nodata(b, Some(nd))
                {
                    return Some([0, 0, 0, 0]);
                }
                [
                    chunk.sample_u8(lx, ly, 0),
                    chunk.sample_u8(lx, ly, 1),
                    chunk.sample_u8(lx, ly, 2),
                    255,
                ]
            }
            _ => [
                chunk.sample_u8(lx, ly, 0),
                chunk.sample_u8(lx, ly, 1),
                chunk.sample_u8(lx, ly, 2),
                chunk.sample_u8(lx, ly, 3),
            ],
        };
        Some(rgba)
    }

    fn chunk_for_pixel(
        &mut self,
        ov: OverviewInfo,
        px: u32,
        py: u32,
    ) -> Result<(Arc<DecodedChunk>, u32, u32), RasterError> {
        let cw = ov.chunk_width.max(1);
        let ch = ov.chunk_height.max(1);
        let chunks_across = ov.width.div_ceil(cw);
        let chunk_col = px / cw;
        let chunk_row = py / ch;
        let chunk_index = chunk_row * chunks_across + chunk_col;
        let lx = px % cw;
        let ly = py % ch;

        let chunk = self.get_or_decode_chunk(ov, chunk_index)?;
        Ok((chunk, lx, ly))
    }

    fn get_or_decode_chunk(
        &mut self,
        ov: OverviewInfo,
        chunk_index: u32,
    ) -> Result<Arc<DecodedChunk>, RasterError> {
        let key = (ov.ifd_index, chunk_index);
        if let Some(cached) = self.chunk_cache.get(key) {
            return Ok(cached);
        }

        if self.current_ifd != ov.ifd_index {
            self.decoder.seek_to_image(ov.ifd_index)?;
            self.current_ifd = ov.ifd_index;
        }

        let (data_w, data_h) = self.decoder.chunk_data_dimensions(chunk_index);
        let channels = usize::from(ov.band_count);

        let samples = if ov.is_planar && channels > 1 {
            let chunks_per_plane = ov.width.div_ceil(ov.chunk_width.max(1))
                * ov.height.div_ceil(ov.chunk_height.max(1));
            decode_planar_chunk(&mut self.decoder, chunk_index, chunks_per_plane, channels)?
        } else {
            let res = self.decoder.read_chunk(chunk_index)?;
            ChunkSamples::from_decoding_result(res)
        };

        self.chunks_decoded_count += 1;
        let decoded = Arc::new(DecodedChunk {
            width: data_w,
            height: data_h,
            channels,
            samples,
        });
        self.chunk_cache.insert(key, Arc::clone(&decoded));
        Ok(decoded)
    }
}

const fn out_x_for(cell_x: usize, dx: usize) -> usize {
    cell_x * REPROJ_GRID_STEP + dx
}

fn decode_planar_chunk(
    decoder: &mut Decoder<BufReader<File>>,
    chunk_index: u32,
    chunks_per_plane: u32,
    channels: usize,
) -> Result<ChunkSamples, RasterError> {
    let mut planes = Vec::with_capacity(channels);
    for ch in 0..channels {
        let idx = chunk_index + u32::try_from(ch).unwrap_or(0) * chunks_per_plane;
        planes.push(ChunkSamples::from_decoding_result(decoder.read_chunk(idx)?));
    }

    match &planes[0] {
        ChunkSamples::U8(first) => Ok(ChunkSamples::U8(interleave_planes(
            first.len(),
            channels,
            &planes,
            |p, i| match p {
                ChunkSamples::U8(v) => v[i],
                _ => 0,
            },
        ))),
        ChunkSamples::U16(first) => Ok(ChunkSamples::U16(interleave_planes(
            first.len(),
            channels,
            &planes,
            |p, i| match p {
                ChunkSamples::U16(v) => v[i],
                _ => 0,
            },
        ))),
        ChunkSamples::F32(first) => Ok(ChunkSamples::F32(interleave_planes(
            first.len(),
            channels,
            &planes,
            |p, i| match p {
                ChunkSamples::F32(v) => v[i],
                _ => 0.0,
            },
        ))),
        ChunkSamples::F64(first) => Ok(ChunkSamples::F64(interleave_planes(
            first.len(),
            channels,
            &planes,
            |p, i| match p {
                ChunkSamples::F64(v) => v[i],
                _ => 0.0,
            },
        ))),
        _ => {
            let len = match &planes[0] {
                ChunkSamples::I8(v) => v.len(),
                ChunkSamples::I16(v) => v.len(),
                ChunkSamples::U32(v) => v.len(),
                ChunkSamples::I32(v) => v.len(),
                ChunkSamples::U64(v) => v.len(),
                ChunkSamples::I64(v) => v.len(),
                _ => 0,
            };
            let mut out = Vec::with_capacity(len * channels);
            for i in 0..len {
                for plane in &planes {
                    out.push(plane.get_f64(i).unwrap_or(f64::NAN));
                }
            }
            Ok(ChunkSamples::F64(out))
        }
    }
}

fn interleave_planes<T: Copy>(
    pixel_count: usize,
    channels: usize,
    planes: &[ChunkSamples],
    get: impl Fn(&ChunkSamples, usize) -> T,
) -> Vec<T> {
    let mut out = Vec::with_capacity(pixel_count * channels);
    for i in 0..pixel_count {
        for plane in planes {
            out.push(get(plane, i));
        }
    }
    out
}

fn is_nodata(val: f64, nodata: Option<f64>) -> bool {
    if !val.is_finite() {
        return true;
    }
    let Some(nd) = nodata else {
        return false;
    };
    if !nd.is_finite() {
        return false;
    }
    let tol = 1e-5_f64 * nd.abs().max(1.0);
    (val - nd).abs() <= tol
}

fn format_sample_label(
    decoder: &mut Decoder<BufReader<File>>,
    color: ColorType,
) -> Result<String, RasterError> {
    let bits = color.bit_depth();
    let fmt = decoder
        .find_tag(Tag::SampleFormat)?
        .and_then(|v| v.into_u16_vec().ok())
        .and_then(|v| v.first().copied())
        .unwrap_or(1);

    let prefix = match fmt {
        2 => "i",
        3 => "f",
        _ => "u",
    };
    Ok(format!("{prefix}{bits}"))
}

#[derive(Debug, Default)]
struct GeoKeys {
    raster_type: Option<u16>,
    geographic_epsg: Option<u16>,
    projected_epsg: Option<u16>,
}

fn read_geokeys(decoder: &mut Decoder<BufReader<File>>) -> Result<GeoKeys, RasterError> {
    let Some(val) = decoder.find_tag(Tag::GeoKeyDirectoryTag)? else {
        return Ok(GeoKeys::default());
    };
    let raw = val.into_u16_vec()?;
    if raw.len() < 4 {
        return Ok(GeoKeys::default());
    }
    let num_keys = usize::from(raw[3]);
    let mut keys = GeoKeys::default();

    for idx in 0..num_keys {
        let base = 4 + idx * 4;
        if base + 3 >= raw.len() {
            break;
        }
        let key_id = raw[base];
        let tiff_loc = raw[base + 1];
        let val_offset = raw[base + 3];
        if tiff_loc != 0 {
            continue;
        }
        match key_id {
            1025 => keys.raster_type = Some(val_offset),
            2048 => keys.geographic_epsg = Some(val_offset),
            3072 => keys.projected_epsg = Some(val_offset),
            _ => {}
        }
    }
    Ok(keys)
}

fn detect_crs(path: &Path, keys: &GeoKeys) -> (CrsSpec, String) {
    for code in [keys.projected_epsg, keys.geographic_epsg]
        .into_iter()
        .flatten()
    {
        if code != 0 && code != 32767 && lookup_epsg(code).is_some() {
            let spec = CrsSpec::Epsg(code);
            return (spec.clone(), spec.display_label());
        }
    }

    let prj_path = path.with_extension("prj");
    if let Ok(wkt) = std::fs::read_to_string(&prj_path)
        && let Some(detected) = parse_wkt_crs(&wkt)
    {
        return (detected.spec, detected.label);
    }

    let fallback = CrsSpec::wgs84();
    (fallback.clone(), fallback.display_label())
}

fn read_geo_transform(
    path: &Path,
    decoder: &mut Decoder<BufReader<File>>,
    keys: &GeoKeys,
) -> Result<GeoTransform, RasterError> {
    if let Some(tag) = decoder.find_tag(Tag::ModelTransformationTag)? {
        let m = tag.into_f64_vec()?;
        if m.len() >= 16 {
            let gt = GeoTransform {
                origin_x: m[3],
                pixel_width: m[0],
                row_rot_x: m[1],
                origin_y: m[7],
                col_rot_y: m[4],
                pixel_height: m[5],
            };
            if gt.is_valid() {
                return Ok(adjust_pixel_is_point(gt, keys.raster_type));
            }
        }
    }

    if let (Some(tie_val), Some(scale_val)) = (
        decoder.find_tag(Tag::ModelTiepointTag)?,
        decoder.find_tag(Tag::ModelPixelScaleTag)?,
    ) {
        let tie = tie_val.into_f64_vec()?;
        let scale = scale_val.into_f64_vec()?;
        if tie.len() >= 6 && scale.len() >= 2 && scale[0] != 0.0 && scale[1] != 0.0 {
            let pw = scale[0];
            let ph = -scale[1];
            let ox = tie[3] - tie[0] * pw;
            let oy = tie[4] - tie[1] * ph;
            let gt = GeoTransform::from_origin_scale(ox, oy, pw, ph);
            if gt.is_valid() {
                return Ok(adjust_pixel_is_point(gt, keys.raster_type));
            }
        }
    }

    if let Some(gt) = read_adjacent_worldfile(path) {
        return Ok(gt);
    }

    Err(RasterError::InvalidGeoTransform(
        "Tags GeoTIFF (ModelTiepoint/ModelPixelScale/ModelTransformation) e worldfile (.tfw/.tifw/.wld) ausentes".to_owned(),
    ))
}

fn adjust_pixel_is_point(mut gt: GeoTransform, raster_type: Option<u16>) -> GeoTransform {
    if raster_type == Some(2) {
        gt.origin_x -= 0.5 * gt.pixel_width + 0.5 * gt.row_rot_x;
        gt.origin_y -= 0.5 * gt.col_rot_y + 0.5 * gt.pixel_height;
    }
    gt
}

fn read_adjacent_worldfile(path: &Path) -> Option<GeoTransform> {
    for ext in ["tfw", "tifw", "wld", "TFW", "TIFW", "WLD"] {
        let candidate = path.with_extension(ext);
        if let Ok(text) = std::fs::read_to_string(&candidate) {
            let nums: Vec<f64> = text
                .lines()
                .filter_map(|line| line.trim().parse::<f64>().ok())
                .collect();
            if nums.len() >= 6 {
                let pixel_width = nums[0];
                let col_rot_y = nums[1];
                let row_rot_x = nums[2];
                let pixel_height = nums[3];
                let center_x = nums[4];
                let center_y = nums[5];
                let gt = GeoTransform {
                    origin_x: center_x - 0.5 * pixel_width - 0.5 * row_rot_x,
                    pixel_width,
                    row_rot_x,
                    origin_y: center_y - 0.5 * col_rot_y - 0.5 * pixel_height,
                    col_rot_y,
                    pixel_height,
                };
                if gt.is_valid() {
                    return Some(gt);
                }
            }
        }
    }
    None
}

fn read_gdal_nodata(decoder: &mut Decoder<BufReader<File>>) -> Option<f64> {
    let val = decoder.find_tag(Tag::GdalNodata).ok()??;
    let raw = val.into_string().ok()?;
    let trimmed = raw.trim().trim_end_matches('\0').trim();
    if trimmed.is_empty() {
        return None;
    }
    trimmed.parse::<f64>().ok()
}

fn enumerate_overviews(
    decoder: &mut Decoder<BufReader<File>>,
    base_width: u32,
    base_height: u32,
) -> Result<Vec<OverviewInfo>, RasterError> {
    let mut list = Vec::new();
    let mut ifd_index = 0usize;

    loop {
        let (width, height) = decoder.dimensions()?;
        let (chunk_width, chunk_height) = decoder.chunk_dimensions();
        let is_tiled = decoder.get_chunk_type() == ChunkType::Tile;
        let band_count = decoder.colortype()?.num_samples();
        let planar = decoder
            .find_tag(Tag::PlanarConfiguration)?
            .and_then(|v| v.into_u16().ok())
            .is_some_and(|p| p == PlanarConfiguration::Planar.to_u16());

        let scale_x = f64::from(base_width) / f64::from(width.max(1));
        let scale_y = f64::from(base_height) / f64::from(height.max(1));

        list.push(OverviewInfo {
            ifd_index,
            width,
            height,
            chunk_width,
            chunk_height,
            is_tiled,
            scale_x,
            scale_y,
            band_count,
            is_planar: planar,
        });

        if !decoder.more_images() {
            break;
        }
        if decoder.next_image().is_err() {
            break;
        }
        ifd_index += 1;
    }

    Ok(list)
}

fn compute_bounds_crs(gt: GeoTransform, width: u32, height: u32) -> (f64, f64, f64, f64) {
    let w = f64::from(width);
    let h = f64::from(height);
    let corners = [
        gt.pixel_to_geo(0.0, 0.0),
        gt.pixel_to_geo(w, 0.0),
        gt.pixel_to_geo(0.0, h),
        gt.pixel_to_geo(w, h),
    ];
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for (cx, cy) in corners {
        min_x = min_x.min(cx);
        max_x = max_x.max(cx);
        min_y = min_y.min(cy);
        max_y = max_y.max(cy);
    }
    (min_x, min_y, max_x, max_y)
}

fn compute_bounds_wgs84(
    gt: GeoTransform,
    width: u32,
    height: u32,
    to_wgs84: &Reprojector,
) -> Result<(f64, f64, f64, f64), RasterError> {
    let steps = 4u32;
    let mut min_lon = f64::INFINITY;
    let mut min_lat = f64::INFINITY;
    let mut max_lon = f64::NEG_INFINITY;
    let mut max_lat = f64::NEG_INFINITY;

    for sy in 0..=steps {
        let row = f64::from(height) * (f64::from(sy) / f64::from(steps));
        for sx in 0..=steps {
            let col = f64::from(width) * (f64::from(sx) / f64::from(steps));
            let (gx, gy) = gt.pixel_to_geo(col, row);
            if let Ok(ll) = to_wgs84.transform_coord(geo_types::Coord { x: gx, y: gy }) {
                min_lon = min_lon.min(ll.x);
                max_lon = max_lon.max(ll.x);
                min_lat = min_lat.min(ll.y);
                max_lat = max_lat.max(ll.y);
            }
        }
    }

    if !min_lon.is_finite() || !min_lat.is_finite() {
        return Err(RasterError::InvalidGeoTransform(
            "Não foi possível projetar os limites do raster para WGS 84".to_owned(),
        ));
    }
    Ok((min_lon, min_lat, max_lon, max_lat))
}

/// Sugere um par `(min_zoom, max_zoom)` adequado ao raster a partir de seus limites em `WGS 84` e dimensões.
#[must_use]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
pub fn suggest_zoom_range(bounds_wgs84: (f64, f64, f64, f64), width: u32, height: u32) -> (u8, u8) {
    let (lon_west, lat_south, lon_east, lat_north) = bounds_wgs84;
    let center_lat = f64::midpoint(lat_south, lat_north);
    let g = Geodesic::wgs84();
    let width_m: f64 = g.inverse(center_lat, lon_west, center_lat, lon_east);
    let center_lon = f64::midpoint(lon_west, lon_east);
    let height_m: f64 = g.inverse(lat_south, center_lon, lat_north, center_lon);

    let gsd_x = (width_m / f64::from(width.max(1))).max(0.05);
    let gsd_y = (height_m / f64::from(height.max(1))).max(0.05);
    let gsd = gsd_x.min(gsd_y);

    let eq_res = ground_resolution(center_lat, 0.0, TILE_SIZE as f64);
    let native_z = (eq_res / gsd).log2().ceil().clamp(0.0, 21.0) as u8;
    let max_zoom = native_z.saturating_add(2).clamp(14, 22);
    let min_zoom = native_z.saturating_sub(10).min(8);
    (min_zoom, max_zoom)
}

fn tile_intersects_wgs84(
    left_u: f64,
    top_v: f64,
    right_u: f64,
    bottom_v: f64,
    bounds_wgs84: (f64, f64, f64, f64),
) -> bool {
    let nw = unit_to_lonlat(left_u, top_v);
    let se = unit_to_lonlat(right_u, bottom_v);
    let tile_min_lon = nw.lon.min(se.lon);
    let tile_max_lon = nw.lon.max(se.lon);
    let tile_min_lat = nw.lat.min(se.lat);
    let tile_max_lat = nw.lat.max(se.lat);
    let (r_min_lon, r_min_lat, r_max_lon, r_max_lat) = bounds_wgs84;

    tile_max_lon >= r_min_lon
        && tile_min_lon <= r_max_lon
        && tile_max_lat >= r_min_lat
        && tile_min_lat <= r_max_lat
}

#[allow(clippy::cast_precision_loss)]
fn estimate_grid_pixel_scale(
    grid: &[Option<(f64, f64)>; REPROJ_GRID_N * REPROJ_GRID_N],
) -> (f64, f64) {
    let mut acc_horiz = 0.0;
    let mut acc_vert = 0.0;
    let mut count = 0usize;
    let step = REPROJ_GRID_STEP as f64;

    for gy in 0..(REPROJ_GRID_N - 1) {
        for gx in 0..(REPROJ_GRID_N - 1) {
            if let (Some((x00, y00)), Some((x10, y10)), Some((x01, y01))) = (
                grid[gy * REPROJ_GRID_N + gx],
                grid[gy * REPROJ_GRID_N + gx + 1],
                grid[(gy + 1) * REPROJ_GRID_N + gx],
            ) {
                let dx = (x10 - x00).hypot(y10 - y00) / step;
                let dy = (x01 - x00).hypot(y01 - y00) / step;
                if dx.is_finite() && dy.is_finite() && dx > 0.0 && dy > 0.0 {
                    acc_horiz += dx;
                    acc_vert += dy;
                    count += 1;
                }
            }
        }
    }

    if count == 0 {
        (1.0, 1.0)
    } else {
        let n = count as f64;
        ((acc_horiz / n).max(1.0), (acc_vert / n).max(1.0))
    }
}

fn scale_grid_to_overview(
    grid: &[Option<(f64, f64)>; REPROJ_GRID_N * REPROJ_GRID_N],
    scale_x: f64,
    scale_y: f64,
) -> [Option<(f64, f64)>; REPROJ_GRID_N * REPROJ_GRID_N] {
    let inv_x = 1.0 / scale_x.max(1e-6);
    let inv_y = 1.0 / scale_y.max(1e-6);
    let mut out = [None; REPROJ_GRID_N * REPROJ_GRID_N];
    for (dst, src) in out.iter_mut().zip(grid.iter()) {
        *dst = src.map(|(px, py)| (px * inv_x, py * inv_y));
    }
    out
}

fn cell_corners(
    grid: &[Option<(f64, f64)>; REPROJ_GRID_N * REPROJ_GRID_N],
    cx: usize,
    cy: usize,
) -> Option<[(f64, f64); 4]> {
    let p00 = grid[cy * REPROJ_GRID_N + cx]?;
    let p10 = grid[cy * REPROJ_GRID_N + cx + 1]?;
    let p01 = grid[(cy + 1) * REPROJ_GRID_N + cx]?;
    let p11 = grid[(cy + 1) * REPROJ_GRID_N + cx + 1]?;
    Some([p00, p10, p01, p11])
}

fn bilerp_point(c: [(f64, f64); 4], tx: f64, ty: f64) -> (f64, f64) {
    let top_x = c[0].0 + (c[1].0 - c[0].0) * tx;
    let bot_x = c[2].0 + (c[3].0 - c[2].0) * tx;
    let top_y = c[0].1 + (c[1].1 - c[0].1) * tx;
    let bot_y = c[2].1 + (c[3].1 - c[2].1) * tx;
    (top_x + (bot_x - top_x) * ty, top_y + (bot_y - top_y) * ty)
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn bilerp_rgba(a: [u8; 4], b: [u8; 4], c: [u8; 4], d: [u8; 4], fx: f64, fy: f64) -> [u8; 4] {
    let mut out = [0u8; 4];
    for ch in 0..4 {
        let v00 = f64::from(a[ch]);
        let v10 = f64::from(b[ch]);
        let v01 = f64::from(c[ch]);
        let v11 = f64::from(d[ch]);
        let top = v00 + (v10 - v00) * fx;
        let bot = v01 + (v11 - v01) * fx;
        out[ch] = (top + (bot - top) * fy).round().clamp(0.0, 255.0) as u8;
    }
    out
}

fn shade_dem_buffer(
    elev: &[f64],
    meters_per_px: f64,
    range_min: f64,
    range_max: f64,
    style: RasterRenderStyle,
) -> Vec<u8> {
    let mut rgba = vec![0u8; TILE_SIZE * TILE_SIZE * 4];
    let span = (range_max - range_min).max(1.0);
    let az_rad = 315.0_f64.to_radians();
    let alt_rad = 45.0_f64.to_radians();

    for py in 0..TILE_SIZE {
        for px in 0..TILE_SIZE {
            let idx = py * TILE_SIZE + px;
            let z = elev[idx];
            if !z.is_finite() {
                continue;
            }
            let shade = compute_hillshade(elev, px, py, z, meters_per_px, az_rad, alt_rad);
            let norm = ((z - range_min) / span).clamp(0.0, 1.0);
            let base_rgb = dem_color_ramp(norm, style);
            let shaded = apply_hillshade(base_rgb, shade, style);
            let off = idx * 4;
            rgba[off] = shaded[0];
            rgba[off + 1] = shaded[1];
            rgba[off + 2] = shaded[2];
            rgba[off + 3] = 255;
        }
    }
    rgba
}

#[allow(clippy::cast_precision_loss)]
fn compute_hillshade(
    elev: &[f64],
    px: usize,
    py: usize,
    z_center: f64,
    meters_per_px: f64,
    az_rad: f64,
    alt_rad: f64,
) -> f64 {
    let x_prev = px.saturating_sub(1);
    let x_next = (px + 1).min(TILE_SIZE - 1);
    let y_prev = py.saturating_sub(1);
    let y_next = (py + 1).min(TILE_SIZE - 1);

    let zl = elev[py * TILE_SIZE + x_prev];
    let zr = elev[py * TILE_SIZE + x_next];
    let zu = elev[y_prev * TILE_SIZE + px];
    let zd = elev[y_next * TILE_SIZE + px];

    let left = if zl.is_finite() { zl } else { z_center };
    let right = if zr.is_finite() { zr } else { z_center };
    let up = if zu.is_finite() { zu } else { z_center };
    let down = if zd.is_finite() { zd } else { z_center };

    let horiz_span_m = ((x_next - x_prev).max(1) as f64) * meters_per_px;
    let vert_span_m = ((y_next - y_prev).max(1) as f64) * meters_per_px;
    let grad_east = (right - left) / horiz_span_m;
    let grad_south = (down - up) / vert_span_m;

    let slope = grad_east.hypot(grad_south).atan();
    let aspect = (-grad_south).atan2(-grad_east);
    let hs = alt_rad.sin() * slope.cos() + alt_rad.cos() * slope.sin() * (az_rad - aspect).cos();
    hs.clamp(0.15, 1.0)
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn apply_hillshade(rgb: [u8; 3], shade: f64, style: RasterRenderStyle) -> [u8; 3] {
    let factor = match style {
        RasterRenderStyle::DemTerrain => 0.45 + 0.70 * shade,
        RasterRenderStyle::DemHypsometric | RasterRenderStyle::DemGrayscale => 0.65 + 0.45 * shade,
        RasterRenderStyle::Rgb => 1.0,
    };
    [
        (f64::from(rgb[0]) * factor).round().clamp(0.0, 255.0) as u8,
        (f64::from(rgb[1]) * factor).round().clamp(0.0, 255.0) as u8,
        (f64::from(rgb[2]) * factor).round().clamp(0.0, 255.0) as u8,
    ]
}

fn dem_color_ramp(t: f64, style: RasterRenderStyle) -> [u8; 3] {
    match style {
        RasterRenderStyle::DemGrayscale => {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let g = (30.0 + t * 215.0).round().clamp(0.0, 255.0) as u8;
            [g, g, g]
        }
        RasterRenderStyle::DemHypsometric => {
            const STOPS: &[(f64, [u8; 3])] = &[
                (0.00, [46, 125, 68]),
                (0.25, [134, 184, 92]),
                (0.50, [224, 198, 114]),
                (0.75, [168, 114, 72]),
                (0.92, [158, 148, 142]),
                (1.00, [242, 245, 248]),
            ];
            lerp_color_stops(STOPS, t)
        }
        RasterRenderStyle::DemTerrain | RasterRenderStyle::Rgb => {
            const STOPS: &[(f64, [u8; 3])] = &[
                (0.00, [92, 138, 92]),
                (0.35, [148, 174, 116]),
                (0.65, [196, 178, 138]),
                (0.88, [168, 154, 142]),
                (1.00, [228, 228, 228]),
            ];
            lerp_color_stops(STOPS, t)
        }
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn lerp_color_stops(stops: &[(f64, [u8; 3])], t: f64) -> [u8; 3] {
    let clamped = t.clamp(0.0, 1.0);
    for pair in stops.windows(2) {
        let (t0, c0) = pair[0];
        let (t1, c1) = pair[1];
        if clamped <= t1 {
            let local = ((clamped - t0) / (t1 - t0).max(1e-9)).clamp(0.0, 1.0);
            return [
                (f64::from(c0[0]) + (f64::from(c1[0]) - f64::from(c0[0])) * local).round() as u8,
                (f64::from(c0[1]) + (f64::from(c1[1]) - f64::from(c0[1])) * local).round() as u8,
                (f64::from(c0[2]) + (f64::from(c1[2]) - f64::from(c0[2])) * local).round() as u8,
            ];
        }
    }
    stops.last().map_or([128, 128, 128], |&(_, c)| c)
}
