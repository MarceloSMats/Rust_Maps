//! Catálogo e suporte ao serviço público **Esri World Imagery Wayback** (imagens históricas).

use crate::source::{SourceCategory, TileScheme, TileSource};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Endpoint oficial do catálogo de releases históricas do Wayback.
pub const WAYBACK_CONFIG_URL: &str =
    "https://s3-us-west-2.amazonaws.com/config.maptiles.arcgis.com/waybackconfig.json";

/// Base do endpoint `tilemap` para descobrir apenas datas com alteração local.
pub const WAYBACK_TILEMAP_BASE: &str =
    "https://wayback.maptiles.arcgis.com/arcgis/rest/services/World_Imagery/MapServer/tilemap";

/// Chave de armazenamento do catálogo no cache local `SQLite`.
pub const WAYBACK_KV_CACHE_KEY: &str = "esri_wayback_config_v1";

/// Uma captura/publicação histórica do mosaico `Esri World Imagery Wayback`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaybackRelease {
    pub release_num: u32,
    pub date_iso: String,
    pub date_br: String,
    pub title: String,
    pub tile_url_template: String,
    pub metadata_layer_url: Option<String>,
}

impl WaybackRelease {
    /// Identificador único usado no cache offline `SQLite` e no `TileRenderer`.
    #[must_use]
    pub fn source_id(&self) -> String {
        format!("esri-wayback-{}", self.release_num)
    }

    /// Converte esta release em uma `TileSource` compatível com `TileManager` e cache LRU.
    #[must_use]
    pub fn to_tile_source(&self) -> TileSource {
        TileSource {
            id: self.source_id(),
            name: format!("Esri Wayback ({})", self.date_br),
            category: SourceCategory::Basemap,
            url_template: self.tile_url_template.clone(),
            subdomains: Vec::new(),
            scheme: TileScheme::Xyz,
            min_zoom: 0,
            max_zoom: 19,
            attribution: format!(
                "© Esri Wayback ({}), Maxar, Earthstar Geographics",
                self.date_br
            ),
            built_in: true,
        }
    }
}

/// Faz o parsing do `waybackconfig.json` público (mapa indexado por número de release ou lista).
pub fn parse_wayback_config(json: &str) -> Result<Vec<WaybackRelease>, String> {
    let val: Value =
        serde_json::from_str(json).map_err(|e| format!("JSON Wayback inválido: {e}"))?;

    let mut releases = Vec::new();
    match val {
        Value::Object(map) => {
            for (key, item) in map {
                if let Some(rel) = parse_release_entry(Some(&key), &item) {
                    releases.push(rel);
                }
            }
        }
        Value::Array(arr) => {
            for item in arr {
                if let Some(rel) = parse_release_entry(None, &item) {
                    releases.push(rel);
                }
            }
        }
        _ => return Err("Formato inesperado em waybackconfig.json".to_owned()),
    }

    releases.sort_by(|a, b| {
        a.date_iso
            .cmp(&b.date_iso)
            .then_with(|| a.release_num.cmp(&b.release_num))
    });
    Ok(releases)
}

fn parse_release_entry(key_hint: Option<&str>, item: &Value) -> Option<WaybackRelease> {
    let release_num = key_hint
        .and_then(|k| k.parse::<u32>().ok())
        .or_else(|| {
            item.get("releaseNum")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
        })
        .or_else(|| {
            item.get("itemURL")
                .and_then(Value::as_str)
                .and_then(extract_release_from_url)
        })?;

    let title = item
        .get("itemTitle")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();

    let (date_iso, date_br) = extract_date_from_title(&title)
        .unwrap_or_else(|| (format!("0000-{release_num:06}"), format!("#{release_num}")));

    let raw_url = item
        .get("itemURL")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let tile_url_template = normalize_wayback_tile_url(raw_url, release_num);
    let metadata_layer_url = item
        .get("metadataLayerUrl")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let resolved_title = if title.is_empty() {
        format!("World Imagery (Wayback {date_br})")
    } else {
        title
    };

    Some(WaybackRelease {
        release_num,
        date_iso,
        date_br,
        title: resolved_title,
        tile_url_template,
        metadata_layer_url,
    })
}

fn normalize_wayback_tile_url(raw: &str, release_num: u32) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return format!(
            "https://wayback.maptiles.arcgis.com/arcgis/rest/services/World_Imagery/WMTS/1.0.0/default028mm/MapServer/tile/{release_num}/{{z}}/{{y}}/{{x}}"
        );
    }
    let secure = if trimmed.len() >= 7 && trimmed[..7].eq_ignore_ascii_case("http://") {
        format!("https://{}", &trimmed[7..])
    } else {
        trimmed.to_owned()
    };
    secure
        .replace("{level}", "{z}")
        .replace("{row}", "{y}")
        .replace("{col}", "{x}")
}

fn extract_release_from_url(url: &str) -> Option<u32> {
    url.split('/').find_map(|seg| seg.parse::<u32>().ok())
}

fn extract_date_from_title(title: &str) -> Option<(String, String)> {
    // Formato oficial Esri: "World Imagery (Wayback YYYY-MM-DD)"
    for token in title.split(|c: char| !c.is_ascii_digit() && c != '-') {
        if token.len() == 10 {
            let bytes = token.as_bytes();
            if bytes[4] == b'-'
                && bytes[7] == b'-'
                && bytes[0..4].iter().all(u8::is_ascii_digit)
                && bytes[5..7].iter().all(u8::is_ascii_digit)
                && bytes[8..10].iter().all(u8::is_ascii_digit)
            {
                let iso = token.to_owned();
                let br = format!("{}/{}/{}", &token[8..10], &token[5..7], &token[0..4]);
                return Some((iso, br));
            }
        }
    }
    None
}

/// Analisa resposta JSON de `tilemap/{release}/{z}/{y}/{x}`: retorna `(tile_presente, release_anterior)`.
#[must_use]
pub fn parse_tilemap_response(json: &str) -> (bool, Option<u32>) {
    let Ok(val) = serde_json::from_str::<Value>(json) else {
        return (false, None);
    };
    let present = val
        .get("data")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(Value::as_i64)
        .is_some_and(|v| v != 0);

    let prev = val
        .get("select")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok());

    (present, prev)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parseia_wayback_config_e_normaliza_url() {
        let json = r#"{
          "17632": {
            "itemID": "abc",
            "itemTitle": "World Imagery (Wayback 2023-12-07)",
            "itemURL": "https://wayback.maptiles.arcgis.com/arcgis/rest/services/World_Imagery/WMTS/1.0.0/default028mm/MapServer/tile/17632/{level}/{row}/{col}",
            "metadataLayerUrl": "https://metadata.maptiles.arcgis.com/arcgis/rest/services/World_Imagery_Metadata_2023_r05/MapServer/0"
          },
          "10": {
            "itemID": "xyz",
            "itemTitle": "World Imagery (Wayback 2014-02-20)",
            "itemURL": "https://wayback.maptiles.arcgis.com/arcgis/rest/services/World_Imagery/WMTS/1.0.0/default028mm/MapServer/tile/10/{level}/{row}/{col}"
          }
        }"#;

        let list = parse_wayback_config(json).expect("parse wayback");
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].release_num, 10);
        assert_eq!(list[0].date_br, "20/02/2014");
        assert_eq!(list[1].release_num, 17632);
        assert_eq!(list[1].date_br, "07/12/2023");
        assert!(list[1].tile_url_template.contains("{z}/{y}/{x}"));
        assert!(list[1].metadata_layer_url.is_some());
    }

    #[test]
    fn parseia_tilemap_com_select_e_ausencia() {
        let (present, prev) = parse_tilemap_response(r#"{"data":[1],"select":[15201]}"#);
        assert!(present);
        assert_eq!(prev, Some(15201));

        let (present_empty, prev_empty) = parse_tilemap_response(r#"{"data":[0]}"#);
        assert!(!present_empty);
        assert_eq!(prev_empty, None);
    }

    #[test]
    fn normaliza_http_legado_para_https() {
        let lower = normalize_wayback_tile_url(
            "http://wayback.maptiles.arcgis.com/arcgis/rest/services/World_Imagery/WMTS/1.0.0/default028mm/MapServer/tile/10/{level}/{row}/{col}",
            10,
        );
        assert!(lower.starts_with("https://"));
        assert!(lower.ends_with("/10/{z}/{y}/{x}"));

        let upper = normalize_wayback_tile_url(
            "HTTP://wayback.maptiles.arcgis.com/tile/10/{level}/{row}/{col}",
            10,
        );
        assert_eq!(
            upper,
            "https://wayback.maptiles.arcgis.com/tile/10/{z}/{y}/{x}"
        );

        let already_https = normalize_wayback_tile_url(
            "https://wayback.maptiles.arcgis.com/tile/10/{level}/{row}/{col}",
            10,
        );
        assert_eq!(
            already_https,
            "https://wayback.maptiles.arcgis.com/tile/10/{z}/{y}/{x}"
        );
    }
}
