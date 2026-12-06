//! Fontes de tiles XYZ/TMS e catálogo JSON editável de mapas base.

use rm_crs::{MAX_TILE_ZOOM, TileCoord};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use thiserror::Error;

const EMBEDDED_BASEMAPS_JSON: &str = include_str!("../../../assets/basemaps.json");

/// Convenção de numeração do eixo Y dos tiles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TileScheme {
    /// Origem no canto noroeste (padrão OSM/Esri/Google).
    #[default]
    Xyz,
    /// Origem no canto sudoeste (`y` invertido).
    Tms,
}

/// Categoria da fonte de tiles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SourceCategory {
    #[default]
    Basemap,
    Overlay,
}

/// Definição de uma fonte de tiles online.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TileSource {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub category: SourceCategory,
    pub url_template: String,
    #[serde(default)]
    pub subdomains: Vec<String>,
    #[serde(default)]
    pub scheme: TileScheme,
    #[serde(default)]
    pub min_zoom: u8,
    #[serde(default = "default_max_zoom")]
    pub max_zoom: u8,
    pub attribution: String,
    #[serde(default)]
    pub built_in: bool,
}

const fn default_max_zoom() -> u8 {
    19
}

/// Erros de validação de uma fonte de tiles personalizada.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum SourceValidationError {
    #[error("Informe o nome da fonte.")]
    EmptyName,
    #[error("Informe o texto de atribuição (créditos) da fonte.")]
    EmptyAttribution,
    #[error("A URL deve começar com https:// ou http://.")]
    InvalidScheme,
    #[error("A URL deve conter os marcadores {{z}}, {{x}} e {{y}} (ou {{-y}}).")]
    MissingPlaceholders,
    #[error(
        "Faixa de zoom inválida (mínimo deve ser menor ou igual ao máximo, até {MAX_TILE_ZOOM})."
    )]
    InvalidZoomRange,
}

impl TileSource {
    /// Gera a URL final para o tile `coord`.
    #[must_use]
    pub fn format_url(&self, coord: TileCoord) -> String {
        let y_val = match self.scheme {
            TileScheme::Xyz => coord.y,
            TileScheme::Tms => coord.tms_y(),
        };
        let tms_y = coord.tms_y();

        let mut url = self
            .url_template
            .replace("{z}", &coord.z.to_string())
            .replace("{x}", &coord.x.to_string())
            .replace("{y}", &y_val.to_string())
            .replace("{-y}", &tms_y.to_string());

        if url.contains("{bbox_3857}") {
            const EARTH_HALF_M: f64 = 20_037_508.342_789_244;
            let (left_u, top_v, right_u, bottom_v) = coord.unit_bounds();
            let left_m = (left_u * 2.0 - 1.0) * EARTH_HALF_M;
            let right_m = (right_u * 2.0 - 1.0) * EARTH_HALF_M;
            let top_m = (1.0 - top_v * 2.0) * EARTH_HALF_M;
            let bottom_m = (1.0 - bottom_v * 2.0) * EARTH_HALF_M;
            url = url.replace(
                "{bbox_3857}",
                &format!("{left_m:.6},{bottom_m:.6},{right_m:.6},{top_m:.6}"),
            );
        }

        if url.contains("{bbox_4326}") {
            let (left_u, top_v, right_u, bottom_v) = coord.unit_bounds();
            let sw = rm_crs::mercator::unit_to_lonlat(left_u, bottom_v);
            let ne = rm_crs::mercator::unit_to_lonlat(right_u, top_v);
            url = url.replace(
                "{bbox_4326}",
                &format!("{:.6},{:.6},{:.6},{:.6}", sw.lon, sw.lat, ne.lon, ne.lat),
            );
        }

        if !self.subdomains.is_empty() && url.contains("{s}") {
            let idx = ((coord.x as usize) + (coord.y as usize)) % self.subdomains.len();
            url = url.replace("{s}", &self.subdomains[idx]);
        }
        url
    }

    /// Valida campos obrigatórios e placeholders da URL.
    pub fn validate(&self) -> Result<(), SourceValidationError> {
        if self.name.trim().is_empty() {
            return Err(SourceValidationError::EmptyName);
        }
        if self.attribution.trim().is_empty() {
            return Err(SourceValidationError::EmptyAttribution);
        }
        let url = self.url_template.trim();
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return Err(SourceValidationError::InvalidScheme);
        }
        let has_y = url.contains("{y}") || url.contains("{-y}");
        let has_xyz = url.contains("{z}") && url.contains("{x}") && has_y;
        let has_bbox = url.contains("{bbox_3857}") || url.contains("{bbox_4326}");
        if !(has_xyz || has_bbox) {
            return Err(SourceValidationError::MissingPlaceholders);
        }
        if self.min_zoom > self.max_zoom || self.max_zoom > MAX_TILE_ZOOM {
            return Err(SourceValidationError::InvalidZoomRange);
        }
        Ok(())
    }
}

/// Catálogo de mapas base e sobreposições, sincronizado com `basemaps.json`.
#[derive(Debug, Clone)]
pub struct BasemapCatalog {
    sources: Vec<TileSource>,
    storage_path: Option<PathBuf>,
}

impl BasemapCatalog {
    /// Carrega os presets embutidos sem persistir em disco (ideal para testes e `--self-test`).
    #[must_use]
    pub fn embedded_only() -> Self {
        Self {
            sources: embedded_defaults(),
            storage_path: None,
        }
    }

    /// Carrega o catálogo do caminho informado; se não existir, grava os presets padrão.
    #[must_use]
    pub fn load_or_create(path: PathBuf) -> Self {
        let defaults = embedded_defaults();
        let sources = if path.exists() {
            match fs::read_to_string(&path)
                .ok()
                .and_then(|txt| serde_json::from_str::<Vec<TileSource>>(&txt).ok())
            {
                Some(mut loaded) if !loaded.is_empty() => {
                    // Garante que novos presets embutidos adicionados em atualizações apareçam.
                    for preset in defaults {
                        if !loaded.iter().any(|s| s.id == preset.id) {
                            loaded.push(preset);
                        }
                    }
                    loaded
                }
                _ => defaults,
            }
        } else {
            let catalog = Self {
                sources: defaults.clone(),
                storage_path: Some(path.clone()),
            };
            let _ = catalog.save();
            defaults
        };

        Self {
            sources,
            storage_path: Some(path),
        }
    }

    /// Lista todas as fontes do catálogo.
    #[must_use]
    pub fn all(&self) -> &[TileSource] {
        &self.sources
    }

    /// Retorna apenas os mapas base.
    pub fn basemaps(&self) -> impl Iterator<Item = &TileSource> {
        self.sources
            .iter()
            .filter(|s| s.category == SourceCategory::Basemap)
    }

    /// Retorna apenas as sobreposições online.
    pub fn overlays(&self) -> impl Iterator<Item = &TileSource> {
        self.sources
            .iter()
            .filter(|s| s.category == SourceCategory::Overlay)
    }

    /// Busca uma fonte pelo seu `id`.
    #[must_use]
    pub fn by_id(&self, id: &str) -> Option<&TileSource> {
        self.sources.iter().find(|s| s.id == id)
    }

    /// Valida e adiciona uma nova fonte personalizada, salvando no JSON do usuário.
    pub fn add_custom(&mut self, mut source: TileSource) -> Result<String, SourceValidationError> {
        trim_in_place(&mut source.name);
        trim_in_place(&mut source.url_template);
        trim_in_place(&mut source.attribution);
        source.built_in = false;
        source.validate()?;

        let base_slug = slugify(&source.name);
        let mut candidate = base_slug.clone();
        let mut suffix = 2u32;
        while self.sources.iter().any(|s| s.id == candidate) {
            candidate = format!("{base_slug}-{suffix}");
            suffix += 1;
        }
        source.id.clone_from(&candidate);
        self.sources.push(source);
        let _ = self.save();
        Ok(candidate)
    }

    /// Remove uma fonte personalizada (fontes embutidas não são removidas).
    pub fn remove_custom(&mut self, id: &str) -> bool {
        let Some(pos) = self.sources.iter().position(|s| s.id == id && !s.built_in) else {
            return false;
        };
        self.sources.remove(pos);
        let _ = self.save();
        true
    }

    /// Salva o catálogo atual em disco, se houver caminho configurado.
    pub fn save(&self) -> Result<(), std::io::Error> {
        let Some(path) = &self.storage_path else {
            return Ok(());
        };
        save_json_to_path(path, &self.sources)
    }
}

fn save_json_to_path(path: &Path, sources: &[TileSource]) -> Result<(), std::io::Error> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(sources).map_err(std::io::Error::other)?;
    fs::write(path, json)
}

fn trim_in_place(value: &mut String) {
    let trimmed = std::mem::take(value);
    trimmed.trim().clone_into(value);
}

fn embedded_defaults() -> Vec<TileSource> {
    serde_json::from_str(EMBEDDED_BASEMAPS_JSON).unwrap_or_default()
}

fn slugify(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_dash = false;
    for ch in input.chars().flat_map(char::to_lowercase) {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_owned();
    if trimmed.is_empty() {
        "custom-source".to_owned()
    } else {
        format!("custom-{trimmed}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogo_embutido_carrega_cinco_presets_validos() {
        let catalog = BasemapCatalog::embedded_only();
        assert_eq!(catalog.all().len(), 5);
        for src in catalog.all() {
            assert!(src.validate().is_ok(), "preset inválido: {}", src.id);
        }
        assert!(catalog.by_id("esri-world-imagery").is_some());
        assert!(catalog.by_id("osm-standard").is_some());
    }

    #[test]
    fn format_url_xyz_tms_e_subdominios() {
        let catalog = BasemapCatalog::embedded_only();
        let esri = catalog.by_id("esri-world-imagery").expect("esri");
        assert_eq!(
            esri.format_url(TileCoord::new(4, 5, 9)),
            "https://services.arcgisonline.com/ArcGIS/rest/services/World_Imagery/MapServer/tile/4/9/5"
        );

        let tms = TileSource {
            id: "tms".to_owned(),
            name: "TMS".to_owned(),
            category: SourceCategory::Overlay,
            url_template: "https://{s}.exemplo.com/{z}/{x}/{y}.png".to_owned(),
            subdomains: vec!["a".to_owned(), "b".to_owned()],
            scheme: TileScheme::Tms,
            min_zoom: 0,
            max_zoom: 18,
            attribution: "© Teste".to_owned(),
            built_in: false,
        };
        assert_eq!(
            tms.format_url(TileCoord::new(2, 1, 0)),
            "https://b.exemplo.com/2/1/3.png"
        );
    }

    #[test]
    fn validacao_rejeita_campos_invalidos() {
        let mut src = TileSource {
            id: String::new(),
            name: String::new(),
            category: SourceCategory::Basemap,
            url_template: "ftp://x/{z}/{x}/{y}".to_owned(),
            subdomains: vec![],
            scheme: TileScheme::Xyz,
            min_zoom: 0,
            max_zoom: 19,
            attribution: String::new(),
            built_in: false,
        };
        assert_eq!(src.validate(), Err(SourceValidationError::EmptyName));
        src.name = "Teste".to_owned();
        assert_eq!(src.validate(), Err(SourceValidationError::EmptyAttribution));
        src.attribution = "© Teste".to_owned();
        assert_eq!(src.validate(), Err(SourceValidationError::InvalidScheme));
        src.url_template = "https://exemplo.com/{z}/{x}".to_owned();
        assert_eq!(
            src.validate(),
            Err(SourceValidationError::MissingPlaceholders)
        );
        src.url_template = "https://exemplo.com/{z}/{x}/{y}.png".to_owned();
        src.min_zoom = 10;
        src.max_zoom = 5;
        assert_eq!(src.validate(), Err(SourceValidationError::InvalidZoomRange));
    }

    #[test]
    fn format_url_e_validacao_wms_bbox() {
        let wms = TileSource {
            id: "wms-teste".to_owned(),
            name: "WMS Teste".to_owned(),
            category: SourceCategory::Overlay,
            url_template: "https://sig.exemplo.org/wms?SERVICE=WMS&REQUEST=GetMap&LAYERS=rios&SRS=EPSG:3857&BBOX={bbox_3857}&WIDTH=256&HEIGHT=256&FORMAT=image/png".to_owned(),
            subdomains: vec![],
            scheme: TileScheme::Xyz,
            min_zoom: 0,
            max_zoom: 19,
            attribution: "© IBGE".to_owned(),
            built_in: false,
        };
        assert!(wms.validate().is_ok());
        let formatted = wms.format_url(TileCoord::new(0, 0, 0));
        assert!(formatted.contains("BBOX=-20037508."));
        assert!(!formatted.contains("{bbox_3857}"));

        let mut wgs = wms.clone();
        wgs.url_template = "https://sig.exemplo.org/wms?BBOX={bbox_4326}".to_owned();
        assert!(wgs.validate().is_ok());
        let formatted_4326 = wgs.format_url(TileCoord::new(1, 0, 0));
        assert!(formatted_4326.contains("BBOX=-180.000000,0.000000,0.000000,"));
    }
}
