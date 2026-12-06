//! Web Mercator (EPSG:3857) em coordenadas "unitárias".
//!
//! O mundo é mapeado para o quadrado `[0, 1] x [0, 1]`, com `(0, 0)` no
//! canto noroeste (lon -180°, lat ~85,05°) — a mesma convenção dos tiles XYZ.

use crate::LonLat;
use std::f64::consts::PI;

/// Latitude máxima representável em Web Mercator.
pub const MAX_LAT: f64 = 85.051_128_779_806_59;

/// Raio do esfera usado pelo Web Mercator (semieixo maior do WGS84), em metros.
pub const EARTH_RADIUS_M: f64 = 6_378_137.0;

/// Circunferência equatorial, em metros.
pub const EARTH_CIRCUMFERENCE_M: f64 = 2.0 * PI * EARTH_RADIUS_M;

/// Converte lon/lat para coordenadas unitárias de Web Mercator.
/// Latitudes fora de ±[`MAX_LAT`] são limitadas.
#[must_use]
pub fn lonlat_to_unit(ll: LonLat) -> (f64, f64) {
    let lat = ll.lat.clamp(-MAX_LAT, MAX_LAT).to_radians();
    let x = (ll.lon + 180.0) / 360.0;
    let y = (1.0 - (lat.tan() + 1.0 / lat.cos()).ln() / PI) / 2.0;
    (x, y)
}

/// Converte coordenadas unitárias de Web Mercator para lon/lat.
#[must_use]
pub fn unit_to_lonlat(x: f64, y: f64) -> LonLat {
    let lon = x * 360.0 - 180.0;
    let n = PI * (1.0 - 2.0 * y);
    let lat = n.sinh().atan().to_degrees();
    LonLat::new(lon, lat)
}

/// Tamanho do mundo em pixels para um nível de zoom (fracionário) e tamanho de tile.
#[must_use]
pub fn world_size_px(zoom: f64, tile_size: f64) -> f64 {
    tile_size * zoom.exp2()
}

/// Resolução no terreno (metros por pixel) numa latitude e zoom.
#[must_use]
pub fn ground_resolution(lat: f64, zoom: f64, tile_size: f64) -> f64 {
    let lat = lat.clamp(-MAX_LAT, MAX_LAT).to_radians();
    lat.cos() * EARTH_CIRCUMFERENCE_M / world_size_px(zoom, tile_size)
}

/// Normaliza uma longitude para o intervalo `[-180, 180)`.
#[must_use]
pub fn wrap_lon(lon: f64) -> f64 {
    (lon + 180.0).rem_euclid(360.0) - 180.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f64, b: f64, eps: f64) -> bool {
        (a - b).abs() < eps
    }

    #[test]
    fn origem_no_centro() {
        let (x, y) = lonlat_to_unit(LonLat::new(0.0, 0.0));
        assert!(approx(x, 0.5, 1e-12));
        assert!(approx(y, 0.5, 1e-12));
    }

    #[test]
    fn cantos_do_mundo() {
        let (x, y) = lonlat_to_unit(LonLat::new(-180.0, MAX_LAT));
        assert!(approx(x, 0.0, 1e-12));
        assert!(approx(y, 0.0, 1e-9));
        let (x, y) = lonlat_to_unit(LonLat::new(180.0, -MAX_LAT));
        assert!(approx(x, 1.0, 1e-12));
        assert!(approx(y, 1.0, 1e-9));
    }

    #[test]
    fn ida_e_volta() {
        for &(lon, lat) in &[(-46.633_308, -23.550_520), (139.69, 35.68), (0.0, 80.0)] {
            let (x, y) = lonlat_to_unit(LonLat::new(lon, lat));
            let ll = unit_to_lonlat(x, y);
            assert!(approx(ll.lon, lon, 1e-9));
            assert!(approx(ll.lat, lat, 1e-9));
        }
    }

    #[test]
    fn resolucao_no_equador_zoom_zero() {
        // 40.075.016,686 m / 256 px
        assert!(approx(
            ground_resolution(0.0, 0.0, 256.0),
            156_543.033_928,
            1e-3
        ));
    }

    #[test]
    fn longitude_normalizada() {
        assert!(approx(wrap_lon(190.0), -170.0, 1e-12));
        assert!(approx(wrap_lon(-190.0), 170.0, 1e-12));
        assert!(approx(wrap_lon(45.0), 45.0, 1e-12));
    }
}
