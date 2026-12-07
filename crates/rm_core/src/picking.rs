//! Índice espacial (`R-tree`) e picking exato de feições no mapa.

use crate::ids::{FeatureId, LayerId};
use crate::model::WorkspaceState;
use geo::{BoundingRect, Contains};
use geo_types::{Coord, Geometry, LineString, Point, Polygon};
use rm_crs::{LonLat, mercator};
use rstar::{AABB, RTree, RTreeObject};
use std::collections::HashMap;

/// Resultado de um clique sobre uma feição no mapa.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PickHit {
    pub layer_id: LayerId,
    pub feature_id: FeatureId,
    pub distance_px: f64,
}

#[derive(Debug, Clone)]
struct IndexedFeature {
    feature_idx: usize,
    envelope: AABB<[f64; 2]>,
}

impl RTreeObject for IndexedFeature {
    type Envelope = AABB<[f64; 2]>;

    fn envelope(&self) -> Self::Envelope {
        self.envelope
    }
}

struct CachedTree {
    revision: u64,
    tree: RTree<IndexedFeature>,
}

/// Cache de `R-tree` por camada, invalidado automaticamente quando `layer.revision` muda.
#[derive(Default)]
pub struct SpatialIndexCache {
    trees: HashMap<LayerId, CachedTree>,
}

impl SpatialIndexCache {
    /// Remove do cache árvores de camadas que não existem mais em `state`.
    pub fn retain_existing(&mut self, state: &WorkspaceState) {
        self.trees.retain(|id, _| state.layers.contains_key(id));
    }

    /// Quantidade de camadas atualmente indexadas no cache espacial.
    #[must_use]
    pub fn cached_layer_count(&self) -> usize {
        self.trees.len()
    }

    /// Estimativa de memória ocupada pelas R-trees em cache (bytes).
    #[must_use]
    pub fn estimated_memory_bytes(&self) -> u64 {
        self.trees
            .values()
            .map(|cached| {
                // Inclui fator ~1.5x para nós internos e cabeçalhos da R-tree.
                let entries = cached.tree.size() * std::mem::size_of::<IndexedFeature>();
                ((entries * 3) / 2) as u64
            })
            .sum()
    }

    fn get_or_build(
        &mut self,
        layer_id: LayerId,
        state: &WorkspaceState,
    ) -> Option<&RTree<IndexedFeature>> {
        let layer = state.layers.get(&layer_id)?;
        let needs_rebuild = self
            .trees
            .get(&layer_id)
            .is_none_or(|cached| cached.revision != layer.revision);

        if needs_rebuild {
            let _span =
                tracing::debug_span!("spatial_index_build", features = layer.features.len())
                    .entered();
            let mut entries = Vec::with_capacity(layer.features.len());
            for (idx, feat) in layer.features.iter().enumerate() {
                if let Some(rect) = feat.geometry.bounding_rect() {
                    entries.push(IndexedFeature {
                        feature_idx: idx,
                        envelope: AABB::from_corners(
                            [rect.min().x, rect.min().y],
                            [rect.max().x, rect.max().y],
                        ),
                    });
                }
            }
            self.trees.insert(
                layer_id,
                CachedTree {
                    revision: layer.revision,
                    tree: RTree::bulk_load(entries),
                },
            );
        }

        self.trees.get(&layer_id).map(|c| &c.tree)
    }
}

/// Busca a feição mais próxima sob o clique `click` (em WGS84), priorizando camadas do topo.
pub fn pick_feature(
    state: &WorkspaceState,
    cache: &mut SpatialIndexCache,
    click: LonLat,
    zoom: f64,
) -> Option<PickHit> {
    const TOLERANCE_PX: f64 = 10.0;
    let _span = tracing::debug_span!("pick_feature").entered();
    cache.retain_existing(state);
    let world_px = mercator::world_size_px(zoom, 256.0);
    let (click_u, click_v) = mercator::lonlat_to_unit(click);

    // Converte uma tolerância em pixels para graus aproximados de envelope na latitude clicada.
    let cos_lat = click.lat.to_radians().cos().abs().max(0.15);
    let deg_per_px = 360.0 / world_px;
    let tol_lon = deg_per_px * (TOLERANCE_PX + 8.0);
    let tol_lat = tol_lon * cos_lat;
    let query_env = AABB::from_corners(
        [click.lon - tol_lon, click.lat - tol_lat],
        [click.lon + tol_lon, click.lat + tol_lat],
    );

    let click_pt = Point::new(click.lon, click.lat);
    // `ordered_visible_layers` devolve de baixo para cima; para picking percorremos do topo para a base.
    let visible = state.ordered_visible_layers();

    for (layer_id, _) in visible.into_iter().rev() {
        let Some(layer) = state.layers.get(&layer_id) else {
            continue;
        };
        let point_tol = f64::from(layer.style.point_radius_px).max(6.0) + 5.0;
        let line_tol = (f64::from(layer.style.stroke_width_px) * 0.5) + 6.0;

        let Some(tree) = cache.get_or_build(layer_id, state) else {
            continue;
        };

        let mut best: Option<PickHit> = None;
        for candidate in tree.locate_in_envelope_intersecting(query_env) {
            let Some(feat) = layer.features.get(candidate.feature_idx) else {
                continue;
            };
            if !layer.is_feature_visible(feat) {
                continue;
            }
            if let Some(dist_px) = distance_to_geometry_px(
                &feat.geometry,
                click_pt,
                (click_u, click_v),
                world_px,
                point_tol,
                line_tol,
            ) {
                let replace = best.is_none_or(|b| dist_px < b.distance_px);
                if replace {
                    best = Some(PickHit {
                        layer_id,
                        feature_id: feat.id,
                        distance_px: dist_px,
                    });
                }
            }
        }

        if best.is_some() {
            return best;
        }
    }

    None
}

/// Busca o vértice de polígono visível mais próximo de `cursor` dentro de `tolerance_px` em tela.
///
/// Considera apenas anéis externos e furos de `Polygon` e `MultiPolygon` em camadas visíveis
/// cujas feições não estejam ocultas pela simbologia. A distância é medida em pixels Web
/// Mercator (invariante à rotação da câmera e com tratamento do antimeridiano).
#[must_use]
pub fn snap_polygon_vertex(
    state: &WorkspaceState,
    cache: &mut SpatialIndexCache,
    cursor: LonLat,
    zoom: f64,
    tolerance_px: f64,
) -> Option<LonLat> {
    if !cursor.lon.is_finite()
        || !cursor.lat.is_finite()
        || !zoom.is_finite()
        || !tolerance_px.is_finite()
        || tolerance_px < 0.0
    {
        return None;
    }

    let _span = tracing::debug_span!("snap_polygon_vertex").entered();
    cache.retain_existing(state);

    let world_px = mercator::world_size_px(zoom, 256.0);
    if !world_px.is_finite() || world_px <= 0.0 {
        return None;
    }

    let cursor_lon = mercator::wrap_lon(cursor.lon);
    let (cursor_u, cursor_v) = mercator::lonlat_to_unit(LonLat::new(cursor_lon, cursor.lat));

    let deg_per_px = 360.0 / world_px;
    let margin_px = tolerance_px + 2.0;
    let tol_lon = deg_per_px * margin_px;
    let tol_v = margin_px / world_px;

    let max_lat = if cursor_v - tol_v <= 0.0 {
        90.0
    } else {
        mercator::unit_to_lonlat(0.5, cursor_v - tol_v).lat
    };
    let min_lat = if cursor_v + tol_v >= 1.0 {
        -90.0
    } else {
        mercator::unit_to_lonlat(0.5, cursor_v + tol_v).lat
    };

    let min_lon = cursor_lon - tol_lon;
    let max_lon = cursor_lon + tol_lon;

    let mut envelopes = [None, None, None];
    envelopes[0] = Some(AABB::from_corners([min_lon, min_lat], [max_lon, max_lat]));
    if min_lon < -180.0 {
        envelopes[1] = Some(AABB::from_corners(
            [min_lon + 360.0, min_lat],
            [max_lon + 360.0, max_lat],
        ));
    }
    if max_lon > 180.0 {
        envelopes[2] = Some(AABB::from_corners(
            [min_lon - 360.0, min_lat],
            [max_lon - 360.0, max_lat],
        ));
    }

    let mut best_dist_px = tolerance_px;
    let mut best_vertex: Option<LonLat> = None;

    let visible = state.ordered_visible_layers();
    for (layer_id, _) in visible.into_iter().rev() {
        let Some(layer) = state.layers.get(&layer_id) else {
            continue;
        };
        let Some(tree) = cache.get_or_build(layer_id, state) else {
            continue;
        };

        for env in envelopes.into_iter().flatten() {
            for candidate in tree.locate_in_envelope_intersecting(env) {
                let Some(feat) = layer.features.get(candidate.feature_idx) else {
                    continue;
                };
                if !layer.is_feature_visible(feat) {
                    continue;
                }
                check_polygon_vertices(
                    &feat.geometry,
                    (cursor_u, cursor_v),
                    world_px,
                    &mut best_dist_px,
                    &mut best_vertex,
                );
            }
        }
    }

    best_vertex
}

fn check_polygon_vertices(
    geom: &Geometry<f64>,
    cursor_unit: (f64, f64),
    world_px: f64,
    best_dist_px: &mut f64,
    best_vertex: &mut Option<LonLat>,
) {
    match geom {
        Geometry::Polygon(poly) => {
            check_ring_vertices(
                poly.exterior(),
                cursor_unit,
                world_px,
                best_dist_px,
                best_vertex,
            );
            for hole in poly.interiors() {
                check_ring_vertices(hole, cursor_unit, world_px, best_dist_px, best_vertex);
            }
        }
        Geometry::MultiPolygon(mp) => {
            for poly in &mp.0 {
                check_ring_vertices(
                    poly.exterior(),
                    cursor_unit,
                    world_px,
                    best_dist_px,
                    best_vertex,
                );
                for hole in poly.interiors() {
                    check_ring_vertices(hole, cursor_unit, world_px, best_dist_px, best_vertex);
                }
            }
        }
        _ => {}
    }
}

fn check_ring_vertices(
    ring: &LineString<f64>,
    cursor_unit: (f64, f64),
    world_px: f64,
    best_dist_px: &mut f64,
    best_vertex: &mut Option<LonLat>,
) {
    for &coord in &ring.0 {
        let ll = LonLat::new(coord.x, coord.y);
        let (u, v) = mercator::lonlat_to_unit(ll);
        let du = (u - cursor_unit.0 + 0.5).rem_euclid(1.0) - 0.5;
        let dv = v - cursor_unit.1;
        let dist_px = (du * world_px).hypot(dv * world_px);
        let is_better = if best_vertex.is_none() {
            dist_px <= *best_dist_px
        } else {
            dist_px < *best_dist_px
        };
        if is_better {
            *best_dist_px = dist_px;
            *best_vertex = Some(ll);
        }
    }
}

fn distance_to_geometry_px(
    geom: &Geometry<f64>,
    click_pt: Point<f64>,
    click_unit: (f64, f64),
    world_px: f64,
    point_tol_px: f64,
    line_tol_px: f64,
) -> Option<f64> {
    match geom {
        Geometry::Point(pt) => {
            let d = point_dist_px(pt.0, click_unit, world_px);
            (d <= point_tol_px).then_some(d)
        }
        Geometry::MultiPoint(mp) => {
            mp.0.iter()
                .map(|p| point_dist_px(p.0, click_unit, world_px))
                .min_by(f64::total_cmp)
                .filter(|&d| d <= point_tol_px)
        }
        Geometry::Line(line) => {
            let d = segment_dist_px(line.start, line.end, click_unit, world_px);
            (d <= line_tol_px).then_some(d)
        }
        Geometry::LineString(ls) => {
            linestring_dist_px(ls, click_unit, world_px).filter(|&d| d <= line_tol_px)
        }
        Geometry::MultiLineString(mls) => mls
            .0
            .iter()
            .filter_map(|ls| linestring_dist_px(ls, click_unit, world_px))
            .min_by(f64::total_cmp)
            .filter(|&d| d <= line_tol_px),
        Geometry::Polygon(poly) => {
            polygon_hit_px(poly, click_pt, click_unit, world_px, line_tol_px)
        }
        Geometry::MultiPolygon(mp) => mp
            .0
            .iter()
            .filter_map(|poly| polygon_hit_px(poly, click_pt, click_unit, world_px, line_tol_px))
            .min_by(f64::total_cmp),
        Geometry::Rect(r) => {
            let poly = r.to_polygon();
            polygon_hit_px(&poly, click_pt, click_unit, world_px, line_tol_px)
        }
        Geometry::Triangle(t) => {
            let poly = t.to_polygon();
            polygon_hit_px(&poly, click_pt, click_unit, world_px, line_tol_px)
        }
        Geometry::GeometryCollection(gc) => {
            gc.0.iter()
                .filter_map(|g| {
                    distance_to_geometry_px(
                        g,
                        click_pt,
                        click_unit,
                        world_px,
                        point_tol_px,
                        line_tol_px,
                    )
                })
                .min_by(f64::total_cmp)
        }
    }
}

fn polygon_hit_px(
    poly: &Polygon<f64>,
    click_pt: Point<f64>,
    click_unit: (f64, f64),
    world_px: f64,
    border_tol_px: f64,
) -> Option<f64> {
    if poly.contains(&click_pt) {
        return Some(0.0);
    }
    let ext = linestring_dist_px(poly.exterior(), click_unit, world_px);
    ext.filter(|&d| d <= border_tol_px)
}

fn linestring_dist_px(ls: &LineString<f64>, click_unit: (f64, f64), world_px: f64) -> Option<f64> {
    ls.0.windows(2)
        .map(|pair| segment_dist_px(pair[0], pair[1], click_unit, world_px))
        .min_by(f64::total_cmp)
}

fn point_dist_px(c: Coord<f64>, click_unit: (f64, f64), world_px: f64) -> f64 {
    let (u, v) = mercator::lonlat_to_unit(LonLat::new(c.x, c.y));
    ((u - click_unit.0) * world_px).hypot((v - click_unit.1) * world_px)
}

fn segment_dist_px(a: Coord<f64>, b: Coord<f64>, click_unit: (f64, f64), world_px: f64) -> f64 {
    let (au, av) = mercator::lonlat_to_unit(LonLat::new(a.x, a.y));
    let (bu, bv) = mercator::lonlat_to_unit(LonLat::new(b.x, b.y));
    let ax = au * world_px;
    let ay = av * world_px;
    let bx = bu * world_px;
    let by = bv * world_px;
    let px = click_unit.0 * world_px;
    let py = click_unit.1 * world_px;

    let abx = bx - ax;
    let aby = by - ay;
    let len_sq = abx * abx + aby * aby;
    if len_sq <= 1e-12 {
        return (px - ax).hypot(py - ay);
    }
    let t = (((px - ax) * abx + (py - ay) * aby) / len_sq).clamp(0.0, 1.0);
    let proj_x = ax + t * abx;
    let proj_y = ay + t * aby;
    (px - proj_x).hypot(py - proj_y)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::NodeId;
    use crate::model::{AttrValue, Feature, Folder, TreeNode, TreeNodeKind, VectorLayer};
    use crate::style::LayerStyle;
    use crate::symbology::{
        CategoryRule, ClassificationMethod, ColorRamp, GraduatedClass, Symbology,
    };
    use geo_types::{LineString, MultiPolygon, Point, Polygon, coord};

    fn add_layer(state: &mut WorkspaceState, layer: VectorLayer, visible_folder: Option<bool>) {
        let lid = layer.id;
        let layer_nid = NodeId::new();
        state.layers.insert(lid, layer);
        if let Some(folder_vis) = visible_folder {
            let folder_nid = NodeId::new();
            state.nodes.insert(
                folder_nid,
                TreeNode {
                    id: folder_nid,
                    parent: None,
                    kind: TreeNodeKind::Folder(Folder {
                        id: folder_nid,
                        name: "Pasta".to_owned(),
                        visible: folder_vis,
                        expanded: true,
                        children: vec![layer_nid],
                    }),
                },
            );
            state.nodes.insert(
                layer_nid,
                TreeNode {
                    id: layer_nid,
                    parent: Some(folder_nid),
                    kind: TreeNodeKind::Layer(lid),
                },
            );
            state.root_children.push(folder_nid);
        } else {
            state.nodes.insert(
                layer_nid,
                TreeNode {
                    id: layer_nid,
                    parent: None,
                    kind: TreeNodeKind::Layer(lid),
                },
            );
            state.root_children.push(layer_nid);
        }
    }

    #[test]
    fn picking_ignora_feicoes_de_classes_ocultas_e_atinge_camada_inferior() {
        let mut state = WorkspaceState::default();
        let mut cache = SpatialIndexCache::default();

        // Camada inferior visível
        let mut bottom = VectorLayer::new_empty("Inferior", LayerStyle::preset_for_index(0));
        let mut f_bottom = Feature::new(
            "Visivel",
            Geometry::Polygon(Polygon::new(
                LineString::from(vec![
                    coord! { x: -47.92, y: -15.82 },
                    coord! { x: -47.90, y: -15.82 },
                    coord! { x: -47.90, y: -15.80 },
                    coord! { x: -47.92, y: -15.80 },
                    coord! { x: -47.92, y: -15.82 },
                ]),
                vec![],
            )),
        );
        f_bottom
            .attributes
            .insert("valor".to_owned(), AttrValue::Float(50.0));
        let bottom_feat_id = f_bottom.id;
        bottom.features.push(f_bottom);
        bottom.symbology = Symbology::Graduated {
            field: "valor".to_owned(),
            method: ClassificationMethod::EqualInterval,
            ramp: ColorRamp::Viridis,
            classes: vec![GraduatedClass {
                min: 0.0,
                max: 100.0,
                label: "0 – 100".to_owned(),
                style: bottom.style,
                visible: true,
            }],
            default_style: bottom.style,
        };
        let bottom_layer_id = bottom.id;

        // Camada superior (no topo da árvore = índice 0) com categoria oculta
        let mut top = VectorLayer::new_empty("Superior", LayerStyle::preset_for_index(1));
        let mut f_top = Feature::new(
            "Oculta",
            Geometry::Polygon(Polygon::new(
                LineString::from(vec![
                    coord! { x: -47.92, y: -15.82 },
                    coord! { x: -47.90, y: -15.82 },
                    coord! { x: -47.90, y: -15.80 },
                    coord! { x: -47.92, y: -15.80 },
                    coord! { x: -47.92, y: -15.82 },
                ]),
                vec![],
            )),
        );
        f_top
            .attributes
            .insert("tipo".to_owned(), AttrValue::Text("A".to_owned()));
        top.features.push(f_top);
        top.symbology = Symbology::Categorized {
            field: "tipo".to_owned(),
            categories: vec![CategoryRule {
                value: "A".to_owned(),
                label: "A".to_owned(),
                style: top.style,
                visible: false,
            }],
            default_style: top.style,
        };

        add_layer(&mut state, top, None);
        add_layer(&mut state, bottom, None);

        // Deve ignorar a camada superior oculta por simbologia e acertar a inferior.
        let hit = pick_feature(&state, &mut cache, LonLat::new(-47.91, -15.81), 13.0)
            .expect("deve atingir camada inferior");
        assert_eq!(hit.layer_id, bottom_layer_id);
        assert_eq!(hit.feature_id, bottom_feat_id);

        // Se a classe da camada inferior também ficar oculta, não encontra nada.
        if let Some(layer_bot) = state.layers.get_mut(&bottom_layer_id)
            && let Symbology::Graduated { classes, .. } = &mut layer_bot.symbology
        {
            classes[0].visible = false;
        }
        assert!(pick_feature(&state, &mut cache, LonLat::new(-47.91, -15.81), 13.0).is_none());
    }

    fn offset_px(ll: LonLat, zoom: f64, east_px: f64, south_px: f64) -> LonLat {
        let world_px = mercator::world_size_px(zoom, 256.0);
        let (u, v) = mercator::lonlat_to_unit(ll);
        mercator::unit_to_lonlat(u + east_px / world_px, v + south_px / world_px)
    }

    fn square_poly(x0: f64, y0: f64, size: f64) -> Geometry<f64> {
        Geometry::Polygon(Polygon::new(
            LineString::from(vec![
                coord! { x: x0, y: y0 },
                coord! { x: x0 + size, y: y0 },
                coord! { x: x0 + size, y: y0 - size },
                coord! { x: x0, y: y0 - size },
                coord! { x: x0, y: y0 },
            ]),
            vec![],
        ))
    }

    #[test]
    fn snap_polygon_vertex_aneis_furos_multipolygon_e_tolerancia() {
        let mut state = WorkspaceState::default();
        let mut cache = SpatialIndexCache::default();
        let zoom = 14.0;

        let mut layer = VectorLayer::new_empty("Polígonos", LayerStyle::preset_for_index(0));
        let ext_v = coord! { x: -47.900, y: -15.800 };
        let hole_v = coord! { x: -47.896, y: -15.804 };
        layer.features.push(Feature::new(
            "ComFuro",
            Geometry::Polygon(Polygon::new(
                LineString::from(vec![
                    ext_v,
                    coord! { x: -47.890, y: -15.800 },
                    coord! { x: -47.890, y: -15.810 },
                    coord! { x: -47.900, y: -15.810 },
                    ext_v,
                ]),
                vec![LineString::from(vec![
                    hole_v,
                    coord! { x: -47.894, y: -15.804 },
                    coord! { x: -47.894, y: -15.806 },
                    coord! { x: -47.896, y: -15.806 },
                    hole_v,
                ])],
            )),
        ));

        let mp_v = coord! { x: -47.880, y: -15.800 };
        layer.features.push(Feature::new(
            "Multi",
            Geometry::MultiPolygon(MultiPolygon::new(vec![Polygon::new(
                LineString::from(vec![
                    mp_v,
                    coord! { x: -47.875, y: -15.800 },
                    coord! { x: -47.875, y: -15.805 },
                    coord! { x: -47.880, y: -15.805 },
                    mp_v,
                ]),
                vec![],
            )])),
        ));
        add_layer(&mut state, layer, None);

        // Raio radial <= 14 px (9^2 + 10^2 = 181 -> 13.45 px) vs fora (10^2 + 10^2 = 200 -> 14.14 px)
        let cursor_ext = offset_px(LonLat::new(ext_v.x, ext_v.y), zoom, 9.0, 10.0);
        assert_eq!(
            snap_polygon_vertex(&state, &mut cache, cursor_ext, zoom, 14.0),
            Some(LonLat::new(ext_v.x, ext_v.y))
        );

        let cursor_diag_out = offset_px(LonLat::new(ext_v.x, ext_v.y), zoom, 10.0, 10.0);
        assert_eq!(
            snap_polygon_vertex(&state, &mut cache, cursor_diag_out, zoom, 14.0),
            None
        );

        let cursor_hole = offset_px(LonLat::new(hole_v.x, hole_v.y), zoom, -4.0, 4.0);
        assert_eq!(
            snap_polygon_vertex(&state, &mut cache, cursor_hole, zoom, 14.0),
            Some(LonLat::new(hole_v.x, hole_v.y))
        );

        let cursor_mp = offset_px(LonLat::new(mp_v.x, mp_v.y), zoom, 3.0, -3.0);
        assert_eq!(
            snap_polygon_vertex(&state, &mut cache, cursor_mp, zoom, 14.0),
            Some(LonLat::new(mp_v.x, mp_v.y))
        );
    }

    #[test]
    fn snap_polygon_vertex_ignora_ocultos_nao_poligonos_e_trata_antimeridiano() {
        let mut state = WorkspaceState::default();
        let mut cache = SpatialIndexCache::default();
        let zoom = 14.0;

        let mut layer = VectorLayer::new_empty("Principal", LayerStyle::preset_for_index(0));
        let mut hidden_cat_poly = Feature::new("CatOculta", square_poly(-47.860, -15.800, 0.005));
        hidden_cat_poly
            .attributes
            .insert("cat".to_owned(), AttrValue::Text("Oculta".to_owned()));

        let mut pt_feat = Feature::new(
            "PontoIgnorado",
            Geometry::Point(Point::new(-47.840, -15.800)),
        );
        pt_feat
            .attributes
            .insert("cat".to_owned(), AttrValue::Text("Visivel".to_owned()));

        let mut line_feat = Feature::new(
            "LinhaIgnorada",
            Geometry::LineString(LineString::from(vec![
                coord! { x: -47.830, y: -15.800 },
                coord! { x: -47.825, y: -15.800 },
            ])),
        );
        line_feat
            .attributes
            .insert("cat".to_owned(), AttrValue::Text("Visivel".to_owned()));

        layer.features = vec![hidden_cat_poly, pt_feat, line_feat];
        layer.symbology = Symbology::Categorized {
            field: "cat".to_owned(),
            categories: vec![CategoryRule {
                value: "Oculta".to_owned(),
                label: "Oculta".to_owned(),
                style: layer.style,
                visible: false,
            }],
            default_style: layer.style,
        };
        add_layer(&mut state, layer, None);

        let mut hidden_layer =
            VectorLayer::new_empty("CamadaOculta", LayerStyle::preset_for_index(1));
        hidden_layer.visible = false;
        hidden_layer
            .features
            .push(Feature::new("P", square_poly(-47.820, -15.800, 0.005)));
        add_layer(&mut state, hidden_layer, None);

        let mut hidden_folder_layer =
            VectorLayer::new_empty("EmPastaOculta", LayerStyle::preset_for_index(2));
        hidden_folder_layer
            .features
            .push(Feature::new("P", square_poly(-47.810, -15.800, 0.005)));
        add_layer(&mut state, hidden_folder_layer, Some(false));

        let mut anti_layer =
            VectorLayer::new_empty("Antimeridiano", LayerStyle::preset_for_index(3));
        anti_layer
            .features
            .push(Feature::new("Anti", square_poly(-179.9999, 0.0, 0.005)));
        add_layer(&mut state, anti_layer, None);

        for lon in [-47.860, -47.840, -47.830, -47.820, -47.810] {
            assert_eq!(
                snap_polygon_vertex(&state, &mut cache, LonLat::new(lon, -15.800), zoom, 14.0),
                None
            );
        }

        assert_eq!(
            snap_polygon_vertex(&state, &mut cache, LonLat::new(179.9999, 0.0), zoom, 14.0),
            Some(LonLat::new(-179.9999, 0.0))
        );
    }
}
