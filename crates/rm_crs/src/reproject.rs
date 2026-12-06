//! Reprojeção cartográfica (`proj4rs` + códigos `EPSG`) e interpretação de arquivos `.prj` (`WKT`).

use crate::LonLat;
use geo_types::{Coord, Geometry, Line, LineString, Polygon, Rect, Triangle};
use proj4rs::Proj;
use std::fmt::Write as _;
use thiserror::Error;

/// Erros de identificação ou transformação entre sistemas de referência de coordenadas (`SRC`).
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum CrsError {
    #[error("Código EPSG:{0} não encontrado na base de projeções.")]
    UnknownEpsg(u16),
    #[error("Definição de projeção inválida: {0}")]
    InvalidProj4(String),
    #[error("Falha ao transformar coordenada: {0}")]
    TransformFailed(String),
}

/// Especificação de um sistema de referência de coordenadas (`SRC`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum CrsSpec {
    Epsg(u16),
    Proj4(String),
}

impl CrsSpec {
    /// Retorna o `SRC` padrão de armazenamento interno (`WGS 84`, `EPSG:4326`).
    #[must_use]
    pub const fn wgs84() -> Self {
        Self::Epsg(4326)
    }

    /// Rótulo legível para exibição ao usuário.
    #[must_use]
    pub fn display_label(&self) -> String {
        match self {
            Self::Epsg(code) => {
                if let Some(preset) = COMMON_CRS_PRESETS.iter().find(|p| p.epsg == *code) {
                    preset.name.to_owned()
                } else {
                    format!("EPSG:{code}")
                }
            }
            Self::Proj4(def) => {
                let trimmed = def.trim();
                if trimmed.len() > 48 {
                    format!("Proj4 ({}…)", &trimmed[..48])
                } else {
                    format!("Proj4 ({trimmed})")
                }
            }
        }
    }

    /// Converte esta especificação para uma string `PROJ.4` compatível com `proj4rs`.
    pub fn to_proj4(&self) -> Result<String, CrsError> {
        match self {
            Self::Epsg(code) => lookup_epsg(*code).ok_or(CrsError::UnknownEpsg(*code)),
            Self::Proj4(def) => {
                if def.trim().is_empty() {
                    return Err(CrsError::InvalidProj4("definição vazia".to_owned()));
                }
                Ok(def.clone())
            }
        }
    }
}

/// `SRC` detectado automaticamente a partir de `.prj`, `GPKG` ou metadados.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedCrs {
    pub spec: CrsSpec,
    pub label: String,
}

/// Entrada pré-configurada para seletores de `SRC` na interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CrsPreset {
    pub epsg: u16,
    pub name: &'static str,
}

/// Presets mais comuns no Brasil e em fluxos `SIGEF`/`CAR`/`IBGE` + globais.
pub const COMMON_CRS_PRESETS: &[CrsPreset] = &[
    CrsPreset {
        epsg: 4326,
        name: "EPSG:4326 — WGS 84 (Geográfico)",
    },
    CrsPreset {
        epsg: 4674,
        name: "EPSG:4674 — SIRGAS 2000 (Geográfico — IBGE/SIGEF/CAR)",
    },
    CrsPreset {
        epsg: 31978,
        name: "EPSG:31978 — SIRGAS 2000 / UTM zona 18S",
    },
    CrsPreset {
        epsg: 31979,
        name: "EPSG:31979 — SIRGAS 2000 / UTM zona 19S",
    },
    CrsPreset {
        epsg: 31980,
        name: "EPSG:31980 — SIRGAS 2000 / UTM zona 20S",
    },
    CrsPreset {
        epsg: 31981,
        name: "EPSG:31981 — SIRGAS 2000 / UTM zona 21S",
    },
    CrsPreset {
        epsg: 31982,
        name: "EPSG:31982 — SIRGAS 2000 / UTM zona 22S",
    },
    CrsPreset {
        epsg: 31983,
        name: "EPSG:31983 — SIRGAS 2000 / UTM zona 23S",
    },
    CrsPreset {
        epsg: 31984,
        name: "EPSG:31984 — SIRGAS 2000 / UTM zona 24S",
    },
    CrsPreset {
        epsg: 31985,
        name: "EPSG:31985 — SIRGAS 2000 / UTM zona 25S",
    },
    CrsPreset {
        epsg: 3857,
        name: "EPSG:3857 — Web Mercator (Pseudo-Mercator)",
    },
    CrsPreset {
        epsg: 4618,
        name: "EPSG:4618 — SAD69 (Geográfico)",
    },
    CrsPreset {
        epsg: 29188,
        name: "EPSG:29188 — SAD69 / UTM zona 18S",
    },
    CrsPreset {
        epsg: 29189,
        name: "EPSG:29189 — SAD69 / UTM zona 19S",
    },
    CrsPreset {
        epsg: 29190,
        name: "EPSG:29190 — SAD69 / UTM zona 20S",
    },
    CrsPreset {
        epsg: 29191,
        name: "EPSG:29191 — SAD69 / UTM zona 21S",
    },
    CrsPreset {
        epsg: 29192,
        name: "EPSG:29192 — SAD69 / UTM zona 22S",
    },
    CrsPreset {
        epsg: 29193,
        name: "EPSG:29193 — SAD69 / UTM zona 23S",
    },
    CrsPreset {
        epsg: 29194,
        name: "EPSG:29194 — SAD69 / UTM zona 24S",
    },
    CrsPreset {
        epsg: 29195,
        name: "EPSG:29195 — SAD69 / UTM zona 25S",
    },
    CrsPreset {
        epsg: 32718,
        name: "EPSG:32718 — WGS 84 / UTM zona 18S",
    },
    CrsPreset {
        epsg: 32719,
        name: "EPSG:32719 — WGS 84 / UTM zona 19S",
    },
    CrsPreset {
        epsg: 32720,
        name: "EPSG:32720 — WGS 84 / UTM zona 20S",
    },
    CrsPreset {
        epsg: 32721,
        name: "EPSG:32721 — WGS 84 / UTM zona 21S",
    },
    CrsPreset {
        epsg: 32722,
        name: "EPSG:32722 — WGS 84 / UTM zona 22S",
    },
    CrsPreset {
        epsg: 32723,
        name: "EPSG:32723 — WGS 84 / UTM zona 23S",
    },
    CrsPreset {
        epsg: 32724,
        name: "EPSG:32724 — WGS 84 / UTM zona 24S",
    },
    CrsPreset {
        epsg: 32725,
        name: "EPSG:32725 — WGS 84 / UTM zona 25S",
    },
];

/// Resolve um código `EPSG` para sua definição `PROJ.4`.
#[must_use]
pub fn lookup_epsg(code: u16) -> Option<String> {
    // Parâmetros oficiais IBGE (3 parâmetros) para SAD69 antes do catálogo genérico.
    if code == 4618 {
        return Some(
            "+proj=longlat +ellps=aust_SA +towgs84=-67.35,3.88,-38.22,0,0,0,0 +no_defs".to_owned(),
        );
    }
    if (29188..=29195).contains(&code) {
        let zone = code - 29170;
        return Some(format!(
            "+proj=utm +zone={zone} +south +ellps=aust_SA +towgs84=-67.35,3.88,-38.22,0,0,0,0 +units=m +no_defs"
        ));
    }
    if (29168..=29172).contains(&code) {
        let zone = code - 29150;
        return Some(format!(
            "+proj=utm +zone={zone} +ellps=aust_SA +towgs84=-67.35,3.88,-38.22,0,0,0,0 +units=m +no_defs"
        ));
    }

    if let Some(def) = crs_definitions::from_code(code) {
        return Some(def.proj4.to_owned());
    }

    fallback_epsg(code)
}

fn fallback_epsg(code: u16) -> Option<String> {
    match code {
        4326 => Some("+proj=longlat +datum=WGS84 +no_defs".to_owned()),
        3857 => Some(
            "+proj=merc +a=6378137 +b=6378137 +lat_ts=0 +lon_0=0 +x_0=0 +y_0=0 +k=1 +units=m +nadgrids=@null +no_defs"
                .to_owned(),
        ),
        4674 => Some("+proj=longlat +ellps=GRS80 +towgs84=0,0,0,0,0,0,0 +no_defs".to_owned()),
        31978..=31985 => {
            let zone = code - 31960;
            Some(format!(
                "+proj=utm +zone={zone} +south +ellps=GRS80 +towgs84=0,0,0,0,0,0,0 +units=m +no_defs"
            ))
        }
        31965..=31976 => {
            let zone = code - 31954;
            Some(format!(
                "+proj=utm +zone={zone} +ellps=GRS80 +towgs84=0,0,0,0,0,0,0 +units=m +no_defs"
            ))
        }
        32701..=32760 => {
            let zone = code - 32700;
            Some(format!(
                "+proj=utm +zone={zone} +south +datum=WGS84 +units=m +no_defs"
            ))
        }
        32601..=32660 => {
            let zone = code - 32600;
            Some(format!(
                "+proj=utm +zone={zone} +datum=WGS84 +units=m +no_defs"
            ))
        }
        _ => None,
    }
}

/// Analisa uma string `WKT` de arquivo `.prj` ou metadado `GPKG` e identifica o `SRC`.
#[must_use]
pub fn parse_wkt_crs(wkt: &str) -> Option<DetectedCrs> {
    let trimmed = wkt.trim();
    if trimmed.is_empty() {
        return None;
    }

    let root = parse_wkt_node(trimmed)?;
    let root_kw = root.keyword.to_ascii_uppercase();
    let root_name = root.name();

    // Prioridade 1: AUTHORITY["EPSG","..."] ou ID["EPSG", ...] direto do nó raiz.
    if let Some(code) = find_root_epsg(&root)
        && lookup_epsg(code).is_some()
    {
        let spec = CrsSpec::Epsg(code);
        let label = match root_name {
            Some(name) if !name.is_empty() => format!("EPSG:{code} — {name}"),
            _ => spec.display_label(),
        };
        return Some(DetectedCrs { spec, label });
    }

    // Prioridade 2: heurística por nome ESRI/OGC sem tag AUTHORITY (comum em arquivos IBGE/SIGEF/CAR).
    if let Some(name) = root_name
        && let Some(code) = match_named_crs(&root_kw, name)
    {
        let spec = CrsSpec::Epsg(code);
        return Some(DetectedCrs {
            label: spec.display_label(),
            spec,
        });
    }

    // Prioridade 3: síntese de string PROJ.4 a partir dos parâmetros WKT.
    if let Some(proj4) = synthesize_proj4_from_wkt(&root)
        && Proj::from_proj_string(&proj4).is_ok()
    {
        let label = root_name.map_or_else(
            || "SRC personalizado (WKT)".to_owned(),
            |name| format!("{name} (WKT)"),
        );
        return Some(DetectedCrs {
            spec: CrsSpec::Proj4(proj4),
            label,
        });
    }

    None
}

/// Conversor de geometrias e coordenadas entre sistemas de referência de coordenadas (`SRC`).
pub struct Reprojector {
    is_identity: bool,
    source: Proj,
    target: Proj,
    source_is_latlong: bool,
    target_is_latlong: bool,
}

impl Reprojector {
    /// Constrói um reprojetor entre `source_spec` e `target_spec`.
    pub fn between(source_spec: &CrsSpec, target_spec: &CrsSpec) -> Result<Self, CrsError> {
        let source_str = source_spec.to_proj4()?;
        let source = Proj::from_proj_string(&source_str)
            .map_err(|e| CrsError::InvalidProj4(format!("{source_str}: {e:?}")))?;
        let source_is_latlong = source.is_latlong();

        if source_spec == target_spec {
            return Ok(Self {
                is_identity: true,
                target: source.clone(),
                source,
                source_is_latlong,
                target_is_latlong: source_is_latlong,
            });
        }

        let target_str = target_spec.to_proj4()?;
        let target = Proj::from_proj_string(&target_str)
            .map_err(|e| CrsError::InvalidProj4(format!("{target_str}: {e:?}")))?;
        let target_is_latlong = target.is_latlong();

        Ok(Self {
            is_identity: false,
            source,
            target,
            source_is_latlong,
            target_is_latlong,
        })
    }

    /// Constrói um reprojetor de `source_spec` para `WGS 84` (`EPSG:4326`).
    pub fn to_wgs84(source_spec: &CrsSpec) -> Result<Self, CrsError> {
        Self::between(source_spec, &CrsSpec::wgs84())
    }

    /// Constrói um reprojetor de `WGS 84` (`EPSG:4326`) para `target_spec`.
    pub fn from_wgs84(target_spec: &CrsSpec) -> Result<Self, CrsError> {
        Self::between(&CrsSpec::wgs84(), target_spec)
    }

    /// Indica se os `SRC` de origem e destino são idênticos (sem necessidade de cálculo).
    #[must_use]
    pub const fn is_identity(&self) -> bool {
        self.is_identity
    }

    /// Transforma uma coordenada `(x, y)` do `SRC` de origem para o `SRC` de destino.
    ///
    /// Coordenadas em `SRC` geográficos usam graus decimais `(lon, lat)`;
    /// coordenadas em `SRC` projetados usam metros `(x, y)`.
    pub fn transform_coord(&self, c: Coord<f64>) -> Result<Coord<f64>, CrsError> {
        if !c.x.is_finite() || !c.y.is_finite() {
            return Err(CrsError::TransformFailed(
                "coordenada não finita".to_owned(),
            ));
        }
        if self.is_identity {
            return Ok(c);
        }

        // CRÍTICO: `proj4rs` espera e retorna radianos quando o SRC é geográfico (`is_latlong`).
        let mut pt = if self.source_is_latlong {
            (c.x.to_radians(), c.y.to_radians(), 0.0)
        } else {
            (c.x, c.y, 0.0)
        };

        proj4rs::transform::transform(&self.source, &self.target, &mut pt)
            .map_err(|e| CrsError::TransformFailed(format!("{e:?}")))?;

        let (x, y) = if self.target_is_latlong {
            (pt.0.to_degrees(), pt.1.to_degrees())
        } else {
            (pt.0, pt.1)
        };
        if !x.is_finite() || !y.is_finite() {
            return Err(CrsError::TransformFailed(
                "resultado numérico inválido".to_owned(),
            ));
        }

        Ok(Coord { x, y })
    }

    /// Reprojeta toda uma `Geometry<f64>` no local do `SRC` de origem para o `SRC` de destino.
    pub fn transform_geometry(&self, geom: &mut Geometry<f64>) -> Result<(), CrsError> {
        if self.is_identity {
            return Ok(());
        }
        match geom {
            Geometry::Point(pt) => {
                pt.0 = self.transform_coord(pt.0)?;
            }
            Geometry::Line(line) => {
                line.start = self.transform_coord(line.start)?;
                line.end = self.transform_coord(line.end)?;
            }
            Geometry::LineString(ls) => transform_linestring(self, ls)?,
            Geometry::Polygon(poly) => transform_polygon(self, poly)?,
            Geometry::MultiPoint(mp) => {
                for pt in &mut mp.0 {
                    pt.0 = self.transform_coord(pt.0)?;
                }
            }
            Geometry::MultiLineString(mls) => {
                for ls in &mut mls.0 {
                    transform_linestring(self, ls)?;
                }
            }
            Geometry::MultiPolygon(mpoly) => {
                for poly in &mut mpoly.0 {
                    transform_polygon(self, poly)?;
                }
            }
            Geometry::GeometryCollection(gc) => {
                for item in &mut gc.0 {
                    self.transform_geometry(item)?;
                }
            }
            Geometry::Rect(rect) => {
                let min = self.transform_coord(rect.min())?;
                let max = self.transform_coord(rect.max())?;
                *rect = Rect::new(min, max);
            }
            Geometry::Triangle(tri) => {
                let v1 = self.transform_coord(tri.v1())?;
                let v2 = self.transform_coord(tri.v2())?;
                let v3 = self.transform_coord(tri.v3())?;
                *tri = Triangle::new(v1, v2, v3);
            }
        }
        Ok(())
    }
}

fn transform_linestring(reproj: &Reprojector, ls: &mut LineString<f64>) -> Result<(), CrsError> {
    for c in &mut ls.0 {
        *c = reproj.transform_coord(*c)?;
    }
    Ok(())
}

fn transform_polygon(reproj: &Reprojector, poly: &mut Polygon<f64>) -> Result<(), CrsError> {
    poly.exterior_mut(|ext| {
        for c in &mut ext.0 {
            if let Ok(mapped) = reproj.transform_coord(*c) {
                *c = mapped;
            } else {
                *c = Coord {
                    x: f64::NAN,
                    y: f64::NAN,
                };
            }
        }
    });
    if poly
        .exterior()
        .0
        .iter()
        .any(|c| !c.x.is_finite() || !c.y.is_finite())
    {
        return Err(CrsError::TransformFailed(
            "anel externo contém coordenada inválida após reprojeção".to_owned(),
        ));
    }

    let mut invalid_hole = false;
    poly.interiors_mut(|holes| {
        for hole in holes {
            for c in &mut hole.0 {
                if let Ok(mapped) = reproj.transform_coord(*c) {
                    *c = mapped;
                } else {
                    invalid_hole = true;
                }
            }
        }
    });
    if invalid_hole {
        return Err(CrsError::TransformFailed(
            "anel interno contém coordenada inválida após reprojeção".to_owned(),
        ));
    }
    Ok(())
}

#[allow(dead_code)]
fn _assert_line_type(_: Line<f64>) {}

/// Calcula a zona `UTM` (`1..=60`) e se a coordenada pertence ao hemisfério sul (`lat < 0.0`).
#[must_use]
pub fn utm_zone_for_lonlat(ll: LonLat) -> (u8, bool) {
    let lon = if ll.lon.is_finite() {
        ll.lon.clamp(-180.0, 180.0)
    } else {
        0.0
    };
    #[allow(clippy::cast_possible_truncation)]
    let raw = ((lon + 180.0) / 6.0).floor() as i32 + 1;
    let zone = u8::try_from(raw.clamp(1, 60)).unwrap_or(1);
    let is_south = ll.lat < 0.0;
    (zone, is_south)
}

/// Retorna o código `EPSG` de `WGS 84 / UTM` para a coordenada geográfica informada.
#[must_use]
pub fn wgs84_utm_epsg(ll: LonLat) -> u16 {
    let (zone, is_south) = utm_zone_for_lonlat(ll);
    let base = if is_south { 32700 } else { 32600 };
    base + u16::from(zone)
}

/// Retorna o código `EPSG` de `SIRGAS 2000 / UTM` quando a zona da coordenada está na cobertura oficial.
#[must_use]
pub fn sirgas2000_utm_epsg(ll: LonLat) -> Option<u16> {
    let (zone, is_south) = utm_zone_for_lonlat(ll);
    let code = if is_south && (18..=25).contains(&zone) {
        Some(31960 + u16::from(zone))
    } else if !is_south && (11..=22).contains(&zone) {
        Some(31954 + u16::from(zone))
    } else {
        None
    }?;
    lookup_epsg(code).map(|_| code)
}

// -----------------------------------------------------------------------------
// Interpretador de árvore WKT1/WKT2 para `.prj`
// -----------------------------------------------------------------------------

#[derive(Debug)]
enum WktArg {
    Str(String),
    Num(f64),
    Node(WktNode),
}

#[derive(Debug)]
struct WktNode {
    keyword: String,
    args: Vec<WktArg>,
}

impl WktNode {
    fn name(&self) -> Option<&str> {
        match self.args.first()? {
            WktArg::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn child(&self, keyword: &str) -> Option<&Self> {
        self.args.iter().find_map(|arg| match arg {
            WktArg::Node(n) if n.keyword.eq_ignore_ascii_case(keyword) => Some(n),
            _ => None,
        })
    }

    fn children(&self, keyword: &str) -> impl Iterator<Item = &Self> {
        self.args.iter().filter_map(move |arg| match arg {
            WktArg::Node(n) if n.keyword.eq_ignore_ascii_case(keyword) => Some(n),
            _ => None,
        })
    }

    fn str_at(&self, index: usize) -> Option<&str> {
        match self.args.get(index)? {
            WktArg::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn num_at(&self, index: usize) -> Option<f64> {
        match self.args.get(index)? {
            WktArg::Num(v) => Some(*v),
            WktArg::Str(s) => s.trim().parse::<f64>().ok(),
            WktArg::Node(_) => None,
        }
    }
}

fn parse_wkt_node(input: &str) -> Option<WktNode> {
    let mut pos = 0;
    let bytes = input.as_bytes();
    skip_ws(bytes, &mut pos);
    parse_node_at(input, &mut pos)
}

fn skip_ws(bytes: &[u8], pos: &mut usize) {
    while *pos < bytes.len() && bytes[*pos].is_ascii_whitespace() {
        *pos += 1;
    }
}

fn parse_node_at(input: &str, pos: &mut usize) -> Option<WktNode> {
    let bytes = input.as_bytes();
    skip_ws(bytes, pos);
    let kw_start = *pos;
    while *pos < bytes.len() && (bytes[*pos].is_ascii_alphanumeric() || bytes[*pos] == b'_') {
        *pos += 1;
    }
    if *pos == kw_start {
        return None;
    }
    let keyword = input[kw_start..*pos].to_owned();
    skip_ws(bytes, pos);

    let open = *bytes.get(*pos)?;
    let close = match open {
        b'[' => b']',
        b'(' => b')',
        _ => return None,
    };
    *pos += 1;

    let mut args = Vec::new();
    loop {
        skip_ws(bytes, pos);
        if *pos >= bytes.len() {
            return None;
        }
        if bytes[*pos] == close {
            *pos += 1;
            break;
        }

        if bytes[*pos] == b'"' {
            args.push(WktArg::Str(parse_quoted(input, pos)?));
        } else {
            let arg = parse_unquoted_or_node(input, pos, close)?;
            args.push(arg);
        }

        skip_ws(bytes, pos);
        if *pos < bytes.len() && bytes[*pos] == b',' {
            *pos += 1;
        }
    }

    Some(WktNode { keyword, args })
}

fn parse_quoted(input: &str, pos: &mut usize) -> Option<String> {
    let bytes = input.as_bytes();
    *pos += 1; // pula abertura '"'
    let mut out = String::new();
    while *pos < bytes.len() {
        let b = bytes[*pos];
        if b == b'"' {
            if bytes.get(*pos + 1) == Some(&b'"') {
                out.push('"');
                *pos += 2;
                continue;
            }
            *pos += 1;
            return Some(out);
        }
        let ch = input[*pos..].chars().next()?;
        out.push(ch);
        *pos += ch.len_utf8();
    }
    None
}

fn parse_unquoted_or_node(input: &str, pos: &mut usize, parent_close: u8) -> Option<WktArg> {
    let bytes = input.as_bytes();
    let start = *pos;
    let mut cursor = start;
    while cursor < bytes.len()
        && bytes[cursor] != b','
        && bytes[cursor] != parent_close
        && !bytes[cursor].is_ascii_whitespace()
        && bytes[cursor] != b'['
        && bytes[cursor] != b'('
    {
        cursor += 1;
    }

    let mut look = cursor;
    skip_ws(bytes, &mut look);
    if look < bytes.len() && (bytes[look] == b'[' || bytes[look] == b'(') {
        return parse_node_at(input, pos).map(WktArg::Node);
    }

    while *pos < bytes.len() && bytes[*pos] != b',' && bytes[*pos] != parent_close {
        *pos += 1;
    }
    let token = input[start..*pos].trim();
    if token.is_empty() {
        return None;
    }
    if let Ok(num) = token.parse::<f64>() {
        Some(WktArg::Num(num))
    } else {
        Some(WktArg::Str(token.to_owned()))
    }
}

fn find_root_epsg(root: &WktNode) -> Option<u16> {
    for auth in root.children("AUTHORITY").chain(root.children("ID")) {
        let Some(org) = auth.str_at(0) else {
            continue;
        };
        if !org.eq_ignore_ascii_case("EPSG") {
            continue;
        }
        if let Some(code) = auth
            .num_at(1)
            .and_then(|n| {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                if n > 0.0 && n <= f64::from(u16::MAX) {
                    Some(n as u16)
                } else {
                    None
                }
            })
            .or_else(|| auth.str_at(1).and_then(|s| s.trim().parse::<u16>().ok()))
        {
            return Some(code);
        }
    }
    None
}

fn match_named_crs(root_kw: &str, raw_name: &str) -> Option<u16> {
    let upper = raw_name.to_ascii_uppercase();
    let is_geog = root_kw.starts_with("GEOG");

    if upper.contains("SIRGAS") && upper.contains("2000") {
        if is_geog {
            return Some(4674);
        }
        if let Some((zone, south)) = extract_utm_zone(&upper) {
            if south && (18..=25).contains(&zone) {
                return Some(31960 + zone);
            }
            if !south && (11..=22).contains(&zone) {
                return Some(31954 + zone);
            }
        }
    }

    if upper.contains("WGS") && (upper.contains("84") || upper.contains("1984")) {
        if is_geog {
            return Some(4326);
        }
        if upper.contains("WEB_MERCATOR")
            || upper.contains("WEB MERCATOR")
            || upper.contains("PSEUDO")
        {
            return Some(3857);
        }
        if let Some((zone, south)) = extract_utm_zone(&upper) {
            return Some(if south { 32700 + zone } else { 32600 + zone });
        }
    }

    if upper.contains("SAD69")
        || upper.contains("SAD_69")
        || upper.contains("SOUTH_AMERICAN_1969")
        || upper.contains("SOUTH AMERICAN 1969")
    {
        if is_geog {
            return Some(4618);
        }
        if let Some((zone, south)) = extract_utm_zone(&upper)
            && south
            && (18..=25).contains(&zone)
        {
            return Some(29170 + zone);
        }
    }

    None
}

fn extract_utm_zone(upper: &str) -> Option<(u16, bool)> {
    let pos = upper.find("ZONE")?;
    let after = &upper[pos + 4..];
    let trimmed = after.trim_start_matches(['_', ' ', '-']);
    let digits_end = trimmed
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(trimmed.len());
    if digits_end == 0 {
        return None;
    }
    let zone = trimmed[..digits_end].parse::<u16>().ok()?;
    if !(1..=60).contains(&zone) {
        return None;
    }
    let hemi = trimmed[digits_end..].trim_start();
    let south = hemi.starts_with('S');
    let north = hemi.starts_with('N');
    if south || north {
        Some((zone, south))
    } else {
        None
    }
}

fn synthesize_proj4_from_wkt(root: &WktNode) -> Option<String> {
    let kw = root.keyword.to_ascii_uppercase();
    if kw == "GEOGCS" || kw == "GEOGCRS" {
        let mut out = String::from("+proj=longlat");
        append_datum_or_ellipsoid(root, &mut out);
        out.push_str(" +no_defs");
        return Some(out);
    }

    if kw != "PROJCS" && kw != "PROJCRS" {
        return None;
    }

    let proj_name = root.child("PROJECTION")?.name()?.to_ascii_lowercase();
    let mut out = String::new();
    if proj_name.contains("transverse_mercator") {
        out.push_str("+proj=tmerc");
    } else if proj_name.contains("mercator_1sp") || proj_name == "mercator" {
        out.push_str("+proj=merc");
    } else if proj_name.contains("albers") {
        out.push_str("+proj=aea");
    } else if proj_name.contains("lambert_conformal_conic") {
        out.push_str("+proj=lcc");
    } else if proj_name.contains("polyconic") {
        out.push_str("+proj=poly");
    } else {
        return None;
    }

    for param in root.children("PARAMETER") {
        let Some(pname) = param.str_at(0) else {
            continue;
        };
        let Some(val) = param.num_at(1) else {
            continue;
        };
        let key = match pname.to_ascii_lowercase().as_str() {
            "latitude_of_origin" | "latitude_of_center" => Some("lat_0"),
            "central_meridian" | "longitude_of_center" => Some("lon_0"),
            "standard_parallel_1" => Some("lat_1"),
            "standard_parallel_2" => Some("lat_2"),
            "scale_factor" => Some("k_0"),
            "false_easting" => Some("x_0"),
            "false_northing" => Some("y_0"),
            _ => None,
        };
        if let Some(k) = key {
            let _ = write!(out, " +{k}={val}");
        }
    }

    if let Some(geog) = root.child("GEOGCS") {
        append_datum_or_ellipsoid(geog, &mut out);
    }

    if let Some(unit) = root.child("UNIT")
        && let Some(factor) = unit.num_at(1)
        && factor > 0.0
    {
        if (factor - 1.0).abs() < 1e-9 {
            out.push_str(" +units=m");
        } else {
            let _ = write!(out, " +to_meter={factor}");
        }
    }

    out.push_str(" +no_defs");
    Some(out)
}

fn append_datum_or_ellipsoid(geog: &WktNode, out: &mut String) {
    if let Some(datum) = geog.child("DATUM") {
        let dname = datum.name().unwrap_or_default().to_ascii_uppercase();
        if let Some(sph) = datum.child("SPHEROID")
            && let Some(a) = sph.num_at(1)
            && let Some(rf) = sph.num_at(2)
        {
            let _ = write!(out, " +a={a}");
            if rf > 0.0 {
                let _ = write!(out, " +rf={rf}");
            }
        }
        if let Some(tw) = datum.child("TOWGS84") {
            let vals: Vec<String> = (0..7)
                .filter_map(|idx| tw.num_at(idx).map(|v| v.to_string()))
                .collect();
            if vals.len() == 3 || vals.len() == 7 {
                let _ = write!(out, " +towgs84={}", vals.join(","));
                return;
            }
        }
        if dname.contains("WGS_1984") || dname.contains("WGS84") || dname.contains("SIRGAS") {
            out.push_str(" +towgs84=0,0,0,0,0,0,0");
        } else if dname.contains("SOUTH_AMERICAN_1969") || dname.contains("SAD69") {
            out.push_str(" +towgs84=-67.35,3.88,-38.22,0,0,0,0");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sirgas_2000_utm_23s_para_wgs84() {
        let reproj = Reprojector::to_wgs84(&CrsSpec::Epsg(31983)).unwrap();
        // Praça da Sé (São Paulo) aproximada em SIRGAS 2000 / UTM 23S.
        let out = reproj
            .transform_coord(Coord {
                x: 333_156.0,
                y: 7_394_575.0,
            })
            .unwrap();
        assert!((out.x - (-46.6333)).abs() < 0.002, "lon obtida: {}", out.x);
        assert!((out.y - (-23.5505)).abs() < 0.002, "lat obtida: {}", out.y);
    }

    #[test]
    fn sirgas_2000_geografico_para_wgs84() {
        let reproj = Reprojector::to_wgs84(&CrsSpec::Epsg(4674)).unwrap();
        let out = reproj
            .transform_coord(Coord {
                x: -47.8825,
                y: -15.7942,
            })
            .unwrap();
        assert!((out.x - (-47.8825)).abs() < 1e-4);
        assert!((out.y - (-15.7942)).abs() < 1e-4);
    }

    #[test]
    fn sad69_utm_23s_aplica_deslocamento_datum() {
        let reproj_sirgas = Reprojector::to_wgs84(&CrsSpec::Epsg(31983)).unwrap();
        let reproj_sad = Reprojector::to_wgs84(&CrsSpec::Epsg(29193)).unwrap();
        let pt = Coord {
            x: 333_156.0,
            y: 7_394_575.0,
        };
        let a = reproj_sirgas.transform_coord(pt).unwrap();
        let b = reproj_sad.transform_coord(pt).unwrap();
        // SAD69 e SIRGAS 2000 diferem em dezenas de metros (~60m) no Brasil.
        assert!((a.x - b.x).abs() > 0.0002 || (a.y - b.y).abs() > 0.0002);
        assert!((b.x - (-46.633)).abs() < 0.01);
        assert!((b.y - (-23.550)).abs() < 0.01);
    }

    #[test]
    fn web_mercator_para_wgs84() {
        let reproj = Reprojector::to_wgs84(&CrsSpec::Epsg(3857)).unwrap();
        let out = reproj.transform_coord(Coord { x: 0.0, y: 0.0 }).unwrap();
        assert!(out.x.abs() < 1e-7);
        assert!(out.y.abs() < 1e-7);

        let sp = reproj
            .transform_coord(Coord {
                x: -5_191_235.0,
                y: -2_698_607.0,
            })
            .unwrap();
        assert!((sp.x - (-46.633)).abs() < 0.01);
        assert!((sp.y - (-23.550)).abs() < 0.01);
    }

    #[test]
    fn analisa_prj_esri_sem_authority_e_ogc_com_authority_aninhado() {
        let esri_geog = r#"GEOGCS["GCS_SIRGAS_2000",DATUM["D_SIRGAS_2000",SPHEROID["GRS_1980",6378137.0,298.257222101]],PRIMEM["Greenwich",0.0],UNIT["Degree",0.0174532925199433]]"#;
        let det = parse_wkt_crs(esri_geog).unwrap();
        assert_eq!(det.spec, CrsSpec::Epsg(4674));

        let esri_utm = r#"PROJCS["SIRGAS_2000_UTM_Zone_23S",GEOGCS["GCS_SIRGAS_2000",DATUM["D_SIRGAS_2000",SPHEROID["GRS_1980",6378137.0,298.257222101]],PRIMEM["Greenwich",0.0],UNIT["Degree",0.0174532925199433]],PROJECTION["Transverse_Mercator"],PARAMETER["False_Easting",500000.0],PARAMETER["False_Northing",10000000.0],PARAMETER["Central_Meridian",-45.0],PARAMETER["Scale_Factor",0.9996],PARAMETER["Latitude_Of_Origin",0.0],UNIT["Meter",1.0]]"#;
        let det_utm = parse_wkt_crs(esri_utm).unwrap();
        assert_eq!(det_utm.spec, CrsSpec::Epsg(31983));

        // Não deve capturar AUTHORITY interno do elipsoide (7019), mas sim 31983 da raiz.
        let ogc_utm = r#"PROJCS["SIRGAS 2000 / UTM zone 23S",GEOGCS["SIRGAS 2000",DATUM["Sistema_de_Referencia_Geocentrico_para_las_AmericaS_2000",SPHEROID["GRS 1980",6378137,298.257222101,AUTHORITY["EPSG","7019"]],AUTHORITY["EPSG","6674"]],PRIMEM["Greenwich",0,AUTHORITY["EPSG","8901"]],UNIT["degree",0.0174532925199433,AUTHORITY["EPSG","9122"]],AUTHORITY["EPSG","4674"]],PROJECTION["Transverse_Mercator"],PARAMETER["latitude_of_origin",0],PARAMETER["central_meridian",-45],PARAMETER["scale_factor",0.9996],PARAMETER["false_easting",500000],PARAMETER["false_northing",10000000],UNIT["metre",1,AUTHORITY["EPSG","9001"]],AUTHORITY["EPSG","31983"]]"#;
        let det_ogc = parse_wkt_crs(ogc_utm).unwrap();
        assert_eq!(det_ogc.spec, CrsSpec::Epsg(31983));
    }

    #[test]
    fn ida_e_volta_wgs84_e_sirgas_2000_utm_23s() {
        let orig = Coord {
            x: -46.6333,
            y: -23.5505,
        };
        let to_utm = Reprojector::from_wgs84(&CrsSpec::Epsg(31983)).unwrap();
        let to_wgs = Reprojector::to_wgs84(&CrsSpec::Epsg(31983)).unwrap();
        assert!(!to_utm.is_identity());
        assert!(!to_wgs.is_identity());

        let utm = to_utm.transform_coord(orig).unwrap();
        assert!((utm.x - 333_288.0).abs() < 50.0, "easting: {}", utm.x);
        assert!((utm.y - 7_394_575.0).abs() < 50.0, "northing: {}", utm.y);

        let roundtrip = to_wgs.transform_coord(utm).unwrap();
        assert!((roundtrip.x - orig.x).abs() < 1e-8);
        assert!((roundtrip.y - orig.y).abs() < 1e-8);

        // Valida também reprojeção de geometria completa ida-e-volta.
        let mut geom = Geometry::Polygon(Polygon::new(
            LineString::from(vec![
                (-46.64, -23.56),
                (-46.63, -23.56),
                (-46.63, -23.55),
                (-46.64, -23.55),
                (-46.64, -23.56),
            ]),
            vec![],
        ));
        to_utm.transform_geometry(&mut geom).unwrap();
        to_wgs.transform_geometry(&mut geom).unwrap();
        if let Geometry::Polygon(poly) = geom {
            let first = poly.exterior().0[0];
            assert!((first.x - (-46.64)).abs() < 1e-8);
            assert!((first.y - (-23.56)).abs() < 1e-8);
        } else {
            panic!("esperava polígono após reprojeção");
        }
    }

    #[test]
    fn transformacao_direta_sirgas_2000_e_sad69_utm_23s() {
        let sirgas_to_sad =
            Reprojector::between(&CrsSpec::Epsg(31983), &CrsSpec::Epsg(29193)).unwrap();
        let sad_to_sirgas =
            Reprojector::between(&CrsSpec::Epsg(29193), &CrsSpec::Epsg(31983)).unwrap();

        let sirgas_pt = Coord {
            x: 333_156.0,
            y: 7_394_575.0,
        };
        let sad_pt = sirgas_to_sad.transform_coord(sirgas_pt).unwrap();

        // SAD69 e SIRGAS 2000 diferem em algumas dezenas de metros no Brasil (~60 m).
        let delta = (sad_pt.x - sirgas_pt.x).hypot(sad_pt.y - sirgas_pt.y);
        assert!(
            (20.0..150.0).contains(&delta),
            "deslocamento inesperado entre SIRGAS 2000 e SAD69: {delta} m"
        );

        let roundtrip = sad_to_sirgas.transform_coord(sad_pt).unwrap();
        assert!((roundtrip.x - sirgas_pt.x).abs() < 1e-4);
        assert!((roundtrip.y - sirgas_pt.y).abs() < 1e-4);
    }

    #[test]
    fn ida_e_volta_wgs84_e_web_mercator() {
        let orig = Coord {
            x: -46.6333,
            y: -23.5505,
        };
        let to_3857 = Reprojector::from_wgs84(&CrsSpec::Epsg(3857)).unwrap();
        let to_4326 = Reprojector::to_wgs84(&CrsSpec::Epsg(3857)).unwrap();

        let merc = to_3857.transform_coord(orig).unwrap();
        assert!((merc.x - (-5_191_235.0)).abs() < 200.0, "x: {}", merc.x);
        assert!((merc.y - (-2_698_729.0)).abs() < 200.0, "y: {}", merc.y);

        let roundtrip = to_4326.transform_coord(merc).unwrap();
        assert!((roundtrip.x - orig.x).abs() < 1e-8);
        assert!((roundtrip.y - orig.y).abs() < 1e-8);
    }

    #[test]
    fn identidade_between_mesmo_src() {
        let id_utm = Reprojector::between(&CrsSpec::Epsg(31983), &CrsSpec::Epsg(31983)).unwrap();
        assert!(id_utm.is_identity());
        let pt = Coord {
            x: 333_156.0,
            y: 7_394_575.0,
        };
        assert_eq!(id_utm.transform_coord(pt).unwrap(), pt);

        let id_wgs = Reprojector::from_wgs84(&CrsSpec::wgs84()).unwrap();
        assert!(id_wgs.is_identity());
    }

    #[test]
    fn deteccao_utm_e_codigos_epsg_sirgas_e_wgs84() {
        // São Paulo: zona 23S.
        let sp = LonLat::new(-46.6333, -23.5505);
        assert_eq!(utm_zone_for_lonlat(sp), (23, true));
        assert_eq!(wgs84_utm_epsg(sp), 32723);
        assert_eq!(sirgas2000_utm_epsg(sp), Some(31983));

        // Boa Vista (RR): zona 20N.
        let boa_vista = LonLat::new(-60.6758, 2.8235);
        assert_eq!(utm_zone_for_lonlat(boa_vista), (20, false));
        assert_eq!(wgs84_utm_epsg(boa_vista), 32620);
        assert_eq!(sirgas2000_utm_epsg(boa_vista), Some(31974));

        // Limites de longitude e equador.
        assert_eq!(utm_zone_for_lonlat(LonLat::new(-180.0, 0.0)), (1, false));
        assert_eq!(utm_zone_for_lonlat(LonLat::new(180.0, -1.0)), (60, true));

        // Fora da cobertura SIRGAS 2000 UTM (Europa: zona 31N / 31S).
        let paris = LonLat::new(2.3522, 48.8566);
        assert_eq!(utm_zone_for_lonlat(paris), (31, false));
        assert_eq!(wgs84_utm_epsg(paris), 32631);
        assert_eq!(sirgas2000_utm_epsg(paris), None);

        let fora_sul = LonLat::new(2.3522, -10.0);
        assert_eq!(sirgas2000_utm_epsg(fora_sul), None);
    }
}
