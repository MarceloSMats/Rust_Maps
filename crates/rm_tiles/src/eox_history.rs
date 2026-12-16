//! Catálogo histórico de mosaicos anuais **EOX Sentinel-2 Cloudless** (`tiles.maps.eox.at`).

use crate::ogc::parse_wmts_capabilities;
use crate::source::{SourceCategory, TileScheme, TileSource};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Endpoint oficial do documento `WMTSCapabilities` da família `EOX Sentinel-2 Cloudless`.
pub const EOX_WMTS_CAPABILITIES_URL: &str =
    "https://tiles.maps.eox.at/wmts/1.0.0/WMTSCapabilities.xml";

/// Chave de armazenamento do catálogo histórico EOX no cache local `SQLite`.
pub const EOX_HISTORY_KV_CACHE_KEY: &str = "eox_s2_history_v1";

/// Uma edição anual do mosaico global `EOX Sentinel-2 Cloudless`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EoxSentinelRelease {
    pub layer_id: String,
    pub label: String,
    pub sort_year: u16,
    pub url_template: String,
}

impl EoxSentinelRelease {
    /// Identificador único usado no cache offline `SQLite` e no `TileRenderer`.
    #[must_use]
    pub fn source_id(&self) -> String {
        format!("eox-s2-{}", self.sort_year)
    }

    /// Converte esta edição anual em um [`TileSource`] compatível com `TileManager` e cache LRU.
    #[must_use]
    pub fn to_tile_source(&self) -> TileSource {
        TileSource {
            id: self.source_id(),
            name: format!("EOX Sentinel-2 Cloudless ({})", self.label),
            category: SourceCategory::Basemap,
            url_template: self.url_template.clone(),
            subdomains: Vec::new(),
            scheme: TileScheme::Xyz,
            min_zoom: 0,
            max_zoom: 15,
            attribution: format!(
                "© EOX IT Services GmbH — Sentinel-2 Cloudless ({}), Copernicus (CC BY-NC-SA 4.0)",
                self.label
            ),
            built_in: true,
        }
    }
}

/// Constrói a URL padrão de tiles `GoogleMapsCompatible` (Web Mercator) para uma camada EOX.
fn eox_tile_url(layer_id: &str) -> String {
    format!(
        "https://tiles.maps.eox.at/wmts/1.0.0/{layer_id}/default/GoogleMapsCompatible/{{z}}/{{y}}/{{x}}.jpg"
    )
}

fn release_from_layer_id(layer_id: &str) -> Option<EoxSentinelRelease> {
    let trimmed = layer_id.trim();
    if trimmed == "s2cloudless_3857" {
        return Some(EoxSentinelRelease {
            layer_id: trimmed.to_owned(),
            label: "2016–2017".to_owned(),
            sort_year: 2016,
            url_template: eox_tile_url(trimmed),
        });
    }

    let rest = trimmed.strip_prefix("s2cloudless-")?;
    let year_str = rest.strip_suffix("_3857")?;
    if year_str.len() != 4 || !year_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let sort_year = year_str.parse::<u16>().ok()?;
    if !(2016..=2100).contains(&sort_year) {
        return None;
    }
    Some(EoxSentinelRelease {
        layer_id: trimmed.to_owned(),
        label: year_str.to_owned(),
        sort_year,
        url_template: eox_tile_url(trimmed),
    })
}

/// Retorna a lista embutida determinística dos mosaicos anuais `EOX Sentinel-2 Cloudless` (2016–2025).
#[must_use]
pub fn embedded_eox_sentinel_releases() -> Vec<EoxSentinelRelease> {
    let mut out = Vec::with_capacity(9);
    if let Some(first) = release_from_layer_id("s2cloudless_3857") {
        out.push(first);
    }
    for year in 2018u16..=2025 {
        let layer_id = format!("s2cloudless-{year}_3857");
        if let Some(rel) = release_from_layer_id(&layer_id) {
            out.push(rel);
        }
    }
    out
}

/// Extrai as edições anuais `s2cloudless_3857` e `s2cloudless-YYYY_3857` de um `WMTSCapabilities.xml`.
pub fn parse_eox_wmts_capabilities(xml: &str) -> Result<Vec<EoxSentinelRelease>, String> {
    let caps = parse_wmts_capabilities(xml)?;
    let mut by_year = BTreeMap::new();
    for layer in caps.layers {
        if let Some(rel) = release_from_layer_id(&layer.identifier) {
            by_year.insert(rel.sort_year, rel);
        }
    }
    Ok(by_year.into_values().collect())
}

/// Mescla edições de base com descobertas dinâmicas sem duplicar anos, mantendo ordenação cronológica.
#[must_use]
pub fn merge_eox_releases(
    base: Vec<EoxSentinelRelease>,
    discovered: Vec<EoxSentinelRelease>,
) -> Vec<EoxSentinelRelease> {
    let mut by_year = BTreeMap::new();
    for rel in base {
        by_year.insert(rel.sort_year, rel);
    }
    for rel in discovered {
        by_year.insert(rel.sort_year, rel);
    }
    by_year.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lista_embutida_eox_ordenada_e_fontes_validas() {
        let releases = embedded_eox_sentinel_releases();
        assert_eq!(releases.len(), 9);
        assert_eq!(releases[0].sort_year, 2016);
        assert_eq!(releases[0].label, "2016–2017");
        assert_eq!(releases[0].layer_id, "s2cloudless_3857");
        assert_eq!(releases[8].sort_year, 2025);
        assert_eq!(releases[8].label, "2025");
        assert_eq!(releases[8].layer_id, "s2cloudless-2025_3857");

        for (prev, next) in releases.iter().zip(releases.iter().skip(1)) {
            assert!(prev.sort_year < next.sort_year);
        }

        for rel in &releases {
            let src = rel.to_tile_source();
            assert!(src.validate().is_ok(), "fonte inválida: {}", rel.layer_id);
            assert_eq!(src.id, format!("eox-s2-{}", rel.sort_year));
            assert_eq!(src.max_zoom, 15);
            assert_eq!(src.scheme, TileScheme::Xyz);
            assert!(src.url_template.ends_with("/{z}/{y}/{x}.jpg"));
            assert!(src.attribution.contains("EOX"));
            assert!(src.attribution.contains("CC BY-NC-SA 4.0"));
        }
    }

    #[test]
    fn parseia_e_mescla_wmts_capabilities_com_ano_futuro() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<Capabilities xmlns="http://www.opengis.net/wmts/1.0" xmlns:ows="http://www.opengis.net/ows/1.1" version="1.0.0">
  <ows:ServiceIdentification>
    <ows:Title>EOX::Maps</ows:Title>
  </ows:ServiceIdentification>
  <Contents>
    <Layer>
      <ows:Title>Sentinel-2 cloudless</ows:Title>
      <ows:Identifier>s2cloudless</ows:Identifier>
      <TileMatrixSetLink><TileMatrixSet>WGS84</TileMatrixSet></TileMatrixSetLink>
    </Layer>
    <Layer>
      <ows:Title>Sentinel-2 cloudless 2016-2017 (3857)</ows:Title>
      <ows:Identifier>s2cloudless_3857</ows:Identifier>
      <TileMatrixSetLink><TileMatrixSet>GoogleMapsCompatible</TileMatrixSet></TileMatrixSetLink>
    </Layer>
    <Layer>
      <ows:Title>Sentinel-2 cloudless 2021 (3857)</ows:Title>
      <ows:Identifier>s2cloudless-2021_3857</ows:Identifier>
      <TileMatrixSetLink><TileMatrixSet>GoogleMapsCompatible</TileMatrixSet></TileMatrixSetLink>
    </Layer>
    <Layer>
      <ows:Title>Sentinel-2 cloudless 2026 (3857)</ows:Title>
      <ows:Identifier>s2cloudless-2026_3857</ows:Identifier>
      <TileMatrixSetLink><TileMatrixSet>GoogleMapsCompatible</TileMatrixSet></TileMatrixSetLink>
    </Layer>
    <Layer>
      <ows:Title>Terrain Light</ows:Title>
      <ows:Identifier>terrain-light_3857</ows:Identifier>
    </Layer>
    <Layer>
      <ows:Title>Overlay</ows:Title>
      <ows:Identifier>overlay_3857</ows:Identifier>
    </Layer>
  </Contents>
</Capabilities>"#;

        let discovered = parse_eox_wmts_capabilities(xml).expect("parse wmts eox");
        assert_eq!(discovered.len(), 3);
        assert_eq!(discovered[0].layer_id, "s2cloudless_3857");
        assert_eq!(discovered[1].layer_id, "s2cloudless-2021_3857");
        assert_eq!(discovered[2].layer_id, "s2cloudless-2026_3857");

        let merged = merge_eox_releases(embedded_eox_sentinel_releases(), discovered);
        assert_eq!(merged.len(), 10);
        assert_eq!(merged[0].sort_year, 2016);
        assert_eq!(merged[9].sort_year, 2026);
        assert_eq!(merged[9].label, "2026");
        assert_eq!(merged[9].layer_id, "s2cloudless-2026_3857");
    }
}
