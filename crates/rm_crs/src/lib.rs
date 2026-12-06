//! Sistemas de coordenadas, Web Mercator e reprojeção cartográfica do `RustMaps`.

pub mod format;
pub mod mercator;
pub mod reproject;
pub mod tile;

pub use format::{CoordFormat, format_lonlat};
pub use reproject::{
    COMMON_CRS_PRESETS, CrsError, CrsPreset, CrsSpec, DetectedCrs, Reprojector, lookup_epsg,
    parse_wkt_crs, sirgas2000_utm_epsg, utm_zone_for_lonlat, wgs84_utm_epsg,
};
pub use tile::{MAX_TILE_ZOOM, PositionedTile, TileCoord};

/// Coordenada geográfica em graus decimais (`WGS84`).
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct LonLat {
    pub lon: f64,
    pub lat: f64,
}

impl LonLat {
    #[must_use]
    pub const fn new(lon: f64, lat: f64) -> Self {
        Self { lon, lat }
    }
}
