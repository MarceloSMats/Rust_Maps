//! Fontes XYZ/TMS, catálogo de mapas base, metadados, Wayback e cache `SQLite` offline do `RustMaps`.

pub mod cache;
pub mod eox_history;
pub mod geocode;
pub mod http;
pub mod manager;
pub mod metadata;
pub mod ogc;
pub mod paths;
pub mod source;
pub mod terrarium;
pub mod wayback;
pub mod wfs;
#[cfg(windows)]
mod winhttp;

pub use cache::{CacheError, CacheStats, DEFAULT_MAX_CACHE_BYTES, TileCache};
pub use eox_history::{
    EOX_HISTORY_KV_CACHE_KEY, EOX_WMTS_CAPABILITIES_URL, EoxSentinelRelease,
    embedded_eox_sentinel_releases, merge_eox_releases, parse_eox_wmts_capabilities,
};
pub use geocode::{
    GeocodeProvider, GeocodeResult, build_geocode_url, geocode_cache_key, parse_nominatim_response,
    parse_photon_response, percent_encode_query,
};
pub use http::{
    ConnectivityCheckItem, ConnectivityReport, HttpBackend, HttpClient, HttpError, HttpErrorKind,
    HttpResponse, NetworkConfig, ProxyMode, UserAgentPreset, detect_system_proxy_summary,
    global_network_config, global_network_config_version, run_connectivity_diagnostics,
    set_global_network_config,
};
pub use manager::{
    ConnectivityMode, ManagerConfig, TileEvent, TileManager, WakeupCallback,
    is_esri_placeholder_image,
};
pub use metadata::{
    ESRI_WORLD_IMAGERY_METADATA_URL, ImageryMetadata, build_esri_metadata_query_url,
    metadata_cache_key, parse_esri_metadata_response, static_metadata_for_source,
};
pub use ogc::{
    WmsCapabilities, WmsLayerInfo, WmsStyleInfo, WmtsCapabilities, WmtsLayerInfo,
    build_capabilities_url, build_wms_tile_source, build_wmts_tile_source, fetch_bytes_online,
    fetch_text_online, parse_wms_capabilities, parse_wmts_capabilities,
};
pub use source::{BasemapCatalog, SourceCategory, SourceValidationError, TileScheme, TileSource};
pub use terrarium::{
    DEFAULT_TERRARIUM_ZOOM, TERRARIUM_MAX_ZOOM, TERRARIUM_SOURCE_ID, TERRARIUM_URL_TEMPLATE,
    TerrariumProvider, decode_terrarium_rgb, encode_terrarium_rgb, sample_terrarium_rgba,
    terrarium_source, terrarium_tile_for_lonlat,
};
pub use wayback::{
    WAYBACK_CONFIG_URL, WAYBACK_TILEMAP_BASE, WaybackRelease, parse_tilemap_response,
    parse_wayback_config,
};
pub use wfs::{
    WfsCapabilities, WfsFeatureType, WfsLayerConfig, WfsRawFeature, WfsTileFetchResult,
    build_wfs_tile_url, fetch_wfs_tile_cached, parse_geojson_features, parse_wfs_capabilities,
    wfs_tile_cache_key,
};
