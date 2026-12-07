//! Leitura e inspeção de arquivos `KML` e `KMZ` com hierarquia de pastas, estilos,
//! `ExtendedData`, ícones embutidos e `GroundOverlay`.

use crate::{
    ImportError, ImportProgress, ImportResult, ImportStats, default_style, single_layer_result,
};
use geo_types::{Coord, Geometry, GeometryCollection, LineString, MultiPoint, Point, Polygon};
use quick_xml::Reader;
use quick_xml::events::Event;
use rm_core::{
    AttrValue, ColorRgba, Feature, FeatureId, Folder, GroundOverlay, LayerStyle, NodeId, TreeNode,
    TreeNodeKind, VectorLayer,
};
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufReader, Read as _};
use std::path::{Path, PathBuf};

/// Metadados rápidos obtidos na inspeção inicial de um `.kml`/`.kmz`.
#[derive(Debug, Clone)]
pub struct KmlInspection {
    pub path: PathBuf,
    pub name: String,
    pub is_kmz: bool,
    pub embedded_asset_count: usize,
}

/// Link remoto definido por um elemento `KML <NetworkLink>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KmlNetworkLink {
    pub name: String,
    pub href: String,
    pub refresh_interval_secs: u64,
}

/// Extrai definições de `<NetworkLink>` de um documento `KML`.
#[must_use]
pub fn parse_kml_network_links(kml_xml: &str) -> Vec<KmlNetworkLink> {
    let mut reader = Reader::from_str(kml_xml);
    reader.config_mut().trim_text(true);

    let mut links = Vec::new();
    let mut in_network_link = false;
    let mut in_link = false;
    let mut current_tag = String::new();
    let mut name_buf = String::new();
    let mut href_buf = String::new();
    let mut refresh_buf = String::new();
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ev)) => {
                let tag = ev.local_name().as_ref().to_owned();
                if tag.eq_ignore_ascii_case("NetworkLink") {
                    in_network_link = true;
                    in_link = false;
                    name_buf.clear();
                    href_buf.clear();
                    refresh_buf.clear();
                } else if in_network_link
                    && (tag.eq_ignore_ascii_case("Link") || tag.eq_ignore_ascii_case("Url"))
                {
                    in_link = true;
                }
                current_tag = tag;
            }
            Ok(Event::Text(ev)) if in_network_link => {
                let text = ev.xml10_content();
                let trimmed = text.trim();
                if current_tag.eq_ignore_ascii_case("name") && !in_link {
                    name_buf.push_str(trimmed);
                } else if current_tag.eq_ignore_ascii_case("href") && in_link {
                    href_buf.push_str(trimmed);
                } else if current_tag.eq_ignore_ascii_case("refreshInterval") {
                    refresh_buf.push_str(trimmed);
                }
            }
            Ok(Event::CData(ev)) if in_network_link => {
                let text = ev.as_ref();
                let trimmed = text.trim();
                if current_tag.eq_ignore_ascii_case("name") && !in_link {
                    name_buf.push_str(trimmed);
                } else if current_tag.eq_ignore_ascii_case("href") && in_link {
                    href_buf.push_str(trimmed);
                }
            }
            Ok(Event::End(ev)) => {
                let local = ev.local_name();
                let tag = local.as_ref();
                if tag.eq_ignore_ascii_case("Link") || tag.eq_ignore_ascii_case("Url") {
                    in_link = false;
                } else if tag.eq_ignore_ascii_case("NetworkLink") {
                    let href = href_buf.trim().to_owned();
                    if !href.is_empty() {
                        let refresh_interval_secs = refresh_buf
                            .trim()
                            .parse::<f64>()
                            .ok()
                            .filter(|v| v.is_finite() && *v > 0.0)
                            .map_or(0, |v| {
                                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                                {
                                    v.round() as u64
                                }
                            });
                        let name = if name_buf.trim().is_empty() {
                            "NetworkLink".to_owned()
                        } else {
                            name_buf.trim().to_owned()
                        };
                        links.push(KmlNetworkLink {
                            name,
                            href,
                            refresh_interval_secs,
                        });
                    }
                    in_network_link = false;
                }
                current_tag.clear();
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    links
}

/// Opções para importação de `KML`/`KMZ`.
#[derive(Debug, Clone)]
pub struct KmlOptions {
    pub style_index: usize,
    pub layer_name: Option<String>,
}

/// Analisa rapidamente se o arquivo é `KML` ou `KMZ` e quantos ativos embutidos existem.
pub fn inspect_kml_or_kmz(path: &Path) -> Result<KmlInspection, ImportError> {
    if !path.is_file() {
        return Err(ImportError::Kml(format!(
            "Arquivo não encontrado: {}",
            path.display()
        )));
    }
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("KML")
        .to_owned();
    let is_kmz = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("kmz"));

    let embedded_asset_count = if is_kmz {
        let file = File::open(path)?;
        let archive = zip::ZipArchive::new(BufReader::new(file))
            .map_err(|e| ImportError::Kml(format!("Arquivo KMZ inválido: {e}")))?;
        archive
            .file_names()
            .filter(|res| res.as_ref().is_ok_and(|n| is_image_asset_name(n)))
            .count()
    } else {
        0
    };

    Ok(KmlInspection {
        path: path.to_path_buf(),
        name,
        is_kmz,
        embedded_asset_count,
    })
}

/// Importa um arquivo `.kml` ou `.kmz` preservando pastas, estilos, `ExtendedData`,
/// ícones embutidos e `GroundOverlay`.
pub fn import_kml_or_kmz(path: &Path, options: &KmlOptions) -> Result<ImportResult, ImportError> {
    import_kml_or_kmz_with_progress(path, options, None)
}

/// Importa um arquivo `.kml` ou `.kmz` reportando progresso lock-free durante leitura e extração.
pub fn import_kml_or_kmz_with_progress(
    path: &Path,
    options: &KmlOptions,
    progress: Option<&ImportProgress>,
) -> Result<ImportResult, ImportError> {
    let fallback_name = options.layer_name.clone().unwrap_or_else(|| {
        path.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("KML")
            .to_owned()
    });

    let is_kmz = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("kmz"));

    let (kml_text, assets) = if is_kmz {
        extract_kmz(path)?
    } else {
        let bytes = fs::read(path)?;
        (String::from_utf8_lossy(&bytes).into_owned(), HashMap::new())
    };
    let parse_start = if is_kmz { 0.15 } else { 0.05 };
    if let Some(p) = progress {
        p.set_fraction(parse_start);
    }

    let parsed = parse_kml_document(&kml_text, &fallback_name, progress, parse_start, 0.75)?;
    let result = build_import_result(&parsed, &assets, options.style_index, progress, 0.75, 1.0)?;
    if let Some(p) = progress {
        p.finish();
    }
    Ok(result)
}

/// Importa um `KML` ou `KMZ` já carregado em memória (ex.: resposta de `NetworkLink`).
pub fn import_kml_or_kmz_bytes(
    bytes: &[u8],
    options: &KmlOptions,
) -> Result<ImportResult, ImportError> {
    let fallback_name = options
        .layer_name
        .clone()
        .unwrap_or_else(|| "NetworkLink".to_owned());
    let is_zip = bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06");
    let (kml_text, assets) = if is_zip {
        extract_kmz_from_reader(std::io::Cursor::new(bytes))?
    } else {
        (String::from_utf8_lossy(bytes).into_owned(), HashMap::new())
    };
    let parsed = parse_kml_document(&kml_text, &fallback_name, None, 0.0, 1.0)?;
    build_import_result(&parsed, &assets, options.style_index, None, 0.0, 1.0)
}

fn is_image_asset_name(name: &str) -> bool {
    Path::new(name).extension().is_some_and(|ext| {
        ext.eq_ignore_ascii_case("png")
            || ext.eq_ignore_ascii_case("jpg")
            || ext.eq_ignore_ascii_case("jpeg")
            || ext.eq_ignore_ascii_case("gif")
            || ext.eq_ignore_ascii_case("webp")
    })
}

fn normalize_asset_key(raw: &str) -> String {
    raw.trim()
        .replace('\\', "/")
        .trim_start_matches("./")
        .to_owned()
}

fn lookup_asset<'a>(
    assets: &'a HashMap<String, Vec<u8>>,
    href: &str,
) -> Option<(String, &'a [u8])> {
    let norm = normalize_asset_key(href);
    if let Some(bytes) = assets.get(&norm) {
        return Some((norm, bytes.as_slice()));
    }
    let lower = norm.to_ascii_lowercase();
    for (k, v) in assets {
        if k.to_ascii_lowercase() == lower {
            return Some((k.clone(), v.as_slice()));
        }
    }
    let file_name = norm.rsplit('/').next()?;
    for (k, v) in assets {
        if k.rsplit('/')
            .next()
            .is_some_and(|f| f.eq_ignore_ascii_case(file_name))
        {
            return Some((k.clone(), v.as_slice()));
        }
    }
    None
}

fn extract_kmz(path: &Path) -> Result<(String, HashMap<String, Vec<u8>>), ImportError> {
    let file = File::open(path)?;
    extract_kmz_from_reader(BufReader::new(file))
}

fn extract_kmz_from_reader<R: std::io::Read + std::io::Seek>(
    reader: R,
) -> Result<(String, HashMap<String, Vec<u8>>), ImportError> {
    let mut archive = zip::ZipArchive::new(reader)
        .map_err(|e| ImportError::Kml(format!("Falha ao abrir KMZ: {e}")))?;

    let mut root_kml_idx: Option<usize> = None;
    let mut root_depth = usize::MAX;
    let mut asset_indices = Vec::new();

    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| ImportError::Kml(e.to_string()))?;
        if entry.is_dir() {
            continue;
        }
        let Ok(raw_name) = entry.name() else {
            continue;
        };
        let norm = normalize_asset_key(&raw_name);
        if Path::new(&norm)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("kml"))
        {
            let depth = norm.matches('/').count();
            let is_doc_kml = norm.eq_ignore_ascii_case("doc.kml");
            if is_doc_kml || (root_kml_idx.is_none() || depth < root_depth) {
                root_kml_idx = Some(i);
                root_depth = if is_doc_kml { 0 } else { depth };
            }
        } else if is_image_asset_name(&norm) {
            asset_indices.push((i, norm));
        }
    }

    let Some(kml_idx) = root_kml_idx else {
        return Err(ImportError::Kml(
            "Nenhum arquivo .kml encontrado dentro do .kmz.".to_owned(),
        ));
    };

    let mut kml_bytes = Vec::new();
    archive
        .by_index(kml_idx)
        .map_err(|e| ImportError::Kml(e.to_string()))?
        .read_to_end(&mut kml_bytes)?;
    let kml_text = String::from_utf8_lossy(&kml_bytes).into_owned();

    let mut assets = HashMap::new();
    for (idx, key) in asset_indices {
        let mut entry = archive
            .by_index(idx)
            .map_err(|e| ImportError::Kml(e.to_string()))?;
        let mut data = Vec::new();
        entry.read_to_end(&mut data)?;
        assets.insert(key, data);
    }

    Ok((kml_text, assets))
}

// -----------------------------------------------------------------------------
// Estruturas intermediárias KML
// -----------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
struct KmlStyle {
    line_color: Option<ColorRgba>,
    line_width: Option<f32>,
    poly_color: Option<ColorRgba>,
    poly_fill: Option<bool>,
    poly_outline: Option<bool>,
    icon_color: Option<ColorRgba>,
    icon_scale: Option<f32>,
    icon_href: Option<String>,
}

impl KmlStyle {
    fn merged_over(&self, base: &Self) -> Self {
        Self {
            line_color: self.line_color.or(base.line_color),
            line_width: self.line_width.or(base.line_width),
            poly_color: self.poly_color.or(base.poly_color),
            poly_fill: self.poly_fill.or(base.poly_fill),
            poly_outline: self.poly_outline.or(base.poly_outline),
            icon_color: self.icon_color.or(base.icon_color),
            icon_scale: self.icon_scale.or(base.icon_scale),
            icon_href: self.icon_href.clone().or_else(|| base.icon_href.clone()),
        }
    }

    fn to_layer_style(&self, fallback: LayerStyle) -> LayerStyle {
        let mut st = fallback;
        if let Some(c) = self.line_color {
            st.stroke_color = c;
        }
        if let Some(w) = self.line_width {
            st.stroke_width_px = w.clamp(0.5, 16.0);
        }
        if self.poly_outline == Some(false) {
            st.stroke_color = ColorRgba::TRANSPARENT;
        }
        if self.poly_fill == Some(false) {
            st.fill_color = ColorRgba::TRANSPARENT;
        } else if let Some(c) = self.poly_color {
            st.fill_color = c;
        }
        if let Some(c) = self.icon_color {
            st.point_color = c;
        }
        if let Some(scale) = self.icon_scale {
            st.point_radius_px = (6.0 * scale).clamp(2.5, 22.0);
        }
        st
    }
}

#[derive(Debug, Clone)]
struct ParsedPlacemark {
    name: String,
    description: String,
    style_url: Option<String>,
    inline_style: Option<KmlStyle>,
    attributes: BTreeMap<String, AttrValue>,
    geometry: Option<Geometry<f64>>,
}

#[derive(Debug, Clone)]
struct ParsedGroundOverlay {
    name: String,
    description: String,
    href: String,
    opacity: f32,
    north: f64,
    south: f64,
    east: f64,
    west: f64,
    rotation_deg: f64,
}

#[derive(Debug, Clone)]
struct ParsedContainer {
    name: String,
    visible: bool,
    children: Vec<Self>,
    placemarks: Vec<ParsedPlacemark>,
    overlays: Vec<ParsedGroundOverlay>,
}

impl ParsedContainer {
    fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            visible: true,
            children: Vec::new(),
            placemarks: Vec::new(),
            overlays: Vec::new(),
        }
    }
}

struct ParsedKml {
    root: ParsedContainer,
    styles: HashMap<String, KmlStyle>,
    style_maps: HashMap<String, String>,
    skipped_count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveStyleSection {
    None,
    LineStyle,
    PolyStyle,
    IconStyle,
}

struct ParserState {
    styles: HashMap<String, KmlStyle>,
    style_maps: HashMap<String, String>,
    container_stack: Vec<ParsedContainer>,
    current_placemark: Option<ParsedPlacemark>,
    current_overlay: Option<ParsedGroundOverlay>,
    current_style: Option<(Option<String>, KmlStyle)>,
    style_section: ActiveStyleSection,
    style_map_id: Option<String>,
    style_map_pair_key: Option<String>,
    style_map_pair_url: Option<String>,
    extended_data_name: Option<String>,
    geom_stack: Vec<GeomBuilder>,
    in_outer_boundary: bool,
    in_inner_boundary: bool,
    in_lat_lon_box: bool,
    text_buf: String,
    tag_stack: Vec<String>,
    skipped_count: usize,
}

#[derive(Debug, Clone)]
enum GeomBuilder {
    Point(Vec<Coord<f64>>),
    LineString(Vec<Coord<f64>>),
    Polygon {
        outer: Vec<Coord<f64>>,
        inners: Vec<Vec<Coord<f64>>>,
    },
    Multi(Vec<Geometry<f64>>),
}

impl ParserState {
    fn new(root_name: String) -> Self {
        Self {
            styles: HashMap::new(),
            style_maps: HashMap::new(),
            container_stack: vec![ParsedContainer::new(root_name)],
            current_placemark: None,
            current_overlay: None,
            current_style: None,
            style_section: ActiveStyleSection::None,
            style_map_id: None,
            style_map_pair_key: None,
            style_map_pair_url: None,
            extended_data_name: None,
            geom_stack: Vec::new(),
            in_outer_boundary: false,
            in_inner_boundary: false,
            in_lat_lon_box: false,
            text_buf: String::new(),
            tag_stack: Vec::new(),
            skipped_count: 0,
        }
    }

    fn parent_tag(&self, offset_from_top: usize) -> Option<&str> {
        let len = self.tag_stack.len();
        len.checked_sub(1 + offset_from_top)
            .and_then(|i| self.tag_stack.get(i))
            .map(String::as_str)
    }

    fn handle_start(&mut self, tag: &str, attrs: &[(String, String)], empty: bool) {
        self.tag_stack.push(tag.to_owned());
        self.text_buf.clear();

        match tag {
            "Document" | "Folder" => {
                // Só abre novo contêiner se já não estivermos em um Document raiz vazio no topo sem nome definido,
                // ou sempre empilha para Folder e Document aninhado.
                if tag == "Folder" || self.tag_stack.iter().filter(|t| *t == "Document").count() > 1
                {
                    self.container_stack.push(ParsedContainer::new(tag));
                }
            }
            "Placemark" => {
                self.current_placemark = Some(ParsedPlacemark {
                    name: String::new(),
                    description: String::new(),
                    style_url: None,
                    inline_style: None,
                    attributes: BTreeMap::new(),
                    geometry: None,
                });
            }
            "GroundOverlay" => {
                self.current_overlay = Some(ParsedGroundOverlay {
                    name: "Sobreposição".to_owned(),
                    description: String::new(),
                    href: String::new(),
                    opacity: 1.0,
                    north: 0.0,
                    south: 0.0,
                    east: 0.0,
                    west: 0.0,
                    rotation_deg: 0.0,
                });
            }
            "Style" => {
                let id = attrs
                    .iter()
                    .find(|(k, _)| k == "id")
                    .map(|(_, v)| v.clone());
                self.current_style = Some((id, KmlStyle::default()));
                self.style_section = ActiveStyleSection::None;
            }
            "LineStyle" => self.style_section = ActiveStyleSection::LineStyle,
            "PolyStyle" => self.style_section = ActiveStyleSection::PolyStyle,
            "IconStyle" => self.style_section = ActiveStyleSection::IconStyle,
            "StyleMap" => {
                self.style_map_id = attrs
                    .iter()
                    .find(|(k, _)| k == "id")
                    .map(|(_, v)| v.clone());
            }
            "Pair" if self.style_map_id.is_some() => {
                self.style_map_pair_key = None;
                self.style_map_pair_url = None;
            }
            "Data" | "SimpleData" => {
                self.extended_data_name = attrs
                    .iter()
                    .find(|(k, _)| k == "name")
                    .map(|(_, v)| v.clone());
            }
            "Point" if self.current_placemark.is_some() => {
                self.geom_stack.push(GeomBuilder::Point(Vec::new()));
            }
            "LineString" if self.current_placemark.is_some() => {
                self.geom_stack.push(GeomBuilder::LineString(Vec::new()));
            }
            "Polygon" if self.current_placemark.is_some() => {
                self.geom_stack.push(GeomBuilder::Polygon {
                    outer: Vec::new(),
                    inners: Vec::new(),
                });
            }
            "MultiGeometry" if self.current_placemark.is_some() => {
                self.geom_stack.push(GeomBuilder::Multi(Vec::new()));
            }
            "outerBoundaryIs" => self.in_outer_boundary = true,
            "innerBoundaryIs" => self.in_inner_boundary = true,
            "LatLonBox" => self.in_lat_lon_box = true,
            _ => {}
        }

        if empty {
            self.handle_end(tag);
        }
    }

    fn handle_end(&mut self, tag: &str) {
        let text = self.text_buf.trim().to_owned();
        let parent = self.parent_tag(1).map(str::to_owned);

        match tag {
            "name" | "description" | "visibility" => {
                self.handle_metadata_end(tag, &text, parent.as_deref());
            }
            "styleUrl" | "key" | "Pair" | "StyleMap" | "color" | "width" | "fill" | "outline"
            | "scale" | "href" | "LineStyle" | "PolyStyle" | "IconStyle" | "Style" => {
                self.handle_style_end(tag, &text);
            }
            "value" | "SimpleData" => {
                if let (Some(pm), Some(key)) =
                    (&mut self.current_placemark, self.extended_data_name.take())
                {
                    pm.attributes.insert(key, parse_kml_attr(&text));
                }
            }
            "Data" => self.extended_data_name = None,
            "coordinates" | "outerBoundaryIs" | "innerBoundaryIs" | "Point" | "LineString"
            | "Polygon" | "MultiGeometry" | "north" | "south" | "east" | "west" | "rotation"
            | "LatLonBox" => self.handle_geom_end(tag, &text),
            "Placemark" => {
                if let Some(pm) = self.current_placemark.take() {
                    if pm.geometry.is_some() {
                        if let Some(top) = self.container_stack.last_mut() {
                            top.placemarks.push(pm);
                        }
                    } else {
                        self.skipped_count += 1;
                    }
                }
            }
            "GroundOverlay" => {
                if let Some(ov) = self.current_overlay.take()
                    && ov.north > ov.south
                    && ov.east > ov.west
                    && let Some(top) = self.container_stack.last_mut()
                {
                    top.overlays.push(ov);
                }
            }
            "Folder" | "Document" => self.handle_container_end(tag),
            _ => {}
        }

        let _ = self.tag_stack.pop();
        self.text_buf.clear();
    }

    fn handle_metadata_end(&mut self, tag: &str, text: &str, parent: Option<&str>) {
        match tag {
            "name" => {
                if let Some(pm) = &mut self.current_placemark {
                    text.clone_into(&mut pm.name);
                } else if let Some(ov) = &mut self.current_overlay {
                    if !text.is_empty() {
                        text.clone_into(&mut ov.name);
                    }
                } else if matches!(parent, Some("Folder" | "Document"))
                    && let Some(top) = self.container_stack.last_mut()
                    && !text.is_empty()
                {
                    text.clone_into(&mut top.name);
                }
            }
            "description" => {
                if let Some(pm) = &mut self.current_placemark {
                    text.clone_into(&mut pm.description);
                } else if let Some(ov) = &mut self.current_overlay {
                    text.clone_into(&mut ov.description);
                }
            }
            "visibility" => {
                if matches!(parent, Some("Folder" | "Document"))
                    && let Some(top) = self.container_stack.last_mut()
                {
                    top.visible = text != "0";
                }
            }
            _ => {}
        }
    }

    fn handle_style_end(&mut self, tag: &str, text: &str) {
        match tag {
            "styleUrl" => {
                let norm = text.trim_start_matches('#').to_owned();
                if self.style_map_id.is_some() {
                    self.style_map_pair_url = Some(norm);
                } else if let Some(pm) = &mut self.current_placemark {
                    pm.style_url = Some(norm);
                }
            }
            "key" if self.style_map_id.is_some() => {
                self.style_map_pair_key = Some(text.to_owned());
            }
            "Pair" if self.style_map_id.is_some() => {
                if self.style_map_pair_key.as_deref() == Some("normal")
                    && let (Some(id), Some(url)) = (&self.style_map_id, &self.style_map_pair_url)
                {
                    self.style_maps.insert(id.clone(), url.clone());
                }
                self.style_map_pair_key = None;
                self.style_map_pair_url = None;
            }
            "StyleMap" => self.style_map_id = None,
            "color" => {
                if let Some(rgba) = parse_kml_aabbggrr(text) {
                    if let Some((_, st)) = &mut self.current_style {
                        match self.style_section {
                            ActiveStyleSection::LineStyle => st.line_color = Some(rgba),
                            ActiveStyleSection::PolyStyle => st.poly_color = Some(rgba),
                            ActiveStyleSection::IconStyle => st.icon_color = Some(rgba),
                            ActiveStyleSection::None => {}
                        }
                    } else if let Some(ov) = &mut self.current_overlay {
                        ov.opacity = f32::from(rgba.0[3]) / 255.0;
                    }
                }
            }
            "width" => {
                if self.style_section == ActiveStyleSection::LineStyle
                    && let Some((_, st)) = &mut self.current_style
                    && let Ok(w) = text.parse::<f32>()
                {
                    st.line_width = Some(w);
                }
            }
            "fill" => {
                if self.style_section == ActiveStyleSection::PolyStyle
                    && let Some((_, st)) = &mut self.current_style
                {
                    st.poly_fill = Some(text != "0");
                }
            }
            "outline" => {
                if self.style_section == ActiveStyleSection::PolyStyle
                    && let Some((_, st)) = &mut self.current_style
                {
                    st.poly_outline = Some(text != "0");
                }
            }
            "scale" => {
                if self.style_section == ActiveStyleSection::IconStyle
                    && let Some((_, st)) = &mut self.current_style
                    && let Ok(s) = text.parse::<f32>()
                {
                    st.icon_scale = Some(s);
                }
            }
            "href" => {
                if self.style_section == ActiveStyleSection::IconStyle
                    && let Some((_, st)) = &mut self.current_style
                    && !text.is_empty()
                {
                    st.icon_href = Some(normalize_asset_key(text));
                } else if let Some(ov) = &mut self.current_overlay
                    && !text.is_empty()
                {
                    ov.href = normalize_asset_key(text);
                }
            }
            "LineStyle" | "PolyStyle" | "IconStyle" => {
                self.style_section = ActiveStyleSection::None;
            }
            "Style" => {
                if let Some((id_opt, st)) = self.current_style.take() {
                    if let Some(pm) = &mut self.current_placemark {
                        pm.inline_style = Some(st);
                    } else if let Some(id) = id_opt {
                        self.styles.insert(id, st);
                    }
                }
                self.style_section = ActiveStyleSection::None;
            }
            _ => {}
        }
    }

    fn handle_geom_end(&mut self, tag: &str, text: &str) {
        match tag {
            "coordinates" => {
                let coords = parse_kml_coordinates(text);
                if let Some(top) = self.geom_stack.last_mut() {
                    match top {
                        GeomBuilder::Point(dst) | GeomBuilder::LineString(dst) => {
                            *dst = coords;
                        }
                        GeomBuilder::Polygon { outer, inners } => {
                            if self.in_inner_boundary {
                                inners.push(coords);
                            } else {
                                *outer = coords;
                            }
                        }
                        GeomBuilder::Multi(_) => {}
                    }
                }
            }
            "outerBoundaryIs" => self.in_outer_boundary = false,
            "innerBoundaryIs" => self.in_inner_boundary = false,
            "Point" | "LineString" | "Polygon" | "MultiGeometry" => {
                if let Some(builder) = self.geom_stack.pop()
                    && let Some(geom) = finish_geom_builder(builder)
                {
                    if let Some(GeomBuilder::Multi(items)) = self.geom_stack.last_mut() {
                        items.push(geom);
                    } else if let Some(pm) = &mut self.current_placemark {
                        pm.geometry = Some(geom);
                    }
                }
            }
            "north" | "south" | "east" | "west" | "rotation" if self.in_lat_lon_box => {
                if let Some(ov) = &mut self.current_overlay
                    && let Ok(val) = text.parse::<f64>()
                {
                    match tag {
                        "north" => ov.north = val,
                        "south" => ov.south = val,
                        "east" => ov.east = val,
                        "west" => ov.west = val,
                        "rotation" => ov.rotation_deg = val,
                        _ => {}
                    }
                }
            }
            "LatLonBox" => self.in_lat_lon_box = false,
            _ => {}
        }
    }

    fn handle_container_end(&mut self, tag: &str) {
        let should_pop = if tag == "Folder" {
            self.container_stack.len() > 1
        } else {
            let doc_depth = self.tag_stack.iter().filter(|t| *t == "Document").count();
            doc_depth > 1 && self.container_stack.len() > 1
        };
        if should_pop
            && let Some(finished) = self.container_stack.pop()
            && let Some(parent_c) = self.container_stack.last_mut()
        {
            parent_c.children.push(finished);
        }
    }
}

fn parse_kml_document(
    xml: &str,
    fallback_name: &str,
    progress: Option<&ImportProgress>,
    range_start: f32,
    range_end: f32,
) -> Result<ParsedKml, ImportError> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);

    let total_bytes = xml.len();
    let mut state = ParserState::new(fallback_name.to_owned());
    let mut event_count = 0usize;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let tag = e.local_name().as_ref().to_owned();
                let attrs = collect_attrs(&e);
                state.handle_start(&tag, &attrs, false);
            }
            Ok(Event::Empty(e)) => {
                let tag = e.local_name().as_ref().to_owned();
                let attrs = collect_attrs(&e);
                state.handle_start(&tag, &attrs, true);
            }
            Ok(Event::End(e)) => {
                let tag = e.local_name().as_ref().to_owned();
                state.handle_end(&tag);
                event_count += 1;
                if let Some(p) = progress
                    && total_bytes > 0
                    && (total_bytes <= 64 * 1024 || event_count.trailing_zeros() >= 5)
                {
                    let pos = usize::try_from(reader.buffer_position()).unwrap_or(total_bytes);
                    p.set_range_step(pos, total_bytes, range_start, range_end);
                }
            }
            Ok(Event::Text(t)) => {
                state.text_buf.push_str(&t.xml10_content());
            }
            Ok(Event::CData(c)) => {
                state.text_buf.push_str(&c.into_inner());
            }
            Ok(Event::GeneralRef(r)) => {
                if let Ok(Some(ch)) = r.resolve_char_ref() {
                    state.text_buf.push(ch);
                } else {
                    match r.as_ref() {
                        "lt" => state.text_buf.push('<'),
                        "gt" => state.text_buf.push('>'),
                        "amp" => state.text_buf.push('&'),
                        "quot" => state.text_buf.push('"'),
                        "apos" => state.text_buf.push('\''),
                        _ => {}
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(err) => {
                return Err(ImportError::Kml(format!("XML inválido: {err}")));
            }
            _ => {}
        }
    }

    let root = state
        .container_stack
        .pop()
        .unwrap_or_else(|| ParsedContainer::new(fallback_name));
    Ok(ParsedKml {
        root,
        styles: state.styles,
        style_maps: state.style_maps,
        skipped_count: state.skipped_count,
    })
}

fn collect_attrs(e: &quick_xml::events::BytesStart<'_>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for attr in e.attributes().flatten() {
        let k = attr.key.local_name().as_ref().to_owned();
        if let Ok(v) = attr.normalized_value(quick_xml::XmlVersion::Implicit1_0) {
            out.push((k, v.into_owned()));
        }
    }
    out
}

/// Converte cor `KML` no formato `AABBGGRR` (8 hex dígitos) para `ColorRgba` `[r, g, b, a]`.
#[must_use]
pub fn parse_kml_aabbggrr(raw: &str) -> Option<ColorRgba> {
    let hex = raw.trim().trim_start_matches('#');
    if hex.len() != 8 {
        return None;
    }
    let a = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let b = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let g = u8::from_str_radix(&hex[4..6], 16).ok()?;
    let r = u8::from_str_radix(&hex[6..8], 16).ok()?;
    Some(ColorRgba::from_rgba(r, g, b, a))
}

fn parse_kml_attr(raw: &str) -> AttrValue {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return AttrValue::Null;
    }
    if let Ok(i) = trimmed.parse::<i64>() {
        return AttrValue::Int(i);
    }
    if let Ok(f) = trimmed.parse::<f64>()
        && f.is_finite()
    {
        return AttrValue::Float(f);
    }
    AttrValue::Text(trimmed.to_owned())
}

fn parse_kml_coordinates(raw: &str) -> Vec<Coord<f64>> {
    raw.split_whitespace()
        .filter_map(|tuple| {
            let mut parts = tuple.split(',');
            let x = parts.next()?.trim().parse::<f64>().ok()?;
            let y = parts.next()?.trim().parse::<f64>().ok()?;
            (x.is_finite() && y.is_finite()).then_some(Coord { x, y })
        })
        .collect()
}

fn ensure_closed_ring(mut coords: Vec<Coord<f64>>) -> Vec<Coord<f64>> {
    if let (Some(first), Some(last)) = (coords.first().copied(), coords.last().copied())
        && ((first.x - last.x).abs() > 1e-12 || (first.y - last.y).abs() > 1e-12)
    {
        coords.push(first);
    }
    coords
}

fn finish_geom_builder(builder: GeomBuilder) -> Option<Geometry<f64>> {
    match builder {
        GeomBuilder::Point(coords) => coords.first().map(|&c| Geometry::Point(Point::from(c))),
        GeomBuilder::LineString(coords) => {
            (coords.len() >= 2).then(|| Geometry::LineString(LineString::new(coords)))
        }
        GeomBuilder::Polygon { outer, inners } => {
            if outer.len() < 3 {
                return None;
            }
            let ext = LineString::new(ensure_closed_ring(outer));
            let holes = inners
                .into_iter()
                .filter(|r| r.len() >= 3)
                .map(|r| LineString::new(ensure_closed_ring(r)))
                .collect();
            Some(Geometry::Polygon(Polygon::new(ext, holes)))
        }
        GeomBuilder::Multi(items) => {
            if items.is_empty() {
                None
            } else if items.len() == 1 {
                items.into_iter().next()
            } else if items.iter().all(|g| matches!(g, Geometry::Point(_))) {
                let pts = items
                    .into_iter()
                    .filter_map(|g| match g {
                        Geometry::Point(p) => Some(p),
                        _ => None,
                    })
                    .collect();
                Some(Geometry::MultiPoint(MultiPoint::new(pts)))
            } else {
                Some(Geometry::GeometryCollection(GeometryCollection::new_from(
                    items,
                )))
            }
        }
    }
}

// -----------------------------------------------------------------------------
// Montagem da árvore de pastas/camadas rm_core
// -----------------------------------------------------------------------------

fn resolve_kml_style(parsed: &ParsedKml, pm: &ParsedPlacemark) -> Option<KmlStyle> {
    let mut base = None;
    if let Some(url) = &pm.style_url {
        let target_id = parsed.style_maps.get(url).unwrap_or(url);
        base = parsed.styles.get(target_id).cloned();
    }
    match (base, &pm.inline_style) {
        (None, None) => None,
        (Some(b), None) => Some(b),
        (None, Some(i)) => Some(i.clone()),
        (Some(b), Some(i)) => Some(i.merged_over(&b)),
    }
}

fn count_container_items(container: &ParsedContainer) -> usize {
    let own = container.placemarks.len() + container.overlays.len();
    let sub: usize = container.children.iter().map(count_container_items).sum();
    own + sub
}

struct BuildProgress<'a> {
    progress: Option<&'a ImportProgress>,
    done: usize,
    total: usize,
    start: f32,
    end: f32,
}

impl BuildProgress<'_> {
    fn advance(&mut self) {
        self.done += 1;
        if let Some(p) = self.progress
            && self.total > 0
            && (self.total <= 1024 || self.done.trailing_zeros() >= 6 || self.done >= self.total)
        {
            p.set_range_step(self.done, self.total, self.start, self.end);
        }
    }
}

fn build_import_result(
    parsed: &ParsedKml,
    assets: &HashMap<String, Vec<u8>>,
    base_style_idx: usize,
    progress: Option<&ImportProgress>,
    range_start: f32,
    range_end: f32,
) -> Result<ImportResult, ImportError> {
    let mut nodes = Vec::new();
    let mut layers = Vec::new();
    let mut style_counter = base_style_idx;
    let mut bp = BuildProgress {
        progress,
        done: 0,
        total: count_container_items(&parsed.root),
        start: range_start,
        end: range_end,
    };

    let has_subfolders = !parsed.root.children.is_empty();
    if !has_subfolders {
        let layer = container_to_layer(&parsed.root, parsed, assets, &mut style_counter, &mut bp);
        if layer.features.is_empty() && layer.ground_overlays.is_empty() {
            return Err(ImportError::EmptyResult);
        }
        return Ok(single_layer_result(
            layer,
            Vec::new(),
            parsed.skipped_count,
            "EPSG:4326 — WGS 84 (KML)".to_owned(),
        ));
    }

    let root_node = materialize_container(
        &parsed.root,
        None,
        parsed,
        assets,
        &mut style_counter,
        &mut nodes,
        &mut layers,
        &mut bp,
    );

    let feature_count: usize = layers.iter().map(|l| l.features.len()).sum();
    if feature_count == 0 {
        return Err(ImportError::EmptyResult);
    }
    let layer_count = layers.len();

    Ok(ImportResult {
        root_node,
        nodes,
        layers,
        warnings: Vec::new(),
        stats: ImportStats {
            feature_count,
            layer_count,
            skipped_count: parsed.skipped_count,
            source_crs_label: "EPSG:4326 — WGS 84 (KML)".to_owned(),
        },
    })
}

#[allow(clippy::too_many_arguments)]
fn materialize_container(
    container: &ParsedContainer,
    parent: Option<NodeId>,
    parsed: &ParsedKml,
    assets: &HashMap<String, Vec<u8>>,
    style_counter: &mut usize,
    nodes: &mut Vec<TreeNode>,
    layers: &mut Vec<VectorLayer>,
    bp: &mut BuildProgress<'_>,
) -> NodeId {
    let folder_id = NodeId::new();
    let mut child_ids = Vec::new();

    if !container.placemarks.is_empty() || !container.overlays.is_empty() {
        let layer = container_to_layer(container, parsed, assets, style_counter, bp);
        let layer_node = NodeId::new();
        child_ids.push(layer_node);
        nodes.push(TreeNode {
            id: layer_node,
            parent: Some(folder_id),
            kind: TreeNodeKind::Layer(layer.id),
        });
        layers.push(layer);
    }

    for sub in &container.children {
        let sub_id = if sub.children.is_empty() {
            if sub.placemarks.is_empty() && sub.overlays.is_empty() {
                continue;
            }
            let mut layer = container_to_layer(sub, parsed, assets, style_counter, bp);
            layer.visible = sub.visible;
            let lnode = NodeId::new();
            nodes.push(TreeNode {
                id: lnode,
                parent: Some(folder_id),
                kind: TreeNodeKind::Layer(layer.id),
            });
            layers.push(layer);
            lnode
        } else {
            materialize_container(
                sub,
                Some(folder_id),
                parsed,
                assets,
                style_counter,
                nodes,
                layers,
                bp,
            )
        };
        child_ids.push(sub_id);
    }

    nodes.push(TreeNode {
        id: folder_id,
        parent,
        kind: TreeNodeKind::Folder(Folder {
            id: folder_id,
            name: container.name.clone(),
            visible: container.visible,
            expanded: true,
            children: child_ids,
        }),
    });

    folder_id
}

fn container_to_layer(
    container: &ParsedContainer,
    parsed: &ParsedKml,
    assets: &HashMap<String, Vec<u8>>,
    style_counter: &mut usize,
    bp: &mut BuildProgress<'_>,
) -> VectorLayer {
    let fallback_style = default_style(*style_counter);
    *style_counter += 1;

    let mut layer = VectorLayer::new_empty(container.name.clone(), fallback_style);
    layer.visible = container.visible;

    let mut adopted_layer_style = false;
    for (idx, pm) in container.placemarks.iter().enumerate() {
        bp.advance();
        let Some(geometry) = pm.geometry.clone() else {
            continue;
        };
        let resolved_kml_style = resolve_kml_style(parsed, pm);
        let style_override = resolved_kml_style
            .as_ref()
            .map(|st| st.to_layer_style(fallback_style));
        if !adopted_layer_style && let Some(first_style) = style_override {
            layer.style = first_style;
            adopted_layer_style = true;
        }

        let icon_href = resolved_kml_style
            .as_ref()
            .and_then(|st| st.icon_href.as_ref())
            .map(|href| {
                if let Some((key, bytes)) = lookup_asset(assets, href) {
                    layer.embedded_icons.insert(key.clone(), bytes.to_vec());
                    key
                } else {
                    href.clone()
                }
            });

        let name = if pm.name.trim().is_empty() {
            format!("{} {}", container.name, idx + 1)
        } else {
            pm.name.clone()
        };

        layer.features.push(Feature {
            id: FeatureId::new(),
            name,
            description: pm.description.clone(),
            geometry,
            attributes: pm.attributes.clone(),
            style_override,
            icon_href,
            label_override: None,
        });
    }

    for ov in &container.overlays {
        bp.advance();
        let image_bytes = lookup_asset(assets, &ov.href).map(|(_, b)| b.to_vec());
        let resolved_href =
            lookup_asset(assets, &ov.href).map_or_else(|| ov.href.clone(), |(k, _)| k);

        let poly = rotated_bbox_polygon(ov.west, ov.south, ov.east, ov.north, ov.rotation_deg);
        let mut attrs = BTreeMap::new();
        attrs.insert(
            "tipo".to_owned(),
            AttrValue::Text("GroundOverlay".to_owned()),
        );
        attrs.insert("href".to_owned(), AttrValue::Text(resolved_href.clone()));

        layer.features.push(Feature {
            id: FeatureId::new(),
            name: ov.name.clone(),
            description: ov.description.clone(),
            geometry: Geometry::Polygon(poly),
            attributes: attrs,
            style_override: None,
            label_override: None,
            icon_href: None,
        });

        layer.ground_overlays.push(GroundOverlay {
            name: ov.name.clone(),
            description: ov.description.clone(),
            north: ov.north,
            south: ov.south,
            east: ov.east,
            west: ov.west,
            rotation_deg: ov.rotation_deg,
            href: resolved_href,
            opacity: ov.opacity,
            image_bytes,
        });
    }

    layer
}

fn rotated_bbox_polygon(
    west: f64,
    south: f64,
    east: f64,
    north: f64,
    rotation_deg: f64,
) -> Polygon<f64> {
    let cx = f64::midpoint(west, east);
    let cy = f64::midpoint(south, north);
    let corners = [
        Coord { x: west, y: north },
        Coord { x: east, y: north },
        Coord { x: east, y: south },
        Coord { x: west, y: south },
    ];
    let rad = rotation_deg.to_radians();
    let (sin_r, cos_r) = rad.sin_cos();

    let mut ring: Vec<Coord<f64>> = corners
        .into_iter()
        .map(|c| {
            if rotation_deg.abs() < 1e-9 {
                c
            } else {
                let dx = c.x - cx;
                let dy = c.y - cy;
                Coord {
                    x: cx + dx * cos_r - dy * sin_r,
                    y: cy + dx * sin_r + dy * cos_r,
                }
            }
        })
        .collect();
    ring.push(ring[0]);
    Polygon::new(LineString::new(ring), Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parseia_network_link_com_intervalo_e_href() {
        let kml = r#"<?xml version="1.0" encoding="UTF-8"?>
<kml xmlns="http://www.opengis.net/kml/2.2">
  <Document>
    <NetworkLink>
      <name>Focos de Calor</name>
      <Link>
        <href>https://exemplo.org/focos.kml</href>
        <refreshMode>onInterval</refreshMode>
        <refreshInterval>120</refreshInterval>
      </Link>
    </NetworkLink>
    <NetworkLink>
      <name>Sem Intervalo</name>
      <Url>
        <href>https://exemplo.org/layer.kmz</href>
      </Url>
    </NetworkLink>
  </Document>
</kml>"#;
        let links = parse_kml_network_links(kml);
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].name, "Focos de Calor");
        assert_eq!(links[0].href, "https://exemplo.org/focos.kml");
        assert_eq!(links[0].refresh_interval_secs, 120);
        assert_eq!(links[1].name, "Sem Intervalo");
        assert_eq!(links[1].href, "https://exemplo.org/layer.kmz");
        assert_eq!(links[1].refresh_interval_secs, 0);
    }
}
