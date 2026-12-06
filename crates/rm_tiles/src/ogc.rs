//! Parsers `OGC WMS` (1.1.1 / 1.3.0) e `WMTS` (1.0.0) a partir de `GetCapabilities`.

use crate::source::{SourceCategory, TileScheme, TileSource};
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use std::time::Duration;

/// Estilo anunciado para uma camada `WMS` ou `WMTS`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WmsStyleInfo {
    pub name: String,
    pub title: String,
}

/// Camada individual descoberta em um documento `WMS GetCapabilities`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WmsLayerInfo {
    pub name: String,
    pub title: String,
    pub styles: Vec<WmsStyleInfo>,
    pub crs_list: Vec<String>,
}

/// Metadados consolidados de um serviço `WMS`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WmsCapabilities {
    pub service_title: String,
    pub version: String,
    pub get_map_url: Option<String>,
    pub formats: Vec<String>,
    pub layers: Vec<WmsLayerInfo>,
}

/// Camada descoberta em um documento `WMTS GetCapabilities` (`1.0.0`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WmtsLayerInfo {
    pub identifier: String,
    pub title: String,
    pub styles: Vec<String>,
    pub formats: Vec<String>,
    pub tile_matrix_sets: Vec<String>,
    pub resource_url_template: Option<String>,
}

/// Metadados consolidados de um serviço `WMTS`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WmtsCapabilities {
    pub service_title: String,
    pub get_tile_kvp_url: Option<String>,
    pub layers: Vec<WmtsLayerInfo>,
}

/// Monta a URL `GetCapabilities` preservando parâmetros existentes da URL base.
#[must_use]
pub fn build_capabilities_url(base_url: &str, service: &str) -> String {
    let trimmed = base_url.trim();
    if trimmed
        .to_ascii_lowercase()
        .contains("request=getcapabilities")
    {
        return trimmed.to_owned();
    }
    let sep = if trimmed.contains('?') { '&' } else { '?' };
    format!("{trimmed}{sep}SERVICE={service}&REQUEST=GetCapabilities")
}

/// Faz download HTTP síncrono (em thread de trabalho) dos bytes de uma URL.
pub fn fetch_bytes_online(url: &str) -> Result<Vec<u8>, String> {
    let client = reqwest::Client::builder()
        .user_agent("RustMaps/0.1 (Obras e SIG Offline)")
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|err| format!("Falha ao iniciar cliente HTTP: {err}"))?;

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|err| format!("Falha no runtime assíncrono: {err}"))?;

    rt.block_on(async move {
        let resp = client
            .get(url)
            .send()
            .await
            .map_err(|err| format!("Falha ao consultar serviço: {err}"))?;
        if !resp.status().is_success() {
            return Err(format!("Serviço retornou status HTTP {}", resp.status()));
        }
        let bytes = resp
            .bytes()
            .await
            .map_err(|err| format!("Falha ao ler resposta do serviço: {err}"))?;
        Ok(bytes.to_vec())
    })
}

/// Faz download HTTP síncrono (em thread de trabalho) de um documento `XML`/`JSON` textual.
pub fn fetch_text_online(url: &str) -> Result<String, String> {
    let bytes = fetch_bytes_online(url)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[derive(Default)]
struct WmsParseState {
    stack: Vec<String>,
    service_title: String,
    version: String,
    get_map_url: Option<String>,
    formats: Vec<String>,
    layer_stack: Vec<WmsLayerBuild>,
    layers: Vec<WmsLayerInfo>,
    current_style: Option<WmsStyleInfo>,
}

#[derive(Default)]
struct WmsLayerBuild {
    name: String,
    title: String,
    styles: Vec<WmsStyleInfo>,
    crs_list: Vec<String>,
}

/// Interpreta o XML `WMS GetCapabilities` (`1.1.1` / `1.3.0`).
pub fn parse_wms_capabilities(xml: &str) -> Result<WmsCapabilities, String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut st = WmsParseState {
        version: "1.3.0".to_owned(),
        ..Default::default()
    };

    loop {
        match reader.read_event() {
            Ok(Event::Start(ev)) => st.on_start(&ev, false),
            Ok(Event::Empty(ev)) => st.on_start(&ev, true),
            Ok(Event::Text(ev)) => {
                let txt = ev.xml10_content();
                let trimmed = txt.trim();
                if !trimmed.is_empty() {
                    st.on_text(trimmed);
                }
            }
            Ok(Event::End(ev)) => st.on_end(ev.local_name().as_ref()),
            Ok(Event::Eof) => break,
            Err(err) => return Err(format!("XML WMS inválido: {err}")),
            _ => {}
        }
    }

    if st.layers.is_empty() {
        return Err("Nenhuma camada consultável encontrada no WMS GetCapabilities.".to_owned());
    }

    Ok(WmsCapabilities {
        service_title: if st.service_title.is_empty() {
            "Serviço WMS".to_owned()
        } else {
            st.service_title
        },
        version: st.version,
        get_map_url: st.get_map_url,
        formats: st.formats,
        layers: st.layers,
    })
}

impl WmsParseState {
    fn on_start(&mut self, ev: &BytesStart<'_>, empty: bool) {
        let tag = ev.local_name().as_ref().to_owned();
        if tag == "WMS_Capabilities" || tag == "WMT_MS_Capabilities" {
            if let Some(v) = attr_value(ev, "version") {
                self.version = v;
            }
        } else if tag == "OnlineResource"
            && self.stack.iter().any(|s| s == "GetMap")
            && let Some(href) = attr_value(ev, "href")
        {
            self.get_map_url = Some(href);
        } else if tag == "Layer" && !empty {
            self.layer_stack.push(WmsLayerBuild::default());
        } else if tag == "Style" && !empty && !self.layer_stack.is_empty() {
            self.current_style = Some(WmsStyleInfo {
                name: String::new(),
                title: String::new(),
            });
        }
        if !empty {
            self.stack.push(tag);
        }
    }

    fn on_text(&mut self, txt: &str) {
        let Some(cur) = self.stack.last().map(String::as_str) else {
            return;
        };
        let parent = self
            .stack
            .len()
            .checked_sub(2)
            .and_then(|i| self.stack.get(i))
            .map(String::as_str);

        if parent == Some("Service") && cur == "Title" {
            txt.clone_into(&mut self.service_title);
            return;
        }
        if cur == "Format" && self.stack.iter().any(|s| s == "GetMap") {
            let f = txt.to_owned();
            if !self.formats.contains(&f) {
                self.formats.push(f);
            }
            return;
        }
        if let Some(st) = self.current_style.as_mut() {
            if cur == "Name" {
                txt.clone_into(&mut st.name);
            } else if cur == "Title" {
                txt.clone_into(&mut st.title);
            }
            return;
        }
        if parent == Some("Layer")
            && let Some(layer) = self.layer_stack.last_mut()
        {
            match cur {
                "Name" => txt.clone_into(&mut layer.name),
                "Title" => txt.clone_into(&mut layer.title),
                "CRS" | "SRS" => {
                    let code = txt.to_owned();
                    if !layer.crs_list.contains(&code) {
                        layer.crs_list.push(code);
                    }
                }
                _ => {}
            }
        }
    }

    fn on_end(&mut self, tag: &str) {
        if tag == "Style"
            && let Some(st) = self.current_style.take()
            && let Some(top) = self.layer_stack.last_mut()
            && !st.name.is_empty()
        {
            top.styles.push(st);
        } else if tag == "Layer"
            && let Some(done) = self.layer_stack.pop()
            && !done.name.is_empty()
        {
            let title = if done.title.is_empty() {
                done.name.clone()
            } else {
                done.title
            };
            self.layers.push(WmsLayerInfo {
                name: done.name,
                title,
                styles: done.styles,
                crs_list: done.crs_list,
            });
        }
        self.stack.pop();
    }
}

/// Constrói um [`TileSource`] para uma camada `WMS` (`GetMap` com `BBOX={bbox_3857}`).
#[must_use]
pub fn build_wms_tile_source(
    base_url: &str,
    caps: &WmsCapabilities,
    layer: &WmsLayerInfo,
    style_name: Option<&str>,
    format: &str,
    category: SourceCategory,
) -> TileSource {
    let endpoint = caps
        .get_map_url
        .as_deref()
        .unwrap_or(base_url)
        .trim_end_matches(&['?', '&'][..]);
    let sep = if endpoint.contains('?') { '&' } else { '?' };
    let crs_param = if caps.version.starts_with("1.3") {
        "CRS=EPSG:3857"
    } else {
        "SRS=EPSG:3857"
    };
    let style_val = style_name.unwrap_or("");
    let fmt = if format.is_empty() {
        "image/png"
    } else {
        format
    };
    let url_template = format!(
        "{endpoint}{sep}SERVICE=WMS&VERSION={}&REQUEST=GetMap&LAYERS={}&STYLES={style_val}&{crs_param}&BBOX={{bbox_3857}}&WIDTH=256&HEIGHT=256&FORMAT={fmt}&TRANSPARENT=TRUE",
        caps.version, layer.name
    );

    TileSource {
        id: String::new(),
        name: layer.title.clone(),
        category,
        url_template,
        subdomains: Vec::new(),
        scheme: TileScheme::Xyz,
        min_zoom: 0,
        max_zoom: 19,
        attribution: format!("© {} (WMS)", caps.service_title),
        built_in: false,
    }
}

#[derive(Default)]
struct WmtsParseState {
    stack: Vec<String>,
    service_title: String,
    get_tile_kvp_url: Option<String>,
    in_get_tile_op: bool,
    current_layer: Option<WmtsLayerInfo>,
    layers: Vec<WmtsLayerInfo>,
}

/// Interpreta o XML `WMTS GetCapabilities` (`1.0.0`).
pub fn parse_wmts_capabilities(xml: &str) -> Result<WmtsCapabilities, String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut st = WmtsParseState::default();

    loop {
        match reader.read_event() {
            Ok(Event::Start(ev)) => st.on_start(&ev, false),
            Ok(Event::Empty(ev)) => st.on_start(&ev, true),
            Ok(Event::Text(ev)) => {
                let txt = ev.xml10_content();
                let trimmed = txt.trim();
                if !trimmed.is_empty() {
                    st.on_text(trimmed);
                }
            }
            Ok(Event::End(ev)) => st.on_end(ev.local_name().as_ref()),
            Ok(Event::Eof) => break,
            Err(err) => return Err(format!("XML WMTS inválido: {err}")),
            _ => {}
        }
    }

    if st.layers.is_empty() {
        return Err("Nenhuma camada encontrada no WMTS GetCapabilities.".to_owned());
    }

    Ok(WmtsCapabilities {
        service_title: if st.service_title.is_empty() {
            "Serviço WMTS".to_owned()
        } else {
            st.service_title
        },
        get_tile_kvp_url: st.get_tile_kvp_url,
        layers: st.layers,
    })
}

impl WmtsParseState {
    fn on_start(&mut self, ev: &BytesStart<'_>, empty: bool) {
        let tag = ev.local_name().as_ref().to_owned();
        if tag == "Operation" && attr_value(ev, "name").as_deref() == Some("GetTile") {
            self.in_get_tile_op = !empty;
        } else if tag == "Get"
            && self.in_get_tile_op
            && let Some(href) = attr_value(ev, "href")
        {
            self.get_tile_kvp_url = Some(href);
        } else if tag == "Layer" && !empty && self.stack.iter().any(|s| s == "Contents") {
            self.current_layer = Some(WmtsLayerInfo {
                identifier: String::new(),
                title: String::new(),
                styles: Vec::new(),
                formats: Vec::new(),
                tile_matrix_sets: Vec::new(),
                resource_url_template: None,
            });
        } else if tag == "ResourceURL"
            && let Some(layer) = self.current_layer.as_mut()
            && attr_value(ev, "resourceType").as_deref() == Some("tile")
            && let Some(tmpl) = attr_value(ev, "template")
        {
            layer.resource_url_template = Some(tmpl);
        }
        if !empty {
            self.stack.push(tag);
        }
    }

    fn on_text(&mut self, txt: &str) {
        let Some(cur) = self.stack.last().map(String::as_str) else {
            return;
        };
        let parent = self
            .stack
            .len()
            .checked_sub(2)
            .and_then(|i| self.stack.get(i))
            .map(String::as_str);

        if parent == Some("ServiceIdentification") && cur == "Title" {
            txt.clone_into(&mut self.service_title);
            return;
        }
        let Some(layer) = self.current_layer.as_mut() else {
            return;
        };
        match (parent, cur) {
            (Some("Layer"), "Title") => txt.clone_into(&mut layer.title),
            (Some("Layer"), "Identifier") => txt.clone_into(&mut layer.identifier),
            (Some("Style"), "Identifier") => {
                let s = txt.to_owned();
                if !layer.styles.contains(&s) {
                    layer.styles.push(s);
                }
            }
            (Some("Layer"), "Format") => {
                let f = txt.to_owned();
                if !layer.formats.contains(&f) {
                    layer.formats.push(f);
                }
            }
            (Some("TileMatrixSetLink"), "TileMatrixSet") => {
                let m = txt.to_owned();
                if !layer.tile_matrix_sets.contains(&m) {
                    layer.tile_matrix_sets.push(m);
                }
            }
            _ => {}
        }
    }

    fn on_end(&mut self, tag: &str) {
        if tag == "Operation" {
            self.in_get_tile_op = false;
        } else if tag == "Layer"
            && let Some(mut done) = self.current_layer.take()
            && !done.identifier.is_empty()
        {
            if done.title.is_empty() {
                done.title.clone_from(&done.identifier);
            }
            self.layers.push(done);
        }
        self.stack.pop();
    }
}

/// Constrói um [`TileSource`] para uma camada `WMTS` (usando template REST quando presente ou KVP).
#[must_use]
pub fn build_wmts_tile_source(
    base_url: &str,
    caps: &WmtsCapabilities,
    layer: &WmtsLayerInfo,
    style: Option<&str>,
    format: Option<&str>,
    matrix_set: Option<&str>,
    category: SourceCategory,
) -> TileSource {
    let style_val = style
        .or_else(|| layer.styles.first().map(String::as_str))
        .unwrap_or("default");
    let matrix_val = matrix_set
        .or_else(|| layer.tile_matrix_sets.first().map(String::as_str))
        .unwrap_or("GoogleMapsCompatible");
    let fmt_val = format
        .or_else(|| layer.formats.first().map(String::as_str))
        .unwrap_or("image/png");

    let url_template = if let Some(tmpl) = &layer.resource_url_template {
        tmpl.replace("{Style}", style_val)
            .replace("{TileMatrixSet}", matrix_val)
            .replace("{TileMatrix}", "{z}")
            .replace("{TileCol}", "{x}")
            .replace("{TileRow}", "{y}")
    } else {
        let endpoint = caps
            .get_tile_kvp_url
            .as_deref()
            .unwrap_or(base_url)
            .trim_end_matches(&['?', '&'][..]);
        let sep = if endpoint.contains('?') { '&' } else { '?' };
        format!(
            "{endpoint}{sep}SERVICE=WMTS&REQUEST=GetTile&VERSION=1.0.0&LAYER={}&STYLE={style_val}&TILEMATRIXSET={matrix_val}&TILEMATRIX={{z}}&TILEROW={{y}}&TILECOL={{x}}&FORMAT={fmt_val}",
            layer.identifier
        )
    };

    TileSource {
        id: String::new(),
        name: layer.title.clone(),
        category,
        url_template,
        subdomains: Vec::new(),
        scheme: TileScheme::Xyz,
        min_zoom: 0,
        max_zoom: 19,
        attribution: format!("© {} (WMTS)", caps.service_title),
        built_in: false,
    }
}

fn attr_value(ev: &BytesStart<'_>, target_local: &str) -> Option<String> {
    for attr in ev.attributes().flatten() {
        if attr.key.local_name().as_ref() == target_local
            && let Ok(val) = attr.normalized_value(quick_xml::XmlVersion::Implicit1_0)
        {
            return Some(val.into_owned());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parseia_wms_get_capabilities_1_3_0_e_monta_url() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
        <WMS_Capabilities version="1.3.0" xmlns:xlink="http://www.w3.org/1999/xlink">
          <Service><Title>GeoPortal Brasil</Title></Service>
          <Capability>
            <Request>
              <GetMap>
                <Format>image/png</Format>
                <Format>image/jpeg</Format>
                <DCPType><HTTP><Get>
                  <OnlineResource xlink:href="https://wms.exemplo.gov.br/ows?"/>
                </Get></HTTP></DCPType>
              </GetMap>
            </Request>
            <Layer>
              <Title>Camadas</Title>
              <Layer>
                <Name>biomas_2024</Name>
                <Title>Biomas Brasileiros</Title>
                <CRS>EPSG:4326</CRS>
                <CRS>EPSG:3857</CRS>
                <Style><Name>padrao</Name><Title>Padrão</Title></Style>
              </Layer>
            </Layer>
          </Capability>
        </WMS_Capabilities>"#;

        let caps = parse_wms_capabilities(xml).expect("wms parse");
        assert_eq!(caps.service_title, "GeoPortal Brasil");
        assert_eq!(caps.layers.len(), 1);
        assert_eq!(caps.layers[0].name, "biomas_2024");
        assert_eq!(caps.formats, vec!["image/png", "image/jpeg"]);

        let src = build_wms_tile_source(
            "https://wms.exemplo.gov.br/ows",
            &caps,
            &caps.layers[0],
            Some("padrao"),
            "image/png",
            SourceCategory::Overlay,
        );
        assert!(src.validate().is_ok());
        assert!(src.url_template.contains("LAYERS=biomas_2024"));
        assert!(src.url_template.contains("BBOX={bbox_3857}"));
    }

    #[test]
    fn parseia_wmts_get_capabilities_com_resource_url() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
        <Capabilities version="1.0.0">
          <ows:ServiceIdentification xmlns:ows="http://www.opengis.net/ows/1.1">
            <ows:Title>Mapa Nacional WMTS</ows:Title>
          </ows:ServiceIdentification>
          <Contents>
            <Layer>
              <ows:Title xmlns:ows="http://www.opengis.net/ows/1.1">Ortofotos</ows:Title>
              <ows:Identifier xmlns:ows="http://www.opengis.net/ows/1.1">ortofoto_2024</ows:Identifier>
              <Style><ows:Identifier xmlns:ows="http://www.opengis.net/ows/1.1">default</ows:Identifier></Style>
              <Format>image/jpeg</Format>
              <TileMatrixSetLink><TileMatrixSet>GoogleMapsCompatible</TileMatrixSet></TileMatrixSetLink>
              <ResourceURL format="image/jpeg" resourceType="tile"
                template="https://wmts.exemplo.org/tiles/{Style}/{TileMatrixSet}/{TileMatrix}/{TileRow}/{TileCol}.jpg"/>
            </Layer>
          </Contents>
        </Capabilities>"#;

        let caps = parse_wmts_capabilities(xml).expect("wmts parse");
        assert_eq!(caps.service_title, "Mapa Nacional WMTS");
        assert_eq!(caps.layers.len(), 1);
        let src = build_wmts_tile_source(
            "https://wmts.exemplo.org",
            &caps,
            &caps.layers[0],
            None,
            None,
            None,
            SourceCategory::Basemap,
        );
        assert!(src.validate().is_ok());
        assert_eq!(
            src.url_template,
            "https://wmts.exemplo.org/tiles/default/GoogleMapsCompatible/{z}/{y}/{x}.jpg"
        );
    }
}
