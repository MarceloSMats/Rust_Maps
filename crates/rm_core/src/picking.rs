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
