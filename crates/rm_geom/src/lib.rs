//! Cálculos geodésicos no elipsoide `WGS 84` (`geographiclib-rs`) e formatação agrária em PT-BR.

pub mod analysis;

pub use analysis::{
    AnalysisError, AnalysisFeature, AnalysisOutput, LocalAeqd, SimplifyMethod, compute_bbox,
    compute_centroids, compute_convex_hull, dissolve_polygons, geodesic_buffer, overlay_clip,
    overlay_difference, overlay_intersection, overlay_union, simplify_geometries,
};

use geo_types::{
    Coord, Geometry, Line, LineString, MultiLineString, MultiPolygon, Polygon, Rect, Triangle,
    coord,
};
use geographiclib_rs::{DirectGeodesic, Geodesic, InverseGeodesic, PolygonArea, Winding};
use rm_crs::LonLat;

/// Resumo de métricas geodésicas calculadas para uma geometria.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GeometryMetrics {
    pub length_m: Option<f64>,
    pub perimeter_m: Option<f64>,
    pub area_m2: Option<f64>,
}

/// Conversão de área em unidades métricas e rurais.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AreaSummary {
    pub m2: f64,
    pub ha: f64,
    pub km2: f64,
    pub alqueires: f64,
}

/// Calcula distância geodésica em metros e azimute inicial normalizado (`[0, 360)`) de `a` até `b`.
#[must_use]
pub fn geodesic_distance_and_azimuth(a: LonLat, b: LonLat) -> (f64, f64) {
    let g = Geodesic::wgs84();
    let (s12, azi1, _, _): (f64, f64, f64, f64) = g.inverse(a.lat, a.lon, b.lat, b.lon);
    let az = azi1.rem_euclid(360.0);
    (s12.max(0.0), if az >= 360.0 { 0.0 } else { az })
}

/// Comprimento geodésico total (em metros) de uma polilinha aberta.
#[must_use]
pub fn geodesic_line_length_m(coords: &[Coord<f64>]) -> f64 {
    if coords.len() < 2 {
        return 0.0;
    }
    let g = Geodesic::wgs84();
    let mut total = 0.0;
    for pair in coords.windows(2) {
        let d: f64 = g.inverse(pair[0].y, pair[0].x, pair[1].y, pair[1].x);
        total += d.max(0.0);
    }
    total
}

/// Área geodésica absoluta (`m²`) e perímetro (`m`) de um anel fechado (ou aberto, fechando no primeiro vértice).
#[must_use]
pub fn geodesic_ring_area_perimeter(coords: &[Coord<f64>]) -> (f64, f64) {
    let unique = strip_closing_vertex(coords);
    if unique.len() < 3 {
        return (0.0, geodesic_line_length_m(coords));
    }
    let g = Geodesic::wgs84();
    let mut pa = PolygonArea::new(&g, Winding::CounterClockwise);
    for c in unique {
        pa.add_point(c.y, c.x);
    }
    let (perimeter, area_signed, _) = pa.compute(true);
    (area_signed.abs(), perimeter.abs())
}

/// Área geodésica líquida (`m²`, descontando furos internos) e perímetro total (`m`) de um polígono.
#[must_use]
pub fn geodesic_polygon_area_perimeter(poly: &Polygon<f64>) -> (f64, f64) {
    let (ext_area, ext_perim) = geodesic_ring_area_perimeter(&poly.exterior().0);
    let mut area = ext_area;
    let mut perimeter = ext_perim;

    for hole in poly.interiors() {
        let (hole_area, hole_perim) = geodesic_ring_area_perimeter(&hole.0);
        area = (area - hole_area).max(0.0);
        perimeter += hole_perim;
    }
    (area, perimeter)
}

/// Calcula métricas geodésicas (`length_m`, `perimeter_m`, `area_m2`) para qualquer `Geometry<f64>`.
#[must_use]
pub fn geodesic_geometry_metrics(geom: &Geometry<f64>) -> GeometryMetrics {
    match geom {
        Geometry::Point(_) | Geometry::MultiPoint(_) => GeometryMetrics::default(),
        Geometry::Line(line) => GeometryMetrics {
            length_m: Some(geodesic_line_length_m(&[line.start, line.end])),
            ..Default::default()
        },
        Geometry::LineString(ls) => GeometryMetrics {
            length_m: Some(geodesic_line_length_m(&ls.0)),
            ..Default::default()
        },
        Geometry::MultiLineString(mls) => GeometryMetrics {
            length_m: Some(mls.0.iter().map(|ls| geodesic_line_length_m(&ls.0)).sum()),
            ..Default::default()
        },
        Geometry::Polygon(poly) => {
            let (area, perim) = geodesic_polygon_area_perimeter(poly);
            GeometryMetrics {
                length_m: None,
                perimeter_m: Some(perim),
                area_m2: Some(area),
            }
        }
        Geometry::MultiPolygon(mp) => {
            let mut total_area = 0.0;
            let mut total_perim = 0.0;
            for poly in &mp.0 {
                let (a, p) = geodesic_polygon_area_perimeter(poly);
                total_area += a;
                total_perim += p;
            }
            GeometryMetrics {
                length_m: None,
                perimeter_m: Some(total_perim),
                area_m2: Some(total_area),
            }
        }
        Geometry::Rect(rect) => {
            let (area, perim) = geodesic_polygon_area_perimeter(&rect.to_polygon());
            GeometryMetrics {
                length_m: None,
                perimeter_m: Some(perim),
                area_m2: Some(area),
            }
        }
        Geometry::Triangle(tri) => {
            let (area, perim) = geodesic_polygon_area_perimeter(&tri.to_polygon());
            GeometryMetrics {
                length_m: None,
                perimeter_m: Some(perim),
                area_m2: Some(area),
            }
        }
        Geometry::GeometryCollection(gc) => {
            let mut len_sum = 0.0;
            let mut has_len = false;
            let mut perim_sum = 0.0;
            let mut area_sum = 0.0;
            let mut has_area = false;
            for item in &gc.0 {
                let m = geodesic_geometry_metrics(item);
                if let Some(l) = m.length_m {
                    len_sum += l;
                    has_len = true;
                }
                if let (Some(a), Some(p)) = (m.area_m2, m.perimeter_m) {
                    area_sum += a;
                    perim_sum += p;
                    has_area = true;
                }
            }
            GeometryMetrics {
                length_m: has_len.then_some(len_sum),
                perimeter_m: has_area.then_some(perim_sum),
                area_m2: has_area.then_some(area_sum),
            }
        }
    }
}

/// Constrói um polígono representando um círculo geodésico centrado em `center` com raio `radius_m`.
#[must_use]
pub fn geodesic_circle_polygon(center: LonLat, radius_m: f64, segments: usize) -> Polygon<f64> {
    let steps = segments.max(12);
    let r = radius_m.max(0.01);
    let g = Geodesic::wgs84();
    let mut ring = Vec::with_capacity(steps + 1);

    for i in 0..steps {
        #[allow(clippy::cast_precision_loss)]
        let az = 360.0 - (i as f64) * 360.0 / (steps as f64);
        let (lat, lon, _): (f64, f64, f64) = g.direct(center.lat, center.lon, az, r);
        ring.push(coord! { x: lon, y: lat });
    }
    if let Some(first) = ring.first().copied() {
        ring.push(first);
    }

    Polygon::new(LineString::new(ring), Vec::new())
}

/// Calcula conversões de área em `m²`, `ha`, `km²` e `alqueires`.
#[must_use]
pub fn area_summary(area_m2: f64, alqueire_m2: f64) -> AreaSummary {
    let safe_m2 = area_m2.max(0.0);
    let alq_unit = alqueire_m2.max(1.0);
    AreaSummary {
        m2: safe_m2,
        ha: safe_m2 / 10_000.0,
        km2: safe_m2 / 1_000_000.0,
        alqueires: safe_m2 / alq_unit,
    }
}

/// Formata distância em PT-BR com vírgula decimal (`m` ou `km`).
#[must_use]
pub fn format_distance_pt(meters: f64) -> String {
    let m = meters.max(0.0);
    let raw = if m >= 1000.0 {
        format!("{:.2} km", m / 1000.0)
    } else if m >= 10.0 {
        format!("{m:.1} m")
    } else {
        format!("{m:.2} m")
    };
    raw.replace('.', ",")
}

/// Formata azimute em graus e ponto cardeal (`045,2° (NE)`).
#[must_use]
pub fn format_azimuth_pt(deg: f64) -> String {
    const DIRS: [&str; 8] = ["N", "NE", "L", "SE", "S", "SO", "O", "NO"];
    let norm = deg.rem_euclid(360.0);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let idx = (((norm + 22.5) / 45.0).floor() as usize) % 8;
    format!("{norm:05.1}° ({})", DIRS[idx]).replace('.', ",")
}

/// Formata área em PT-BR com `ha`, `m²`/`km²` e equivalente em alqueires.
#[must_use]
pub fn format_area_pt(area_m2: f64, alqueire_m2: f64, alqueire_short: &str) -> String {
    let s = area_summary(area_m2, alqueire_m2);
    let metric = if s.m2 >= 1_000_000.0 {
        format!("{:.3} km²", s.km2)
    } else {
        format!("{:.0} m²", s.m2)
    };
    format!(
        "{:.2} ha • {metric} • {:.2} {alqueire_short}",
        s.ha, s.alqueires
    )
    .replace('.', ",")
}

fn strip_closing_vertex(coords: &[Coord<f64>]) -> &[Coord<f64>] {
    if coords.len() >= 4
        && let (Some(a), Some(b)) = (coords.first(), coords.last())
        && (a.x - b.x).abs() < 1e-12
        && (a.y - b.y).abs() < 1e-12
    {
        return &coords[..coords.len() - 1];
    }
    coords
}

#[allow(dead_code)]
fn _assert_types(
    _: Line<f64>,
    _: MultiLineString<f64>,
    _: MultiPolygon<f64>,
    _: Rect<f64>,
    _: Triangle<f64>,
) {
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distancia_e_azimute_no_equador() {
        let a = LonLat::new(0.0, 0.0);
        let b = LonLat::new(1.0, 0.0);
        let (dist, az) = geodesic_distance_and_azimuth(a, b);
        assert!((dist - 111_319.49).abs() < 1.0, "dist={dist}");
        assert!((az - 90.0).abs() < 0.01, "az={az}");

        let c = LonLat::new(0.0, 1.0);
        let (_, az_n) = geodesic_distance_and_azimuth(a, c);
        assert!(az_n.abs() < 0.01 || (az_n - 360.0).abs() < 0.01);
    }

    #[test]
    fn circulo_geodesico_e_alqueire_paulista() {
        let center = LonLat::new(-47.8825, -15.7942);
        let radius_m = 1000.0;
        let poly = geodesic_circle_polygon(center, radius_m, 72);

        assert_eq!(poly.exterior().0.len(), 73);
        for c in &poly.exterior().0 {
            let (d, _) = geodesic_distance_and_azimuth(center, LonLat::new(c.x, c.y));
            assert!((d - radius_m).abs() < 0.1, "raio obtido: {d}");
        }

        let (area, perim) = geodesic_polygon_area_perimeter(&poly);
        let expected_area = std::f64::consts::PI * radius_m * radius_m;
        assert!((area - expected_area).abs() / expected_area < 0.005);
        assert!((perim - 2.0 * std::f64::consts::PI * radius_m).abs() < 25.0);

        let sum = area_summary(24_200.0, 24_200.0);
        assert!((sum.alqueires - 1.0).abs() < 1e-9);
        assert!((sum.ha - 2.42).abs() < 1e-9);
    }

    #[test]
    fn poligono_com_furo_desconta_area_interna() {
        let outer = LineString::from(vec![
            coord! { x: 0.0, y: 0.0 },
            coord! { x: 0.01, y: 0.0 },
            coord! { x: 0.01, y: 0.01 },
            coord! { x: 0.0, y: 0.01 },
            coord! { x: 0.0, y: 0.0 },
        ]);
        let hole = LineString::from(vec![
            coord! { x: 0.002, y: 0.002 },
            coord! { x: 0.008, y: 0.002 },
            coord! { x: 0.008, y: 0.008 },
            coord! { x: 0.002, y: 0.008 },
            coord! { x: 0.002, y: 0.002 },
        ]);
        let solid = Polygon::new(outer.clone(), vec![]);
        let holed = Polygon::new(outer, vec![hole]);

        let (a_solid, _) = geodesic_polygon_area_perimeter(&solid);
        let (a_holed, p_holed) = geodesic_polygon_area_perimeter(&holed);
        // Furo tem 60% x 60% = 36% da área externa -> área líquida ~ 64%.
        assert!((a_holed / a_solid - 0.64).abs() < 0.01);
        assert!(p_holed > 4000.0);
    }
}
