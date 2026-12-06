//! Operações de análise espacial geodésica e planar local (`WGS 84` ↔ `LocalAeqd`).

use std::collections::HashMap;

use geo::algorithm::orient::{Direction, Orient};
use geo::{
    BoundingRect, Buffer, Centroid, Contains, ConvexHull, CoordsIter, InteriorPoint, MakeValid,
    MapCoords, Simplify, SimplifyVwPreserve, Validation, unary_union,
};
use geo_types::{
    Coord, Geometry, GeometryCollection, LineString, MultiLineString, MultiPoint, MultiPolygon,
    Polygon, Rect, coord,
};
use geographiclib_rs::{DirectGeodesic, Geodesic, InverseGeodesic};
use thiserror::Error;

/// Erros retornados pelas operações de análise espacial em PT-BR.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum AnalysisError {
    /// Nenhuma geometria foi fornecida na camada de entrada.
    #[error("Nenhuma geometria de entrada foi fornecida para a operação.")]
    EmptyInput,
    /// Tipo geométrico incompatível com a operação solicitada.
    #[error("Geometria incompatível com a operação '{operation}': {detail}.")]
    IncompatibleGeometry {
        operation: &'static str,
        detail: String,
    },
    /// Parâmetro numérico (distância ou tolerância) inválido.
    #[error("Parâmetro inválido ({label}): informe um número finito compatível com a operação.")]
    InvalidParameter { label: &'static str },
    /// A operação foi executada, mas não gerou nenhuma geometria válida.
    #[error("A operação não produziu nenhuma geometria resultante.")]
    EmptyResult,
    /// Falha ao reparar uma geometria poligonal inválida.
    #[error("Falha ao reparar geometria inválida: {0}")]
    RepairFailed(String),
}

/// Feição resultante de uma operação de análise espacial em `WGS 84`.
#[derive(Debug, Clone, PartialEq)]
pub struct AnalysisFeature {
    pub name: String,
    pub geometry: Geometry<f64>,
    pub group_key: Option<String>,
}

/// Resultado consolidado de uma operação de análise espacial.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AnalysisOutput {
    pub features: Vec<AnalysisFeature>,
    pub repaired_count: usize,
}

/// Algoritmo de simplificação vetorial.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SimplifyMethod {
    #[default]
    DouglasPeucker,
    VisvalingamWhyatt,
}

/// Projeção Azimutal Equidistante local centrada em `(lon0, lat0)` sobre o elipsoide `WGS 84`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LocalAeqd {
    lon0: f64,
    lat0: f64,
}

impl LocalAeqd {
    /// Cria uma projeção `LocalAeqd` centrada na coordenada `(lon0, lat0)` em graus.
    #[must_use]
    pub const fn new(lon0: f64, lat0: f64) -> Self {
        Self { lon0, lat0 }
    }

    /// Retorna a origem `(lon0, lat0)` em graus.
    #[must_use]
    pub const fn origin(&self) -> (f64, f64) {
        (self.lon0, self.lat0)
    }

    /// Cria uma projeção `LocalAeqd` centrada no centroide/bbox de uma geometria.
    #[must_use]
    pub fn from_geometry(geom: &Geometry<f64>) -> Option<Self> {
        let rect = geom.bounding_rect()?;
        let center = rect.center();
        Some(Self::new(center.x, center.y))
    }

    /// Cria uma projeção `LocalAeqd` centrada no bbox combinado de várias geometrias.
    #[must_use]
    pub fn from_geometries<'a>(geoms: impl IntoIterator<Item = &'a Geometry<f64>>) -> Option<Self> {
        let rect = combined_bbox(geoms)?;
        let center = rect.center();
        Some(Self::new(center.x, center.y))
    }

    /// Projeta uma coordenada `WGS 84` (`x = lon`, `y = lat`) para metros no plano local `(x, y)`.
    #[must_use]
    pub fn project_coord(&self, coord_ll: Coord<f64>) -> Coord<f64> {
        if (coord_ll.x - self.lon0).abs() < 1e-12 && (coord_ll.y - self.lat0).abs() < 1e-12 {
            return coord! { x: 0.0, y: 0.0 };
        }
        let geod = Geodesic::wgs84();
        let (dist_m, azi_deg, _, _): (f64, f64, f64, f64) =
            geod.inverse(self.lat0, self.lon0, coord_ll.y, coord_ll.x);
        let theta = azi_deg.to_radians();
        coord! {
            x: dist_m * theta.sin(),
            y: dist_m * theta.cos(),
        }
    }

    /// Reprojeta uma coordenada métrica local `(x, y)` para `WGS 84` (`x = lon`, `y = lat`).
    #[must_use]
    pub fn unproject_coord(&self, coord_local: Coord<f64>) -> Coord<f64> {
        let dist_m = coord_local.x.hypot(coord_local.y);
        if dist_m < 1e-9 {
            return coord! { x: self.lon0, y: self.lat0 };
        }
        let azi_deg = coord_local.x.atan2(coord_local.y).to_degrees();
        let geod = Geodesic::wgs84();
        let (lat, lon, _): (f64, f64, f64) = geod.direct(self.lat0, self.lon0, azi_deg, dist_m);
        coord! { x: lon, y: lat }
    }

    /// Projeta uma `Geometry<f64>` de `WGS 84` para o plano métrico local.
    #[must_use]
    pub fn project_geometry(&self, geom: &Geometry<f64>) -> Geometry<f64> {
        geom.map_coords(|pt| self.project_coord(pt))
    }

    /// Reprojeta uma `Geometry<f64>` do plano métrico local para `WGS 84`.
    #[must_use]
    pub fn unproject_geometry(&self, geom: &Geometry<f64>) -> Geometry<f64> {
        geom.map_coords(|pt| self.unproject_coord(pt))
    }

    /// Reprojeta um `MultiPolygon<f64>` do plano métrico local para `WGS 84`.
    #[must_use]
    pub fn unproject_multi_polygon(&self, mp: &MultiPolygon<f64>) -> MultiPolygon<f64> {
        mp.map_coords(|pt| self.unproject_coord(pt))
    }
}

/// Calcula buffer geodésico em metros usando projeção `LocalAeqd`.
///
/// Suporta `distance_m > 0` para pontos, linhas e polígonos, e `distance_m < 0` para buffer
/// interno em polígonos. Quando `dissolve_result` é verdadeiro, une todos os polígonos gerados
/// via `unary_union`.
pub fn geodesic_buffer(
    inputs: &[(String, Geometry<f64>)],
    distance_m: f64,
    dissolve_result: bool,
) -> Result<AnalysisOutput, AnalysisError> {
    if inputs.is_empty() {
        return Err(AnalysisError::EmptyInput);
    }
    if !distance_m.is_finite() || distance_m.abs() < 1e-9 {
        return Err(AnalysisError::InvalidParameter {
            label: "distância"
        });
    }

    let mut repaired_count = 0_usize;
    let mut features = Vec::new();
    let mut dissolved_parts = Vec::new();

    for (name, geom) in inputs {
        let prepared = prepare_for_buffer(geom, distance_m, &mut repaired_count)?;
        let Some(proj) = LocalAeqd::from_geometry(&prepared) else {
            continue;
        };
        let local_geom = proj.project_geometry(&prepared);
        let buffered_local = local_geom.buffer(distance_m);
        let buffered_wgs = proj.unproject_multi_polygon(&buffered_local);
        let non_empty: Vec<Polygon<f64>> = buffered_wgs
            .0
            .into_iter()
            .filter(|poly| poly.exterior().0.len() >= 4)
            .collect();
        if non_empty.is_empty() {
            continue;
        }
        let cleaned = MultiPolygon::new(non_empty);
        if dissolve_result {
            dissolved_parts.push(cleaned.orient(Direction::Default));
        } else {
            features.push(AnalysisFeature {
                name: name.clone(),
                geometry: multi_polygon_to_geometry(cleaned),
                group_key: None,
            });
        }
    }

    if dissolve_result && !dissolved_parts.is_empty() {
        let merged = unary_union(dissolved_parts.iter());
        if !merged.0.is_empty() {
            features.push(AnalysisFeature {
                name: "Buffer dissolvido".to_owned(),
                geometry: multi_polygon_to_geometry(merged),
                group_key: None,
            });
        }
    }

    if features.is_empty() {
        return Err(AnalysisError::EmptyResult);
    }

    Ok(AnalysisOutput {
        features,
        repaired_count,
    })
}

/// Calcula a interseção booleana entre pares de polígonos de `layer_a` e `layer_b` com filtro
/// prévio por caixa envolvente e reparo automático de polígonos inválidos.
pub fn overlay_intersection(
    layer_a: &[(String, Geometry<f64>)],
    layer_b: &[(String, Geometry<f64>)],
) -> Result<AnalysisOutput, AnalysisError> {
    if layer_a.is_empty() || layer_b.is_empty() {
        return Err(AnalysisError::EmptyInput);
    }

    let mut repaired_count = 0_usize;
    let first_list = collect_repaired_layer(layer_a, "Interseção", &mut repaired_count)?;
    let second_list = collect_repaired_layer(layer_b, "Interseção", &mut repaired_count)?;

    let mut features = Vec::new();
    for first in &first_list {
        for second in &second_list {
            if !bbox_intersects(first.bbox, second.bbox) {
                continue;
            }
            let intersected = geo::BooleanOps::intersection(&first.polys, &second.polys);
            if intersected.0.is_empty() {
                continue;
            }
            features.push(AnalysisFeature {
                name: format!("{} ∩ {}", first.name, second.name),
                geometry: multi_polygon_to_geometry(intersected),
                group_key: None,
            });
        }
    }

    if features.is_empty() {
        return Err(AnalysisError::EmptyResult);
    }

    Ok(AnalysisOutput {
        features,
        repaired_count,
    })
}

/// Calcula a união booleana combinada de todas as geometrias poligonais de `layer_a` e `layer_b`
/// via `unary_union`, com reparo automático prévio.
pub fn overlay_union(
    layer_a: &[(String, Geometry<f64>)],
    layer_b: &[(String, Geometry<f64>)],
) -> Result<AnalysisOutput, AnalysisError> {
    if layer_a.is_empty() || layer_b.is_empty() {
        return Err(AnalysisError::EmptyInput);
    }

    let mut repaired_count = 0_usize;
    let first_list = collect_repaired_layer(layer_a, "União", &mut repaired_count)?;
    let second_list = collect_repaired_layer(layer_b, "União", &mut repaired_count)?;

    let oriented: Vec<MultiPolygon<f64>> = first_list
        .into_iter()
        .chain(second_list)
        .map(|item| item.polys.orient(Direction::Default))
        .collect();

    let merged = unary_union(oriented.iter());
    if merged.0.is_empty() {
        return Err(AnalysisError::EmptyResult);
    }

    Ok(AnalysisOutput {
        features: vec![AnalysisFeature {
            name: "União".to_owned(),
            geometry: multi_polygon_to_geometry(merged),
            group_key: None,
        }],
        repaired_count,
    })
}

/// Calcula a diferença booleana (`layer_a - unary_union(layer_b)`) com reparo automático prévio.
pub fn overlay_difference(
    layer_a: &[(String, Geometry<f64>)],
    layer_b: &[(String, Geometry<f64>)],
) -> Result<AnalysisOutput, AnalysisError> {
    if layer_a.is_empty() || layer_b.is_empty() {
        return Err(AnalysisError::EmptyInput);
    }

    let mut repaired_count = 0_usize;
    let subject_list = collect_repaired_layer(layer_a, "Diferença", &mut repaired_count)?;
    let subtract_list = collect_repaired_layer(layer_b, "Diferença", &mut repaired_count)?;

    let oriented_sub: Vec<MultiPolygon<f64>> = subtract_list
        .into_iter()
        .map(|item| item.polys.orient(Direction::Default))
        .collect();
    let mask_b = unary_union(oriented_sub.iter());
    let mask_bbox = mask_b.bounding_rect();

    let mut features = Vec::new();
    for item in subject_list {
        let diff = match mask_bbox {
            Some(mb) if !mask_b.0.is_empty() && bbox_intersects(item.bbox, mb) => {
                geo::BooleanOps::difference(&item.polys, &mask_b)
            }
            _ => item.polys,
        };
        if diff.0.is_empty() {
            continue;
        }
        features.push(AnalysisFeature {
            name: item.name,
            geometry: multi_polygon_to_geometry(diff),
            group_key: None,
        });
    }

    if features.is_empty() {
        return Err(AnalysisError::EmptyResult);
    }

    Ok(AnalysisOutput {
        features,
        repaired_count,
    })
}

/// Recorta geometrias de `layer_a` (pontos, linhas ou polígonos) usando a máscara poligonal
/// unificada de `mask_b`.
pub fn overlay_clip(
    layer_a: &[(String, Geometry<f64>)],
    mask_b: &[(String, Geometry<f64>)],
) -> Result<AnalysisOutput, AnalysisError> {
    if layer_a.is_empty() || mask_b.is_empty() {
        return Err(AnalysisError::EmptyInput);
    }

    let mut repaired_count = 0_usize;
    let mask_list = collect_repaired_layer(mask_b, "Recorte", &mut repaired_count)?;
    let oriented_mask: Vec<MultiPolygon<f64>> = mask_list
        .into_iter()
        .map(|item| item.polys.orient(Direction::Default))
        .collect();
    let mask = unary_union(oriented_mask.iter());
    if mask.0.is_empty() {
        return Err(AnalysisError::EmptyResult);
    }

    let mut features = Vec::new();
    for (name, geom) in layer_a {
        if let Some(clipped) = clip_geometry_against_mask(geom, &mask, &mut repaired_count)? {
            features.push(AnalysisFeature {
                name: name.clone(),
                geometry: clipped,
                group_key: None,
            });
        }
    }

    if features.is_empty() {
        return Err(AnalysisError::EmptyResult);
    }

    Ok(AnalysisOutput {
        features,
        repaired_count,
    })
}

/// Dissolve polígonos agrupados por `group_key` via `unary_union`, com reparo automático prévio.
pub fn dissolve_polygons(
    inputs: &[(String, Geometry<f64>, Option<String>)],
) -> Result<AnalysisOutput, AnalysisError> {
    if inputs.is_empty() {
        return Err(AnalysisError::EmptyInput);
    }

    let mut repaired_count = 0_usize;
    let mut group_indices: HashMap<Option<String>, usize> = HashMap::new();
    let mut groups: Vec<(Option<String>, Vec<MultiPolygon<f64>>)> = Vec::new();

    for (_, geom, key) in inputs {
        let mp = extract_repaired_polygons(geom, "Dissolver", &mut repaired_count)?;
        if mp.0.is_empty() {
            continue;
        }
        let oriented = mp.orient(Direction::Default);
        if let Some(&idx) = group_indices.get(key) {
            groups[idx].1.push(oriented);
        } else {
            let idx = groups.len();
            group_indices.insert(key.clone(), idx);
            groups.push((key.clone(), vec![oriented]));
        }
    }

    let mut features = Vec::new();
    for (key, polys) in groups {
        let dissolved = unary_union(polys.iter());
        if dissolved.0.is_empty() {
            continue;
        }
        let name = key
            .as_deref()
            .filter(|text| !text.is_empty())
            .unwrap_or("Dissolvido")
            .to_owned();
        features.push(AnalysisFeature {
            name,
            geometry: multi_polygon_to_geometry(dissolved),
            group_key: key,
        });
    }

    if features.is_empty() {
        return Err(AnalysisError::EmptyResult);
    }

    Ok(AnalysisOutput {
        features,
        repaired_count,
    })
}

/// Calcula o centroide (`geo::Centroid`, com fallback para `geo::InteriorPoint`) de cada
/// geometria de entrada.
pub fn compute_centroids(
    inputs: &[(String, Geometry<f64>)],
) -> Result<AnalysisOutput, AnalysisError> {
    if inputs.is_empty() {
        return Err(AnalysisError::EmptyInput);
    }

    let mut features = Vec::new();
    for (name, geom) in inputs {
        let point = geom.centroid().or_else(|| geom.interior_point());
        if let Some(pt) = point {
            features.push(AnalysisFeature {
                name: name.clone(),
                geometry: Geometry::Point(pt),
                group_key: None,
            });
        }
    }

    if features.is_empty() {
        return Err(AnalysisError::EmptyResult);
    }

    Ok(AnalysisOutput {
        features,
        repaired_count: 0,
    })
}

/// Calcula a envoltória convexa (`geo::ConvexHull`) individualmente ou combinada (`combine_all`).
pub fn compute_convex_hull(
    inputs: &[(String, Geometry<f64>)],
    combine_all: bool,
) -> Result<AnalysisOutput, AnalysisError> {
    if inputs.is_empty() {
        return Err(AnalysisError::EmptyInput);
    }

    let mut features = Vec::new();
    if combine_all {
        let all_coords: Vec<_> = inputs
            .iter()
            .flat_map(|(_, geom)| geom.coords_iter())
            .map(geo_types::Point::from)
            .collect();
        let hull = MultiPoint::new(all_coords).convex_hull();
        if hull.exterior().0.len() >= 4 {
            features.push(AnalysisFeature {
                name: "Envoltória convexa".to_owned(),
                geometry: Geometry::Polygon(hull),
                group_key: None,
            });
        }
    } else {
        for (name, geom) in inputs {
            let hull = geom.convex_hull();
            if hull.exterior().0.len() >= 4 {
                features.push(AnalysisFeature {
                    name: name.clone(),
                    geometry: Geometry::Polygon(hull),
                    group_key: None,
                });
            }
        }
    }

    if features.is_empty() {
        return Err(AnalysisError::EmptyResult);
    }

    Ok(AnalysisOutput {
        features,
        repaired_count: 0,
    })
}

/// Calcula a caixa envolvente (`geo::BoundingRect` → `Polygon`) individualmente ou combinada.
pub fn compute_bbox(
    inputs: &[(String, Geometry<f64>)],
    combine_all: bool,
) -> Result<AnalysisOutput, AnalysisError> {
    if inputs.is_empty() {
        return Err(AnalysisError::EmptyInput);
    }

    let mut features = Vec::new();
    if combine_all {
        if let Some(rect) = combined_bbox(inputs.iter().map(|(_, geom)| geom)) {
            features.push(AnalysisFeature {
                name: "Caixa envolvente".to_owned(),
                geometry: Geometry::Polygon(rect.to_polygon()),
                group_key: None,
            });
        }
    } else {
        for (name, geom) in inputs {
            if let Some(rect) = geom.bounding_rect() {
                features.push(AnalysisFeature {
                    name: name.clone(),
                    geometry: Geometry::Polygon(rect.to_polygon()),
                    group_key: None,
                });
            }
        }
    }

    if features.is_empty() {
        return Err(AnalysisError::EmptyResult);
    }

    Ok(AnalysisOutput {
        features,
        repaired_count: 0,
    })
}

/// Simplifica geometrias em metros usando projeção `LocalAeqd` e retorna para `WGS 84`.
///
/// Para [`SimplifyMethod::VisvalingamWhyatt`], aplica `SimplifyVwPreserve` usando área limite
/// `tolerance_m * tolerance_m` (em m²).
pub fn simplify_geometries(
    inputs: &[(String, Geometry<f64>)],
    tolerance_m: f64,
    method: SimplifyMethod,
) -> Result<AnalysisOutput, AnalysisError> {
    if inputs.is_empty() {
        return Err(AnalysisError::EmptyInput);
    }
    if !tolerance_m.is_finite() || tolerance_m <= 0.0 {
        return Err(AnalysisError::InvalidParameter {
            label: "tolerância",
        });
    }

    let mut repaired_count = 0_usize;
    let mut features = Vec::new();
    for (name, geom) in inputs {
        let simplified = simplify_single_geometry(geom, tolerance_m, method, &mut repaired_count)?;
        features.push(AnalysisFeature {
            name: name.clone(),
            geometry: simplified,
            group_key: None,
        });
    }

    Ok(AnalysisOutput {
        features,
        repaired_count,
    })
}

fn simplify_single_geometry(
    geom: &Geometry<f64>,
    tolerance_m: f64,
    method: SimplifyMethod,
    repaired_count: &mut usize,
) -> Result<Geometry<f64>, AnalysisError> {
    match geom {
        Geometry::Point(_)
        | Geometry::MultiPoint(_)
        | Geometry::Line(_)
        | Geometry::Rect(_)
        | Geometry::Triangle(_) => Ok(geom.clone()),
        Geometry::LineString(ls) => {
            let Some(proj) = LocalAeqd::from_geometry(geom) else {
                return Ok(geom.clone());
            };
            let local_ls = ls.map_coords(|pt| proj.project_coord(pt));
            let simplified_local = match method {
                SimplifyMethod::DouglasPeucker => local_ls.simplify(tolerance_m),
                SimplifyMethod::VisvalingamWhyatt => {
                    local_ls.simplify_vw_preserve(tolerance_m * tolerance_m)
                }
            };
            Ok(Geometry::LineString(
                simplified_local.map_coords(|pt| proj.unproject_coord(pt)),
            ))
        }
        Geometry::MultiLineString(mls) => {
            let Some(proj) = LocalAeqd::from_geometry(geom) else {
                return Ok(geom.clone());
            };
            let local_mls = mls.map_coords(|pt| proj.project_coord(pt));
            let simplified_local = match method {
                SimplifyMethod::DouglasPeucker => local_mls.simplify(tolerance_m),
                SimplifyMethod::VisvalingamWhyatt => {
                    local_mls.simplify_vw_preserve(tolerance_m * tolerance_m)
                }
            };
            Ok(Geometry::MultiLineString(
                simplified_local.map_coords(|pt| proj.unproject_coord(pt)),
            ))
        }
        Geometry::Polygon(poly) => {
            let valid_mp = repair_polygon_if_invalid(poly, repaired_count)?;
            Ok(simplify_multipolygon(&valid_mp, tolerance_m, method))
        }
        Geometry::MultiPolygon(mp) => {
            let valid_mp = repair_multipolygon_if_invalid(mp, repaired_count)?;
            Ok(simplify_multipolygon(&valid_mp, tolerance_m, method))
        }
        Geometry::GeometryCollection(gc) => {
            let mut items = Vec::with_capacity(gc.0.len());
            for item in &gc.0 {
                items.push(simplify_single_geometry(
                    item,
                    tolerance_m,
                    method,
                    repaired_count,
                )?);
            }
            Ok(Geometry::GeometryCollection(GeometryCollection::new_from(
                items,
            )))
        }
    }
}

fn simplify_multipolygon(
    mp: &MultiPolygon<f64>,
    tolerance_m: f64,
    method: SimplifyMethod,
) -> Geometry<f64> {
    let wrapped = Geometry::MultiPolygon(mp.clone());
    let Some(proj) = LocalAeqd::from_geometry(&wrapped) else {
        return wrapped;
    };
    let local_mp = mp.map_coords(|pt| proj.project_coord(pt));
    let simplified_local = match method {
        SimplifyMethod::DouglasPeucker => local_mp.simplify(tolerance_m),
        SimplifyMethod::VisvalingamWhyatt => {
            local_mp.simplify_vw_preserve(tolerance_m * tolerance_m)
        }
    };
    let unprojected = proj.unproject_multi_polygon(&simplified_local);
    multi_polygon_to_geometry(unprojected)
}

fn prepare_for_buffer(
    geom: &Geometry<f64>,
    distance_m: f64,
    repaired_count: &mut usize,
) -> Result<Geometry<f64>, AnalysisError> {
    if distance_m < 0.0 && !geometry_is_polygonal(geom) {
        return Err(AnalysisError::IncompatibleGeometry {
            operation: "Buffer",
            detail: "buffer interno (distância negativa) requer geometria poligonal".to_owned(),
        });
    }
    match geom {
        Geometry::Polygon(poly) => {
            let mp = repair_polygon_if_invalid(poly, repaired_count)?;
            Ok(multi_polygon_to_geometry(mp))
        }
        Geometry::MultiPolygon(mp) => {
            let repaired = repair_multipolygon_if_invalid(mp, repaired_count)?;
            Ok(multi_polygon_to_geometry(repaired))
        }
        Geometry::Rect(rect) => Ok(Geometry::Polygon(rect.to_polygon())),
        Geometry::Triangle(tri) => {
            let mp = repair_polygon_if_invalid(&tri.to_polygon(), repaired_count)?;
            Ok(multi_polygon_to_geometry(mp))
        }
        Geometry::GeometryCollection(gc) => {
            let mut items = Vec::with_capacity(gc.0.len());
            for item in &gc.0 {
                items.push(prepare_for_buffer(item, distance_m, repaired_count)?);
            }
            Ok(Geometry::GeometryCollection(GeometryCollection::new_from(
                items,
            )))
        }
        _ => Ok(geom.clone()),
    }
}

fn geometry_is_polygonal(geom: &Geometry<f64>) -> bool {
    match geom {
        Geometry::Polygon(_)
        | Geometry::MultiPolygon(_)
        | Geometry::Rect(_)
        | Geometry::Triangle(_) => true,
        Geometry::GeometryCollection(gc) => {
            !gc.0.is_empty() && gc.0.iter().all(geometry_is_polygonal)
        }
        _ => false,
    }
}

fn clip_geometry_against_mask(
    geom: &Geometry<f64>,
    mask: &MultiPolygon<f64>,
    repaired_count: &mut usize,
) -> Result<Option<Geometry<f64>>, AnalysisError> {
    match geom {
        Geometry::Point(pt) => Ok(mask.contains(pt).then_some(Geometry::Point(*pt))),
        Geometry::MultiPoint(mpt) => {
            let kept: Vec<_> = mpt
                .0
                .iter()
                .copied()
                .filter(|pt| mask.contains(pt))
                .collect();
            if kept.is_empty() {
                Ok(None)
            } else if kept.len() == 1 {
                Ok(Some(Geometry::Point(kept[0])))
            } else {
                Ok(Some(Geometry::MultiPoint(MultiPoint::new(kept))))
            }
        }
        Geometry::Line(line) => {
            let mls = MultiLineString::new(vec![LineString::from(vec![line.start, line.end])]);
            let clipped = geo::BooleanOps::clip(mask, &mls, false);
            Ok((!clipped.0.is_empty()).then(|| multi_line_to_geometry(clipped)))
        }
        Geometry::LineString(ls) => {
            let mls = MultiLineString::new(vec![ls.clone()]);
            let clipped = geo::BooleanOps::clip(mask, &mls, false);
            Ok((!clipped.0.is_empty()).then(|| multi_line_to_geometry(clipped)))
        }
        Geometry::MultiLineString(mls) => {
            let clipped = geo::BooleanOps::clip(mask, mls, false);
            Ok((!clipped.0.is_empty()).then(|| multi_line_to_geometry(clipped)))
        }
        Geometry::Polygon(_)
        | Geometry::MultiPolygon(_)
        | Geometry::Rect(_)
        | Geometry::Triangle(_) => {
            let mp = extract_repaired_polygons(geom, "Recorte", repaired_count)?;
            let clipped = geo::BooleanOps::intersection(&mp, mask);
            Ok((!clipped.0.is_empty()).then(|| multi_polygon_to_geometry(clipped)))
        }
        Geometry::GeometryCollection(gc) => {
            let mut kept = Vec::new();
            for item in &gc.0 {
                if let Some(clipped) = clip_geometry_against_mask(item, mask, repaired_count)? {
                    kept.push(clipped);
                }
            }
            if kept.is_empty() {
                Ok(None)
            } else if kept.len() == 1 {
                Ok(Some(kept.swap_remove(0)))
            } else {
                Ok(Some(Geometry::GeometryCollection(
                    GeometryCollection::new_from(kept),
                )))
            }
        }
    }
}

struct PreparedPolygon {
    name: String,
    polys: MultiPolygon<f64>,
    bbox: Rect<f64>,
}

fn collect_repaired_layer(
    layer: &[(String, Geometry<f64>)],
    operation: &'static str,
    repaired_count: &mut usize,
) -> Result<Vec<PreparedPolygon>, AnalysisError> {
    let mut items = Vec::with_capacity(layer.len());
    for (name, geom) in layer {
        let polys = extract_repaired_polygons(geom, operation, repaired_count)?;
        if let Some(bbox) = polys.bounding_rect() {
            items.push(PreparedPolygon {
                name: name.clone(),
                polys,
                bbox,
            });
        }
    }
    if items.is_empty() {
        return Err(AnalysisError::EmptyResult);
    }
    Ok(items)
}

fn extract_repaired_polygons(
    geom: &Geometry<f64>,
    operation: &'static str,
    repaired_count: &mut usize,
) -> Result<MultiPolygon<f64>, AnalysisError> {
    match geom {
        Geometry::Polygon(poly) => repair_polygon_if_invalid(poly, repaired_count),
        Geometry::MultiPolygon(mp) => repair_multipolygon_if_invalid(mp, repaired_count),
        Geometry::Rect(rect) => Ok(MultiPolygon::new(vec![rect.to_polygon()])),
        Geometry::Triangle(tri) => repair_polygon_if_invalid(&tri.to_polygon(), repaired_count),
        Geometry::GeometryCollection(gc) => {
            let mut polys = Vec::new();
            for item in &gc.0 {
                let extracted = extract_repaired_polygons(item, operation, repaired_count)?;
                polys.extend(extracted.0);
            }
            if polys.is_empty() {
                Err(AnalysisError::IncompatibleGeometry {
                    operation,
                    detail: "coleção sem geometrias poligonais".to_owned(),
                })
            } else {
                Ok(MultiPolygon::new(polys))
            }
        }
        _ => Err(AnalysisError::IncompatibleGeometry {
            operation,
            detail: "requer geometrias poligonais".to_owned(),
        }),
    }
}

fn repair_polygon_if_invalid(
    poly: &Polygon<f64>,
    repaired_count: &mut usize,
) -> Result<MultiPolygon<f64>, AnalysisError> {
    if poly.is_valid() {
        return Ok(MultiPolygon::new(vec![poly.clone()]));
    }
    let repaired = poly
        .make_valid()
        .map_err(|err| AnalysisError::RepairFailed(err.to_string()))?;
    *repaired_count += 1;
    Ok(repaired)
}

fn repair_multipolygon_if_invalid(
    mp: &MultiPolygon<f64>,
    repaired_count: &mut usize,
) -> Result<MultiPolygon<f64>, AnalysisError> {
    if mp.is_valid() {
        return Ok(mp.clone());
    }
    let repaired = mp
        .make_valid()
        .map_err(|err| AnalysisError::RepairFailed(err.to_string()))?;
    *repaired_count += 1;
    Ok(repaired)
}

fn multi_polygon_to_geometry(mp: MultiPolygon<f64>) -> Geometry<f64> {
    let mut polys = mp.0;
    if polys.len() == 1 {
        Geometry::Polygon(polys.swap_remove(0))
    } else {
        Geometry::MultiPolygon(MultiPolygon::new(polys))
    }
}

fn multi_line_to_geometry(mls: MultiLineString<f64>) -> Geometry<f64> {
    let mut lines = mls.0;
    if lines.len() == 1 {
        Geometry::LineString(lines.swap_remove(0))
    } else {
        Geometry::MultiLineString(MultiLineString::new(lines))
    }
}

fn combined_bbox<'a>(geoms: impl IntoIterator<Item = &'a Geometry<f64>>) -> Option<Rect<f64>> {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut any = false;

    for geom in geoms {
        if let Some(rect) = geom.bounding_rect() {
            min_x = min_x.min(rect.min().x);
            min_y = min_y.min(rect.min().y);
            max_x = max_x.max(rect.max().x);
            max_y = max_y.max(rect.max().y);
            any = true;
        }
    }

    any.then(|| Rect::new(coord! { x: min_x, y: min_y }, coord! { x: max_x, y: max_y }))
}

fn bbox_intersects(first: Rect<f64>, second: Rect<f64>) -> bool {
    first.min().x <= second.max().x
        && first.max().x >= second.min().x
        && first.min().y <= second.max().y
        && first.max().y >= second.min().y
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geodesic_geometry_metrics;
    use geo_types::{Line, Point, Triangle, polygon};

    fn rect_poly(x0: f64, y0: f64, x1: f64, y1: f64) -> Geometry<f64> {
        Geometry::Polygon(polygon![
            (x: x0, y: y0),
            (x: x1, y: y0),
            (x: x1, y: y1),
            (x: x0, y: y1),
            (x: x0, y: y0),
        ])
    }

    #[test]
    fn local_aeqd_ida_e_volta_preciso() {
        let proj = LocalAeqd::new(-47.8825, -15.7942);
        let original = coord! { x: -47.85, y: -15.76 };
        let local = proj.project_coord(original);
        assert!(local.x > 3000.0 && local.y > 3000.0);
        let restored = proj.unproject_coord(local);
        assert!((restored.x - original.x).abs() < 1e-9);
        assert!((restored.y - original.y).abs() < 1e-9);
    }

    #[test]
    fn buffer_geodesico_ponto_area_e_dissolve() {
        let radius_m = 500.0;
        let p1 = Geometry::Point(Point::new(-47.8825, -15.7942));
        let out = geodesic_buffer(&[("P1".to_owned(), p1.clone())], radius_m, false).unwrap();
        assert_eq!(out.features.len(), 1);
        let metrics = geodesic_geometry_metrics(&out.features[0].geometry);
        let area = metrics.area_m2.expect("buffer deve ter área");
        let expected = std::f64::consts::PI * radius_m * radius_m;
        assert!(
            (area - expected).abs() / expected < 0.015,
            "area={area}, expected={expected}"
        );

        let p2 = Geometry::Point(Point::new(-47.8805, -15.7942));
        let dissolved = geodesic_buffer(
            &[("P1".to_owned(), p1), ("P2".to_owned(), p2)],
            radius_m,
            true,
        )
        .unwrap();
        assert_eq!(dissolved.features.len(), 1);
        let area_dissolved = geodesic_geometry_metrics(&dissolved.features[0].geometry)
            .area_m2
            .unwrap();
        assert!(area_dissolved > expected && area_dissolved < 2.0 * expected);
    }

    #[test]
    fn buffer_geodesico_linha_e_interno_poligono() {
        let line = Geometry::LineString(LineString::from(vec![
            coord! { x: -47.90, y: -15.80 },
            coord! { x: -47.89, y: -15.80 },
        ]));
        let line_buf =
            geodesic_buffer(&[("Estrada".to_owned(), line.clone())], 50.0, false).unwrap();
        let line_area = geodesic_geometry_metrics(&line_buf.features[0].geometry)
            .area_m2
            .unwrap();
        assert!(line_area > 90_000.0);

        let err = geodesic_buffer(&[("Estrada".to_owned(), line)], -10.0, false).unwrap_err();
        assert!(matches!(err, AnalysisError::IncompatibleGeometry { .. }));

        let poly = rect_poly(-47.90, -15.80, -47.88, -15.78);
        let orig_area = geodesic_geometry_metrics(&poly).area_m2.unwrap();
        let inner = geodesic_buffer(&[("Talhão".to_owned(), poly)], -100.0, false).unwrap();
        let inner_area = geodesic_geometry_metrics(&inner.features[0].geometry)
            .area_m2
            .unwrap();
        assert!(inner_area > 0.0 && inner_area < orig_area);
    }

    #[test]
    fn overlay_intersecao_uniao_diferenca_e_reparo_bowtie() {
        let bowtie = Geometry::Polygon(polygon![
            (x: -47.90, y: -15.80),
            (x: -47.90, y: -15.78),
            (x: -47.88, y: -15.80),
            (x: -47.88, y: -15.78),
            (x: -47.90, y: -15.80),
        ]);
        let box_b = rect_poly(-47.90, -15.80, -47.88, -15.79);

        let inter = overlay_intersection(
            &[("Bowtie".to_owned(), bowtie.clone())],
            &[("Metade".to_owned(), box_b.clone())],
        )
        .unwrap();
        assert!(inter.repaired_count > 0);
        assert_eq!(inter.features.len(), 1);
        let inter_area = geodesic_geometry_metrics(&inter.features[0].geometry)
            .area_m2
            .unwrap();
        assert!(inter_area > 0.0);

        let uni = overlay_union(
            &[("A".to_owned(), rect_poly(-47.90, -15.80, -47.89, -15.79))],
            &[("B".to_owned(), rect_poly(-47.895, -15.80, -47.885, -15.79))],
        )
        .unwrap();
        assert_eq!(uni.features.len(), 1);
        let uni_area = geodesic_geometry_metrics(&uni.features[0].geometry)
            .area_m2
            .unwrap();
        let full_ref = geodesic_geometry_metrics(&rect_poly(-47.90, -15.80, -47.885, -15.79))
            .area_m2
            .unwrap();
        assert!((uni_area - full_ref).abs() / full_ref < 0.01);

        let diff = overlay_difference(
            &[("A".to_owned(), rect_poly(-47.90, -15.80, -47.88, -15.79))],
            &[("B".to_owned(), rect_poly(-47.89, -15.80, -47.88, -15.79))],
        )
        .unwrap();
        assert_eq!(diff.features.len(), 1);
        let diff_area = geodesic_geometry_metrics(&diff.features[0].geometry)
            .area_m2
            .unwrap();
        let half_ref = geodesic_geometry_metrics(&rect_poly(-47.90, -15.80, -47.89, -15.79))
            .area_m2
            .unwrap();
        assert!((diff_area - half_ref).abs() / half_ref < 0.01);
    }

    #[test]
    fn overlay_clip_pontos_linhas_e_poligonos() {
        let mask = vec![("Mask".to_owned(), rect_poly(-47.90, -15.80, -47.89, -15.79))];
        let features = vec![
            (
                "PtIn".to_owned(),
                Geometry::Point(Point::new(-47.895, -15.795)),
            ),
            (
                "PtOut".to_owned(),
                Geometry::Point(Point::new(-47.88, -15.795)),
            ),
            (
                "Linha".to_owned(),
                Geometry::LineString(LineString::from(vec![
                    coord! { x: -47.905, y: -15.795 },
                    coord! { x: -47.885, y: -15.795 },
                ])),
            ),
            (
                "Poli".to_owned(),
                rect_poly(-47.895, -15.805, -47.885, -15.785),
            ),
            (
                "Seg".to_owned(),
                Geometry::Line(Line::new(
                    coord! { x: -47.905, y: -15.792 },
                    coord! { x: -47.892, y: -15.792 },
                )),
            ),
        ];

        let clipped = overlay_clip(&features, &mask).unwrap();
        assert_eq!(clipped.features.len(), 4);
        assert!(clipped.features.iter().all(|feat| feat.name != "PtOut"));

        let clipped_line = clipped
            .features
            .iter()
            .find(|feat| feat.name == "Linha")
            .unwrap();
        let rect = clipped_line.geometry.bounding_rect().unwrap();
        assert!((rect.min().x - (-47.90)).abs() < 1e-9);
        assert!((rect.max().x - (-47.89)).abs() < 1e-9);
    }

    #[test]
    fn dissolve_por_chave_de_grupo() {
        let inputs = vec![
            (
                "T1".to_owned(),
                rect_poly(-47.90, -15.80, -47.89, -15.79),
                Some("Soja".to_owned()),
            ),
            (
                "T2".to_owned(),
                rect_poly(-47.89, -15.80, -47.88, -15.79),
                Some("Soja".to_owned()),
            ),
            (
                "T3".to_owned(),
                rect_poly(-47.90, -15.79, -47.89, -15.78),
                Some("Milho".to_owned()),
            ),
        ];

        let out = dissolve_polygons(&inputs).unwrap();
        assert_eq!(out.features.len(), 2);
        assert_eq!(out.features[0].group_key.as_deref(), Some("Soja"));
        assert_eq!(out.features[1].group_key.as_deref(), Some("Milho"));
        assert!(matches!(out.features[0].geometry, Geometry::Polygon(_)));
    }

    #[test]
    fn centroides_convex_hull_e_bbox() {
        let p1 = rect_poly(-47.90, -15.80, -47.88, -15.78);
        let tri = Geometry::Triangle(Triangle::new(
            coord! { x: -47.87, y: -15.80 },
            coord! { x: -47.86, y: -15.80 },
            coord! { x: -47.865, y: -15.79 },
        ));
        let inputs = vec![("P1".to_owned(), p1), ("T1".to_owned(), tri)];

        let centroids = compute_centroids(&inputs).unwrap();
        assert_eq!(centroids.features.len(), 2);
        assert!(matches!(centroids.features[0].geometry, Geometry::Point(_)));

        let hull_indiv = compute_convex_hull(&inputs, false).unwrap();
        assert_eq!(hull_indiv.features.len(), 2);
        let hull_all = compute_convex_hull(&inputs, true).unwrap();
        assert_eq!(hull_all.features.len(), 1);

        let bbox_indiv = compute_bbox(&inputs, false).unwrap();
        assert_eq!(bbox_indiv.features.len(), 2);
        let bbox_all = compute_bbox(&inputs, true).unwrap();
        assert_eq!(bbox_all.features.len(), 1);
        let rect = bbox_all.features[0].geometry.bounding_rect().unwrap();
        assert!((rect.min().x - (-47.90)).abs() < 1e-9);
        assert!((rect.max().x - (-47.86)).abs() < 1e-9);
    }

    #[test]
    fn simplificacao_dp_e_vw() {
        let line = Geometry::LineString(LineString::from(vec![
            coord! { x: -47.9000, y: -15.8000 },
            coord! { x: -47.8950, y: -15.80001 },
            coord! { x: -47.8900, y: -15.8000 },
            coord! { x: -47.8850, y: -15.7900 },
        ]));

        let dp = simplify_geometries(
            &[("L".to_owned(), line.clone())],
            25.0,
            SimplifyMethod::DouglasPeucker,
        )
        .unwrap();
        if let Geometry::LineString(ls) = &dp.features[0].geometry {
            assert_eq!(ls.0.len(), 3);
        } else {
            panic!("esperado LineString");
        }

        let vw = simplify_geometries(
            &[("L".to_owned(), line)],
            25.0,
            SimplifyMethod::VisvalingamWhyatt,
        )
        .unwrap();
        if let Geometry::LineString(ls) = &vw.features[0].geometry {
            assert_eq!(ls.0.len(), 3);
        } else {
            panic!("esperado LineString");
        }
    }

    #[test]
    fn erros_entrada_vazia_e_parametros_invalidos() {
        assert_eq!(
            geodesic_buffer(&[], 10.0, false).unwrap_err(),
            AnalysisError::EmptyInput
        );
        let pt = vec![("P".to_owned(), Geometry::Point(Point::new(0.0, 0.0)))];
        assert_eq!(
            geodesic_buffer(&pt, 0.0, false).unwrap_err(),
            AnalysisError::InvalidParameter {
                label: "distância"
            }
        );
        assert_eq!(
            simplify_geometries(&pt, -5.0, SimplifyMethod::DouglasPeucker).unwrap_err(),
            AnalysisError::InvalidParameter {
                label: "tolerância",
            }
        );
    }
}
