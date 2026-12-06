//! Geocodificação direta (`Nominatim` e `Photon`) com encoding `UTF-8` seguro e cache local.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt::Write as _;

/// Provedores de geocodificação suportados pelo `RustMaps`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GeocodeProvider {
    Nominatim,
    Photon,
}

impl GeocodeProvider {
    /// Rótulo amigável para exibição na interface.
    #[must_use]
    pub const fn label(&self) -> &'static str {
        match self {
            Self::Nominatim => "Nominatim (OSM)",
            Self::Photon => "Photon (Komoot)",
        }
    }

    /// Texto de atribuição exigido pelo provedor.
    #[must_use]
    pub const fn attribution(&self) -> &'static str {
        match self {
            Self::Nominatim => "© Contribuidores OpenStreetMap (Nominatim)",
            Self::Photon => "© Contribuidores OpenStreetMap / Photon (Komoot)",
        }
    }
}

/// Resultado normalizado de uma consulta de geocodificação.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GeocodeResult {
    pub display_name: String,
    pub subtitle: String,
    pub lon: f64,
    pub lat: f64,
    /// Limites geográficos no formato `[west, south, east, north]`.
    pub bounds: Option<[f64; 4]>,
    pub provider: GeocodeProvider,
}

/// Codifica texto em percent-encoding `UTF-8` seguro (`RFC 3986`) sem dependências externas.
#[must_use]
pub fn percent_encode_query(q: &str) -> String {
    let mut out = String::with_capacity(q.len());
    for byte in q.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(*byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// Monta a URL de consulta de geocodificação para o provedor informado.
#[must_use]
pub fn build_geocode_url(
    provider: GeocodeProvider,
    base_override: Option<&str>,
    query: &str,
) -> String {
    let encoded = percent_encode_query(query.trim());
    match provider {
        GeocodeProvider::Nominatim => {
            let base = base_override.unwrap_or("https://nominatim.openstreetmap.org/search");
            let sep = if base.contains('?') { '&' } else { '?' };
            format!("{base}{sep}q={encoded}&format=jsonv2&limit=6&accept-language=pt-BR")
        }
        GeocodeProvider::Photon => {
            let base = base_override.unwrap_or("https://photon.komoot.io/api/");
            let sep = if base.contains('?') { '&' } else { '?' };
            format!("{base}{sep}q={encoded}&limit=6")
        }
    }
}

/// Gera chave normalizada (`trim` + `lowercase`) para o cache `kv_cache` do `SQLite`.
#[must_use]
pub fn geocode_cache_key(provider: GeocodeProvider, query: &str) -> String {
    let prov = match provider {
        GeocodeProvider::Nominatim => "nominatim",
        GeocodeProvider::Photon => "photon",
    };
    let normalized = query.trim().to_lowercase();
    format!("geocode:v1:{prov}:{normalized}")
}

/// Analisa resposta JSON (`format=jsonv2`) do `Nominatim`.
pub fn parse_nominatim_response(json: &str) -> Result<Vec<GeocodeResult>, String> {
    let val: Value =
        serde_json::from_str(json).map_err(|e| format!("JSON Nominatim inválido: {e}"))?;

    if let Some(err_msg) = val.get("error").and_then(Value::as_str) {
        return Err(format!("Erro do Nominatim: {err_msg}"));
    }

    let Some(items) = val.as_array() else {
        return Err("Resposta Nominatim inesperada: esperado array JSON.".to_owned());
    };

    let mut results = Vec::with_capacity(items.len());
    for item in items {
        let Some(lat) = parse_json_f64_opt(item.get("lat")) else {
            continue;
        };
        let Some(lon) = parse_json_f64_opt(item.get("lon")) else {
            continue;
        };
        if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
            continue;
        }

        let Some(display_name) = non_empty_str(item.get("display_name"))
            .or_else(|| non_empty_str(item.get("name")))
            .map(str::to_owned)
        else {
            continue;
        };

        let addr_type = non_empty_str(item.get("addresstype"));
        let item_type = non_empty_str(item.get("type"));
        let subtitle = match (addr_type, item_type) {
            (Some(a), Some(t)) if !a.eq_ignore_ascii_case(t) => format!("{a} ({t})"),
            (Some(a), _) => a.to_owned(),
            (None, Some(t)) => t.to_owned(),
            (None, None) => String::new(),
        };

        let bounds = parse_nominatim_bounds(item.get("boundingbox"));

        results.push(GeocodeResult {
            display_name,
            subtitle,
            lon,
            lat,
            bounds,
            provider: GeocodeProvider::Nominatim,
        });
    }

    Ok(results)
}

/// Analisa resposta `GeoJSON` (`FeatureCollection`) do `Photon`.
pub fn parse_photon_response(json: &str) -> Result<Vec<GeocodeResult>, String> {
    let val: Value =
        serde_json::from_str(json).map_err(|e| format!("JSON Photon inválido: {e}"))?;

    let Some(features) = val.get("features").and_then(Value::as_array) else {
        return Err("Resposta Photon inesperada: campo 'features' ausente.".to_owned());
    };

    let mut results = Vec::with_capacity(features.len());
    for feature in features {
        let Some(coords) = feature
            .get("geometry")
            .and_then(|g| g.get("coordinates"))
            .and_then(Value::as_array)
        else {
            continue;
        };
        if coords.len() < 2 {
            continue;
        }
        let Some(lon) = parse_json_f64(&coords[0]) else {
            continue;
        };
        let Some(lat) = parse_json_f64(&coords[1]) else {
            continue;
        };
        if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
            continue;
        }

        let props = feature.get("properties");
        let name = props.and_then(|p| non_empty_str(p.get("name")));
        let street = props.and_then(|p| non_empty_str(p.get("street")));
        let housenumber = props.and_then(|p| non_empty_str(p.get("housenumber")));
        let city = props.and_then(|p| {
            non_empty_str(p.get("city"))
                .or_else(|| non_empty_str(p.get("town")))
                .or_else(|| non_empty_str(p.get("village")))
                .or_else(|| non_empty_str(p.get("municipality")))
        });
        let state = props.and_then(|p| non_empty_str(p.get("state")));
        let country = props.and_then(|p| non_empty_str(p.get("country")));

        let street_label = street
            .map(|st| housenumber.map_or_else(|| st.to_owned(), |num| format!("{st}, {num}")));

        let display_name = name
            .map(str::to_owned)
            .or(street_label)
            .or_else(|| city.map(str::to_owned))
            .or_else(|| state.map(str::to_owned))
            .or_else(|| country.map(str::to_owned))
            .unwrap_or_else(|| format!("{lat:.5}, {lon:.5}"));

        let subtitle = build_photon_subtitle(&display_name, city, state, country);
        let bounds = props.and_then(|p| parse_photon_extent(p.get("extent")));

        results.push(GeocodeResult {
            display_name,
            subtitle,
            lon,
            lat,
            bounds,
            provider: GeocodeProvider::Photon,
        });
    }

    Ok(results)
}

fn build_photon_subtitle(
    display_name: &str,
    city: Option<&str>,
    state: Option<&str>,
    country: Option<&str>,
) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in [city, state, country].into_iter().flatten() {
        if !parts
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(part))
        {
            parts.push(part);
        }
    }
    if parts.len() == 1 && parts[0].eq_ignore_ascii_case(display_name) {
        parts.clear();
    }
    parts.join(", ")
}

fn non_empty_str(val: Option<&Value>) -> Option<&str> {
    val.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn parse_json_f64_opt(val: Option<&Value>) -> Option<f64> {
    val.and_then(parse_json_f64)
}

fn parse_json_f64(val: &Value) -> Option<f64> {
    let parsed = val
        .as_str()
        .and_then(|s| s.trim().parse::<f64>().ok())
        .or_else(|| val.as_f64())?;
    parsed.is_finite().then_some(parsed)
}

fn parse_nominatim_bounds(val: Option<&Value>) -> Option<[f64; 4]> {
    let arr = val?.as_array()?;
    if arr.len() != 4 {
        return None;
    }
    // Nominatim retorna [south, north, west, east]
    let south = parse_json_f64(&arr[0])?;
    let north = parse_json_f64(&arr[1])?;
    let west = parse_json_f64(&arr[2])?;
    let east = parse_json_f64(&arr[3])?;
    Some([west, south, east, north])
}

fn parse_photon_extent(val: Option<&Value>) -> Option<[f64; 4]> {
    let arr = val?.as_array()?;
    if arr.len() != 4 {
        return None;
    }
    // Photon retorna [west, north, east, south]
    let west = parse_json_f64(&arr[0])?;
    let north = parse_json_f64(&arr[1])?;
    let east = parse_json_f64(&arr[2])?;
    let south = parse_json_f64(&arr[3])?;
    Some([west, south, east, north])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_encoding_utf8_seguro() {
        assert_eq!(
            percent_encode_query("São Paulo, SP"),
            "S%C3%A3o%20Paulo%2C%20SP"
        );
        assert_eq!(
            percent_encode_query("Avenida Paulista 1000 & Rua Haddock+Lobo"),
            "Avenida%20Paulista%201000%20%26%20Rua%20Haddock%2BLobo"
        );
        assert_eq!(percent_encode_query("abc-123_456.78~"), "abc-123_456.78~");
    }

    #[test]
    fn monta_urls_e_metadados_de_provedor() {
        assert_eq!(GeocodeProvider::Nominatim.label(), "Nominatim (OSM)");
        assert_eq!(GeocodeProvider::Photon.label(), "Photon (Komoot)");
        assert!(
            GeocodeProvider::Nominatim
                .attribution()
                .contains("OpenStreetMap")
        );
        assert!(GeocodeProvider::Photon.attribution().contains("Photon"));

        assert_eq!(
            build_geocode_url(GeocodeProvider::Nominatim, None, "  São Paulo  "),
            "https://nominatim.openstreetmap.org/search?q=S%C3%A3o%20Paulo&format=jsonv2&limit=6&accept-language=pt-BR"
        );
        assert_eq!(
            build_geocode_url(GeocodeProvider::Photon, None, "Curitiba"),
            "https://photon.komoot.io/api/?q=Curitiba&limit=6"
        );
        assert_eq!(
            build_geocode_url(
                GeocodeProvider::Nominatim,
                Some("http://127.0.0.1:8080/mock"),
                "Sé"
            ),
            "http://127.0.0.1:8080/mock?q=S%C3%A9&format=jsonv2&limit=6&accept-language=pt-BR"
        );
    }

    #[test]
    fn chave_cache_normaliza_espacos_e_caixa() {
        assert_eq!(
            geocode_cache_key(GeocodeProvider::Nominatim, "  SÃO PAULO  "),
            geocode_cache_key(GeocodeProvider::Nominatim, "são paulo")
        );
        assert_ne!(
            geocode_cache_key(GeocodeProvider::Nominatim, "curitiba"),
            geocode_cache_key(GeocodeProvider::Photon, "curitiba")
        );
    }

    #[test]
    fn parseia_resposta_nominatim_com_boundingbox_reordenado() {
        let json = r#"[
            {
                "place_id": 123,
                "lat": "-23.5506507",
                "lon": "-46.6333824",
                "display_name": "São Paulo, Região Imediata de São Paulo, Brasil",
                "type": "administrative",
                "addresstype": "city",
                "boundingbox": ["-24.0082209", "-23.3566039", "-46.8255140", "-46.3650844"]
            },
            {
                "lat": "-15.793889",
                "lon": "-47.882778",
                "display_name": "Brasília, Distrito Federal, Brasil",
                "type": "city",
                "addresstype": "city"
            }
        ]"#;

        let res = parse_nominatim_response(json).expect("parse nominatim");
        assert_eq!(res.len(), 2);
        assert_eq!(res[0].provider, GeocodeProvider::Nominatim);
        assert_eq!(
            res[0].display_name,
            "São Paulo, Região Imediata de São Paulo, Brasil"
        );
        assert_eq!(res[0].subtitle, "city (administrative)");
        assert!((res[0].lat - (-23.550_650_7)).abs() < 1e-6);
        assert!((res[0].lon - (-46.633_382_4)).abs() < 1e-6);
        // [west, south, east, north]
        assert_eq!(
            res[0].bounds,
            Some([-46.825_514_0, -24.008_220_9, -46.365_084_4, -23.356_603_9])
        );

        assert_eq!(res[1].subtitle, "city");
        assert_eq!(res[1].bounds, None);
    }

    #[test]
    fn parseia_resposta_nominatim_erro_e_invalido() {
        assert!(parse_nominatim_response(r#"{"error":"Unable to geocode"}"#).is_err());
        assert!(parse_nominatim_response("nao-e-json").is_err());
    }

    #[test]
    fn parseia_resposta_photon_geojson_com_extent() {
        let json = r#"{
            "type": "FeatureCollection",
            "features": [
                {
                    "type": "Feature",
                    "geometry": {
                        "type": "Point",
                        "coordinates": [-46.6333094, -23.5505199]
                    },
                    "properties": {
                        "name": "Praça da Sé",
                        "city": "São Paulo",
                        "state": "São Paulo",
                        "country": "Brasil",
                        "extent": [-46.6345, -23.5495, -46.6320, -23.5515]
                    }
                },
                {
                    "type": "Feature",
                    "geometry": {
                        "type": "Point",
                        "coordinates": [-49.2732515, -25.4289541]
                    },
                    "properties": {
                        "town": "Curitiba",
                        "state": "Paraná",
                        "country": "Brasil"
                    }
                }
            ]
        }"#;

        let res = parse_photon_response(json).expect("parse photon");
        assert_eq!(res.len(), 2);
        assert_eq!(res[0].provider, GeocodeProvider::Photon);
        assert_eq!(res[0].display_name, "Praça da Sé");
        assert_eq!(res[0].subtitle, "São Paulo, Brasil");
        assert!((res[0].lon - (-46.633_309_4)).abs() < 1e-6);
        assert!((res[0].lat - (-23.550_519_9)).abs() < 1e-6);
        // [west, south, east, north]
        assert_eq!(
            res[0].bounds,
            Some([-46.6345, -23.5515, -46.6320, -23.5495])
        );

        assert_eq!(res[1].display_name, "Curitiba");
        assert_eq!(res[1].subtitle, "Curitiba, Paraná, Brasil");
        assert_eq!(res[1].bounds, None);
    }
}
