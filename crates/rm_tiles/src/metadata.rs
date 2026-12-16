//! Consulta e cache de metadados da imagem de satélite (`SRC_DATE2`, provedor, resolução).

use crate::source::TileSource;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Endpoint público de metadados do `Esri World Imagery` atual.
pub const ESRI_WORLD_IMAGERY_METADATA_URL: &str =
    "https://services.arcgisonline.com/ArcGIS/rest/services/World_Imagery/MapServer/0";

/// Metadados resumidos da imagem sob o cursor/centro em determinado nível de zoom.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImageryMetadata {
    pub source_id: String,
    pub capture_date_br: Option<String>,
    pub provider: Option<String>,
    pub resolution_m: Option<f64>,
    pub is_composite: bool,
    pub summary_note: Option<String>,
}

/// Retorna metadados estáticos conhecidos para fontes compostas anuais (ex.: `EOX Sentinel-2`).
#[must_use]
pub fn static_metadata_for_source(source: &TileSource) -> Option<ImageryMetadata> {
    if source.id == "eox-sentinel2"
        || source.id.starts_with("eox-s2-")
        || source.url_template.contains("s2cloudless-")
        || source.url_template.contains("s2cloudless_3857")
    {
        let year = extract_s2_year(&source.url_template)
            .or_else(|| {
                (source.url_template.contains("s2cloudless_3857") || source.id == "eox-s2-2016")
                    .then(|| "2016–2017".to_owned())
            })
            .or_else(|| {
                source
                    .id
                    .strip_prefix("eox-s2-")
                    .filter(|s| s.len() == 4 && s.chars().all(|c| c.is_ascii_digit()))
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| "2021".to_owned());
        return Some(ImageryMetadata {
            source_id: source.id.clone(),
            capture_date_br: Some(year),
            provider: Some("EOX Sentinel-2 Cloudless".to_owned()),
            resolution_m: Some(10.0),
            is_composite: true,
            summary_note: Some("Mosaico anual composto".to_owned()),
        });
    }
    None
}

fn extract_s2_year(url: &str) -> Option<String> {
    let idx = url.find("s2cloudless-")?;
    let after = &url[idx + "s2cloudless-".len()..];
    let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
    (digits.len() == 4).then_some(digits)
}

/// Monta URL REST `ArcGIS` `/query` (`inSR=4326`, `returnGeometry=false`, `f=json`).
#[must_use]
pub fn build_esri_metadata_query_url(base_url: &str, lon: f64, lat: f64) -> String {
    let trimmed = base_url.trim_end_matches('/');
    let query_endpoint = if trimmed.ends_with("/MapServer") {
        format!("{trimmed}/0/query")
    } else if trimmed.ends_with("/query") {
        trimmed.to_owned()
    } else {
        format!("{trimmed}/query")
    };

    format!(
        "{query_endpoint}?geometry={lon:.6}%2C{lat:.6}&geometryType=esriGeometryPoint&inSR=4326&spatialRel=esriSpatialRelIntersects&outFields=SRC_DATE2%2CSRC_DESC%2CNICE_DESC%2CSRC_RES%2CMinMapLevel%2CMaxMapLevel&returnGeometry=false&f=json"
    )
}

/// Gera chave espacial de cache para evitar consultas duplicadas em movimentos mínimos.
#[must_use]
#[allow(clippy::cast_possible_truncation)]
pub fn metadata_cache_key(source_id: &str, lon: f64, lat: f64, zoom: u8) -> String {
    let step = match zoom {
        0..=7 => 0.5,
        8..=12 => 0.05,
        13..=16 => 0.01,
        _ => 0.002,
    };
    let q_lon = (lon / step).round() as i64;
    let q_lat = (lat / step).round() as i64;
    format!("{source_id}:z{zoom}:{q_lon}:{q_lat}")
}

/// Interpreta a resposta JSON do endpoint `ArcGIS` filtrando por `MinMapLevel <= zoom <= MaxMapLevel`.
#[must_use]
pub fn parse_esri_metadata_response(
    source_id: &str,
    json: &str,
    zoom: u8,
) -> Option<ImageryMetadata> {
    let val: Value = serde_json::from_str(json).ok()?;
    let features = val.get("features")?.as_array()?;
    if features.is_empty() {
        return None;
    }

    let z = i64::from(zoom);
    let mut best_attrs: Option<&Value> = None;
    let mut best_score = i64::MAX;

    for feat in features {
        let Some(attrs) = feat.get("attributes") else {
            continue;
        };
        let min_lvl = attrs
            .get("MinMapLevel")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let max_lvl = attrs
            .get("MaxMapLevel")
            .and_then(Value::as_i64)
            .unwrap_or(23);

        let distance = if z < min_lvl {
            min_lvl - z + 100
        } else if z > max_lvl {
            z - max_lvl + 100
        } else {
            // Dentro da faixa: prefere a faixa mais específica (menor amplitude).
            (max_lvl - min_lvl).max(0)
        };

        if distance < best_score {
            best_score = distance;
            best_attrs = Some(attrs);
        }
    }

    let attrs = best_attrs?;
    let capture_date_br = attrs.get("SRC_DATE2").and_then(parse_esri_date_value);

    let nice_desc = attrs
        .get("NICE_DESC")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let src_desc = attrs
        .get("SRC_DESC")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let provider = nice_desc.or(src_desc).map(str::to_owned);
    let resolution_m = attrs.get("SRC_RES").and_then(Value::as_f64);

    if capture_date_br.is_none() && provider.is_none() {
        return None;
    }

    Some(ImageryMetadata {
        source_id: source_id.to_owned(),
        capture_date_br,
        provider,
        resolution_m,
        is_composite: false,
        summary_note: None,
    })
}

fn parse_esri_date_value(v: &Value) -> Option<String> {
    if let Some(num) = v.as_i64() {
        // Algumas camadas retornam YYYYMMDD (ex.: 20230814) em vez de epoch ms.
        if (19_000_101..=21_001_231).contains(&num) {
            let year = num / 10_000;
            let month = (num / 100) % 100;
            let day = num % 100;
            return Some(format!("{day:02}/{month:02}/{year:04}"));
        }
        return epoch_ms_to_date_br(num);
    }
    if let Some(s) = v.as_str() {
        let trimmed = s.trim();
        if let Ok(n) = trimmed.parse::<i64>() {
            return parse_esri_date_value(&Value::from(n));
        }
        if trimmed.len() >= 10 && trimmed.as_bytes()[4] == b'-' && trimmed.as_bytes()[7] == b'-' {
            return Some(format!(
                "{}/{}/{}",
                &trimmed[8..10],
                &trimmed[5..7],
                &trimmed[0..4]
            ));
        }
    }
    None
}

/// Converte timestamp UTC em milissegundos para `DD/MM/AAAA` sem depender de `chrono`.
#[must_use]
pub fn epoch_ms_to_date_br(ms: i64) -> Option<String> {
    let days = ms.div_euclid(86_400_000);
    let (year, month, day) = civil_from_days(days)?;
    Some(format!("{day:02}/{month:02}/{year:04}"))
}

// Algoritmo civil_from_days (Howard Hinnant), exato para calendário proléptico gregoriano.
fn civil_from_days(days_since_epoch: i64) -> Option<(i64, u32, u32)> {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    if m <= 2 {
        y += 1;
    }
    let month = u32::try_from(m).ok()?;
    let day = u32::try_from(d).ok()?;
    Some((y, month, day))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::{SourceCategory, TileScheme};

    #[test]
    fn converte_epoch_ms_para_data_br() {
        // 2023-08-14 00:00:00 UTC -> 1691971200000 ms
        assert_eq!(
            epoch_ms_to_date_br(1_691_971_200_000),
            Some("14/08/2023".to_owned())
        );
        // 2014-02-20 00:00:00 UTC -> 1392854400000 ms
        assert_eq!(
            epoch_ms_to_date_br(1_392_854_400_000),
            Some("20/02/2014".to_owned())
        );
    }

    #[test]
    fn filtra_min_max_map_level_na_resposta_esri() {
        let json = r#"{
          "features": [
            {
              "attributes": {
                "SRC_DATE2": 1577836800000,
                "NICE_DESC": "Landsat Global",
                "SRC_RES": 15.0,
                "MinMapLevel": 0,
                "MaxMapLevel": 11
              }
            },
            {
              "attributes": {
                "SRC_DATE2": 1691971200000,
                "NICE_DESC": "Maxar Vivid",
                "SRC_RES": 0.5,
                "MinMapLevel": 12,
                "MaxMapLevel": 19
              }
            }
          ]
        }"#;

        let high = parse_esri_metadata_response("esri-world-imagery", json, 16).unwrap();
        assert_eq!(high.capture_date_br.as_deref(), Some("14/08/2023"));
        assert_eq!(high.provider.as_deref(), Some("Maxar Vivid"));
        assert_eq!(high.resolution_m, Some(0.5));

        let low = parse_esri_metadata_response("esri-world-imagery", json, 7).unwrap();
        assert_eq!(low.capture_date_br.as_deref(), Some("01/01/2020"));
        assert_eq!(low.provider.as_deref(), Some("Landsat Global"));
    }

    #[test]
    fn retorna_metadado_composto_para_eox_sentinel2() {
        let src = TileSource {
            id: "eox-sentinel2".to_owned(),
            name: "EOX Sentinel-2 Cloudless".to_owned(),
            category: SourceCategory::Basemap,
            url_template: "https://tiles.maps.eox.at/wmts/1.0.0/s2cloudless-2021_3857/default/GoogleMapsCompatible/{z}/{y}/{x}.jpg".to_owned(),
            subdomains: vec![],
            scheme: TileScheme::Xyz,
            min_zoom: 0,
            max_zoom: 15,
            attribution: "© EOX".to_owned(),
            built_in: true,
        };
        let meta = static_metadata_for_source(&src).unwrap();
        assert!(meta.is_composite);
        assert_eq!(meta.capture_date_br.as_deref(), Some("2021"));
    }

    #[test]
    fn retorna_metadado_composto_para_eox_historico_2016_e_2025() {
        let src_2016 = TileSource {
            id: "eox-s2-2016".to_owned(),
            name: "EOX Sentinel-2 Cloudless (2016–2017)".to_owned(),
            category: SourceCategory::Basemap,
            url_template: "https://tiles.maps.eox.at/wmts/1.0.0/s2cloudless_3857/default/GoogleMapsCompatible/{z}/{y}/{x}.jpg".to_owned(),
            subdomains: vec![],
            scheme: TileScheme::Xyz,
            min_zoom: 0,
            max_zoom: 15,
            attribution: "© EOX".to_owned(),
            built_in: true,
        };
        let meta_2016 = static_metadata_for_source(&src_2016).expect("metadado EOX 2016-2017");
        assert!(meta_2016.is_composite);
        assert_eq!(meta_2016.capture_date_br.as_deref(), Some("2016–2017"));
        assert_eq!(meta_2016.resolution_m, Some(10.0));
        assert_eq!(
            meta_2016.provider.as_deref(),
            Some("EOX Sentinel-2 Cloudless")
        );

        let src_2025 = TileSource {
            id: "eox-s2-2025".to_owned(),
            name: "EOX Sentinel-2 Cloudless (2025)".to_owned(),
            category: SourceCategory::Basemap,
            url_template: "https://tiles.maps.eox.at/wmts/1.0.0/s2cloudless-2025_3857/default/GoogleMapsCompatible/{z}/{y}/{x}.jpg".to_owned(),
            subdomains: vec![],
            scheme: TileScheme::Xyz,
            min_zoom: 0,
            max_zoom: 15,
            attribution: "© EOX".to_owned(),
            built_in: true,
        };
        let meta_2025 = static_metadata_for_source(&src_2025).expect("metadado EOX 2025");
        assert!(meta_2025.is_composite);
        assert_eq!(meta_2025.capture_date_br.as_deref(), Some("2025"));
        assert_eq!(meta_2025.resolution_m, Some(10.0));
    }
}
