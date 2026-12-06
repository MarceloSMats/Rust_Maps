//! Cliente `OGC WFS` (`1.1.0` / `2.0.0`) por tile em `GeoJSON` com cache `SQLite` offline.

use crate::cache::TileCache;
use crate::ogc::fetch_text_online;
use geo_types::{
    Coord, Geometry, LineString, MultiLineString, MultiPoint, MultiPolygon, Point, Polygon,
};
use quick_xml::Reader;
use quick_xml::events::Event;
use rm_crs::{TileCoord, mercator};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

/// Tipo de feição publicado por um serviço `WFS`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WfsFeatureType {
    pub name: String,
    pub title: String,
}

/// Metadados consolidados de um `WFS GetCapabilities`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WfsCapabilities {
    pub service_title: String,
    pub version: String,
    pub feature_types: Vec<WfsFeatureType>,
}

/// Configuração persistente de uma camada vetorial `WFS` carregada por tiles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WfsLayerConfig {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub type_name: String,
    pub version: String,
    pub tile_zoom: u8,
    pub max_features: u32,
}

/// Feição decodificada de uma resposta `GeoJSON` do `WFS`.
#[derive(Debug, Clone, PartialEq)]
pub struct WfsRawFeature {
    pub fid: Option<String>,
    pub name: String,
    pub geometry: Geometry<f64>,
    pub properties: BTreeMap<String, String>,
}

/// Resultado de busca de um tile `WFS` (online ou em cache).
#[derive(Debug, Clone)]
pub struct WfsTileFetchResult {
    pub features: Vec<WfsRawFeature>,
    pub from_cache: bool,
}

/// Interpreta um XML `WFS GetCapabilities` (`1.1.0` ou `2.0.0`).
pub fn parse_wfs_capabilities(xml: &str) -> Result<WfsCapabilities, String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut stack: Vec<String> = Vec::new();
    let mut service_title = String::new();
    let mut version = "2.0.0".to_owned();
    let mut cur_ft: Option<WfsFeatureType> = None;
    let mut feature_types = Vec::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(ev)) => {
                let tag = ev.local_name().as_ref().to_owned();
                if tag == "WFS_Capabilities" {
                    for attr in ev.attributes().flatten() {
                        if attr.key.local_name().as_ref() == "version"
                            && let Ok(val) =
                                attr.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                        {
                            version = val.into_owned();
                        }
                    }
                } else if tag == "FeatureType" {
                    cur_ft = Some(WfsFeatureType {
                        name: String::new(),
                        title: String::new(),
                    });
                }
                stack.push(tag);
            }
            Ok(Event::Text(ev)) => {
                let raw = ev.xml10_content();
                let txt = raw.trim();
                if !txt.is_empty() {
                    let cur = stack.last().map(String::as_str);
                    let parent = stack
                        .len()
                        .checked_sub(2)
                        .and_then(|i| stack.get(i))
                        .map(String::as_str);
                    if parent == Some("ServiceIdentification") && cur == Some("Title") {
                        txt.clone_into(&mut service_title);
                    } else if parent == Some("FeatureType")
                        && let Some(ft) = cur_ft.as_mut()
                    {
                        match cur {
                            Some("Name") => txt.clone_into(&mut ft.name),
                            Some("Title") => txt.clone_into(&mut ft.title),
                            _ => {}
                        }
                    }
                }
            }
            Ok(Event::End(ev)) => {
                if ev.local_name().as_ref() == "FeatureType"
                    && let Some(mut ft) = cur_ft.take()
                    && !ft.name.is_empty()
                {
                    if ft.title.is_empty() {
                        ft.title.clone_from(&ft.name);
                    }
                    feature_types.push(ft);
                }
                stack.pop();
            }
            Ok(Event::Eof) => break,
            Err(err) => return Err(format!("XML WFS inválido: {err}")),
            _ => {}
        }
    }

    if feature_types.is_empty() {
        return Err("Nenhum FeatureType encontrado no WFS GetCapabilities.".to_owned());
    }

    Ok(WfsCapabilities {
        service_title: if service_title.is_empty() {
            "Serviço WFS".to_owned()
        } else {
            service_title
        },
        version,
        feature_types,
    })
}

/// Monta a URL `WFS GetFeature` para o tile `coord` solicitando `GeoJSON` em `EPSG:4326`.
#[must_use]
pub fn build_wfs_tile_url(cfg: &WfsLayerConfig, coord: TileCoord) -> String {
    let endpoint = cfg.base_url.trim().trim_end_matches(&['?', '&'][..]);
    let sep = if endpoint.contains('?') { '&' } else { '?' };
    let (left_u, top_v, right_u, bottom_v) = coord.unit_bounds();
    let sw = mercator::unit_to_lonlat(left_u, bottom_v);
    let ne = mercator::unit_to_lonlat(right_u, top_v);

    let (type_param, count_param) = if cfg.version.starts_with('2') {
        ("TYPENAMES", "COUNT")
    } else {
        ("TYPENAME", "MAXFEATURES")
    };

    format!(
        "{endpoint}{sep}SERVICE=WFS&VERSION={}&REQUEST=GetFeature&{type_param}={}&OUTPUTFORMAT=application/json&SRSNAME=EPSG:4326&{count_param}={}&BBOX={:.6},{:.6},{:.6},{:.6},EPSG:4326",
        cfg.version, cfg.type_name, cfg.max_features, sw.lon, sw.lat, ne.lon, ne.lat
    )
}

/// Chave única de cache `SQLite` para um tile `WFS`.
#[must_use]
pub fn wfs_tile_cache_key(cfg: &WfsLayerConfig, coord: TileCoord) -> String {
    format!(
        "wfs:{}:{}:{}:{}:{}",
        cfg.base_url.trim(),
        cfg.type_name.trim(),
        coord.z,
        coord.x,
        coord.y
    )
}

/// Interpreta um `FeatureCollection GeoJSON` retornado por um serviço `WFS`.
pub fn parse_geojson_features(json: &str) -> Result<Vec<WfsRawFeature>, String> {
    let root: Value =
        serde_json::from_str(json).map_err(|err| format!("GeoJSON WFS inválido: {err}"))?;
    let Some(arr) = root.get("features").and_then(Value::as_array) else {
        return Err("Resposta GeoJSON sem matriz 'features'.".to_owned());
    };

    let mut out = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let Some(geom_val) = item.get("geometry").filter(|v| !v.is_null()) else {
            continue;
        };
        let Some(geometry) = parse_geojson_geometry(geom_val) else {
            continue;
        };
        let fid = item.get("id").and_then(|v| match v {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        });
        let mut properties = BTreeMap::new();
        let mut feature_name = String::new();
        if let Some(obj) = item.get("properties").and_then(Value::as_object) {
            for (k, v) in obj {
                let text = match v {
                    Value::String(s) => s.clone(),
                    Value::Null => String::new(),
                    other => other.to_string(),
                };
                if feature_name.is_empty()
                    && (k.eq_ignore_ascii_case("name")
                        || k.eq_ignore_ascii_case("nome")
                        || k.eq_ignore_ascii_case("title"))
                    && !text.trim().is_empty()
                {
                    feature_name.clone_from(&text);
                }
                properties.insert(k.clone(), text);
            }
        }
        if feature_name.is_empty() {
            feature_name = fid.clone().unwrap_or_else(|| format!("WFS #{}", idx + 1));
        }

        out.push(WfsRawFeature {
            fid,
            name: feature_name,
            geometry,
            properties,
        });
    }
    Ok(out)
}

/// Busca as feições de um tile `WFS` usando primeiro o cache `SQLite` e depois HTTP se online.
pub fn fetch_wfs_tile_cached(
    cfg: &WfsLayerConfig,
    coord: TileCoord,
    cache_path: Option<&Path>,
    allow_online: bool,
) -> Result<WfsTileFetchResult, String> {
    let key = wfs_tile_cache_key(cfg, coord);
    let mut cache_opt = cache_path.and_then(|p| TileCache::open(p).ok());

    if let Some(cache) = cache_opt.as_ref()
        && let Ok(Some(cached_json)) = cache.get_kv(&key)
    {
        let features = parse_geojson_features(&cached_json)?;
        return Ok(WfsTileFetchResult {
            features,
            from_cache: true,
        });
    }

    if !allow_online {
        return Err("Tile WFS não disponível em cache no modo offline.".to_owned());
    }

    let url = build_wfs_tile_url(cfg, coord);
    let json = fetch_text_online(&url)?;
    let features = parse_geojson_features(&json)?;
    if let Some(cache) = cache_opt.as_mut() {
        let _ = cache.put_kv(&key, &json, unix_now_secs());
    }

    Ok(WfsTileFetchResult {
        features,
        from_cache: false,
    })
}

fn parse_geojson_geometry(val: &Value) -> Option<Geometry<f64>> {
    let kind = val.get("type")?.as_str()?;
    let coords = val.get("coordinates")?;
    match kind {
        "Point" => parse_coord(coords).map(|c| Geometry::Point(Point::from(c))),
        "MultiPoint" => {
            let pts: Vec<Point<f64>> = coords
                .as_array()?
                .iter()
                .filter_map(parse_coord)
                .map(Point::from)
                .collect();
            Some(Geometry::MultiPoint(MultiPoint::new(pts)))
        }
        "LineString" => parse_ring(coords).map(|r| Geometry::LineString(LineString::new(r))),
        "MultiLineString" => {
            let lines: Vec<LineString<f64>> = coords
                .as_array()?
                .iter()
                .filter_map(parse_ring)
                .map(LineString::new)
                .collect();
            Some(Geometry::MultiLineString(MultiLineString::new(lines)))
        }
        "Polygon" => parse_polygon(coords).map(Geometry::Polygon),
        "MultiPolygon" => {
            let polys: Vec<Polygon<f64>> = coords
                .as_array()?
                .iter()
                .filter_map(parse_polygon)
                .collect();
            Some(Geometry::MultiPolygon(MultiPolygon::new(polys)))
        }
        _ => None,
    }
}

fn parse_coord(val: &Value) -> Option<Coord<f64>> {
    let arr = val.as_array()?;
    let x = arr.first()?.as_f64()?;
    let y = arr.get(1)?.as_f64()?;
    Some(Coord { x, y })
}

fn parse_ring(val: &Value) -> Option<Vec<Coord<f64>>> {
    let pts: Vec<Coord<f64>> = val.as_array()?.iter().filter_map(parse_coord).collect();
    (pts.len() >= 2).then_some(pts)
}

fn parse_polygon(val: &Value) -> Option<Polygon<f64>> {
    let rings = val.as_array()?;
    let exterior = LineString::new(parse_ring(rings.first()?)?);
    let interiors = rings
        .iter()
        .skip(1)
        .filter_map(parse_ring)
        .map(LineString::new)
        .collect();
    Some(Polygon::new(exterior, interiors))
}

#[allow(clippy::cast_possible_wrap)]
fn unix_now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn parseia_wfs_capabilities_e_geojson() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
        <wfs:WFS_Capabilities version="2.0.0" xmlns:wfs="http://www.opengis.net/wfs/2.0">
          <ows:ServiceIdentification xmlns:ows="http://www.opengis.net/ows/1.1">
            <ows:Title>BDGEx WFS</ows:Title>
          </ows:ServiceIdentification>
          <FeatureTypeList>
            <FeatureType>
              <Name>limites:municipios</Name>
              <Title>Municípios</Title>
            </FeatureType>
          </FeatureTypeList>
        </wfs:WFS_Capabilities>"#;
        let caps = parse_wfs_capabilities(xml).expect("wfs parse");
        assert_eq!(caps.service_title, "BDGEx WFS");
        assert_eq!(caps.feature_types[0].name, "limites:municipios");

        let geojson = r#"{
          "type": "FeatureCollection",
          "features": [
            {
              "type": "Feature",
              "id": "mun.1",
              "geometry": { "type": "Point", "coordinates": [-46.63, -23.55] },
              "properties": { "nome": "São Paulo", "uf": "SP" }
            }
          ]
        }"#;
        let feats = parse_geojson_features(geojson).expect("geojson parse");
        assert_eq!(feats.len(), 1);
        assert_eq!(feats[0].name, "São Paulo");
        assert_eq!(feats[0].fid.as_deref(), Some("mun.1"));
    }

    #[test]
    fn fetch_wfs_salva_no_cache_e_responde_offline() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");
        let listener = rt.block_on(TcpListener::bind("127.0.0.1:0")).expect("bind");
        let addr = listener.local_addr().expect("addr");
        let body = r#"{"type":"FeatureCollection","features":[{"type":"Feature","id":"p1","geometry":{"type":"Point","coordinates":[-47.88,-15.79]},"properties":{"name":"Brasília"}}]}"#;
        let srv = rt.spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = sock.read(&mut buf).await;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });

        let dir = std::env::temp_dir().join("rm_tiles_wfs_test");
        let _ = std::fs::remove_dir_all(&dir);
        let db = dir.join("cache.sqlite");
        let cfg = WfsLayerConfig {
            id: "wfs-1".to_owned(),
            name: "Teste WFS".to_owned(),
            base_url: format!("http://{addr}/wfs"),
            type_name: "teste:pts".to_owned(),
            version: "2.0.0".to_owned(),
            tile_zoom: 12,
            max_features: 500,
        };
        let coord = TileCoord::new(12, 1500, 2200);
        let online = rt
            .block_on(async {
                tokio::task::spawn_blocking({
                    let cfg = cfg.clone();
                    let db = db.clone();
                    move || fetch_wfs_tile_cached(&cfg, coord, Some(&db), true)
                })
                .await
                .unwrap()
            })
            .expect("fetch online");
        assert!(!online.from_cache);
        assert_eq!(online.features.len(), 1);
        srv.abort();

        let offline = fetch_wfs_tile_cached(&cfg, coord, Some(&db), false).expect("fetch offline");
        assert!(offline.from_cache);
        assert_eq!(offline.features[0].name, "Brasília");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
