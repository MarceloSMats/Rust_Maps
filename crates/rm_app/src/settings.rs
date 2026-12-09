//! Preferências e configurações persistentes do `RustMaps`.

use crate::strings;
use crate::theme::{Accent, ThemeMode};
use rm_crs::CoordFormat;
use rm_raster::RasterRenderStyle;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Tipo de alqueire usado em medições rurais de área.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AlqueireKind {
    /// Alqueire paulista: 2,42 hectares (24.200 m²).
    #[default]
    Paulista,
    /// Alqueire mineiro/goiano: 4,84 hectares (48.400 m²).
    Mineiro,
}

impl AlqueireKind {
    pub const ALL: [Self; 2] = [Self::Paulista, Self::Mineiro];

    /// Área equivalente em hectares.
    #[allow(dead_code)]
    pub const fn hectares(self) -> f64 {
        match self {
            Self::Paulista => 2.42,
            Self::Mineiro => 4.84,
        }
    }

    /// Área equivalente em metros quadrados.
    #[allow(dead_code)]
    pub const fn sq_meters(self) -> f64 {
        match self {
            Self::Paulista => 24_200.0,
            Self::Mineiro => 48_400.0,
        }
    }

    /// Rótulo em português para seleção na interface.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Paulista => strings::ALQUEIRE_PAULISTA,
            Self::Mineiro => strings::ALQUEIRE_MINEIRO,
        }
    }
}

/// Estado salvo de uma camada de sobreposição online.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OverlayLayerState {
    pub source_id: String,
    pub visible: bool,
    pub opacity: f32,
}

/// Estado salvo de uma camada raster ou `DEM` local (`GeoTIFF` / `COG`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PersistedRasterLayer {
    pub path: PathBuf,
    pub name: String,
    pub visible: bool,
    pub opacity: f32,
    pub is_dem: bool,
    pub style: RasterRenderStyle,
}

/// Estado salvo de uma assinatura `KML <NetworkLink>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedNetworkLink {
    pub id: String,
    pub name: String,
    pub href: String,
    pub refresh_interval_secs: u64,
}

/// Configurações do aplicativo salvas automaticamente entre sessões.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[allow(clippy::struct_excessive_bools)]
pub struct AppSettings {
    pub theme_mode: ThemeMode,
    pub accent: Accent,
    pub coord_format: CoordFormat,
    pub alqueire: AlqueireKind,
    pub show_sidebar: bool,
    pub show_statusbar: bool,
    pub active_basemap_id: Option<String>,
    pub active_overlays: Vec<OverlayLayerState>,
    pub max_cache_gb: f32,
    pub manual_offline: bool,
    pub show_graticule: bool,
    #[serde(default)]
    pub local_rasters: Vec<PersistedRasterLayer>,
    #[serde(default)]
    pub wfs_layers: Vec<rm_tiles::WfsLayerConfig>,
    #[serde(default)]
    pub network_links: Vec<PersistedNetworkLink>,
    #[serde(default)]
    pub network: rm_tiles::NetworkConfig,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme_mode: ThemeMode::Dark,
            accent: Accent::Blue,
            coord_format: CoordFormat::DecimalDegrees,
            alqueire: AlqueireKind::Paulista,
            show_sidebar: true,
            show_statusbar: true,
            active_basemap_id: Some("esri-world-imagery".to_owned()),
            active_overlays: Vec::new(),
            max_cache_gb: 5.0,
            manual_offline: false,
            show_graticule: false,
            local_rasters: Vec::new(),
            wfs_layers: Vec::new(),
            network_links: Vec::new(),
            network: rm_tiles::NetworkConfig::default(),
        }
    }
}

impl AppSettings {
    /// Converte o limite configurado em GB para bytes.
    #[must_use]
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub fn max_cache_bytes(&self) -> u64 {
        let gb = f64::from(self.max_cache_gb.clamp(0.1, 100.0));
        (gb * 1024.0 * 1024.0 * 1024.0) as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_seguem_especificacao() {
        let cfg = AppSettings::default();
        assert_eq!(cfg.theme_mode, ThemeMode::Dark);
        assert_eq!(cfg.accent, Accent::Blue);
        assert_eq!(cfg.coord_format, CoordFormat::DecimalDegrees);
        assert_eq!(cfg.alqueire, AlqueireKind::Paulista);
        assert!((cfg.alqueire.hectares() - 2.42).abs() < f64::EPSILON);
        assert!((cfg.alqueire.sq_meters() - 24_200.0).abs() < f64::EPSILON);
        assert!(cfg.show_sidebar);
        assert!(cfg.show_statusbar);
    }

    #[test]
    fn alqueire_mineiro_equivale_a_484_ha() {
        assert!((AlqueireKind::Mineiro.hectares() - 4.84).abs() < f64::EPSILON);
        assert!((AlqueireKind::Mineiro.sq_meters() - 48_400.0).abs() < f64::EPSILON);
    }
}
