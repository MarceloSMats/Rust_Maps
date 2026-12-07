//! Formatação de coordenadas para exibição (PT-BR).

use crate::LonLat;

/// Formato de exibição de coordenadas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum CoordFormat {
    /// Graus decimais: `-23.550520, -46.633308`.
    #[default]
    DecimalDegrees,
    /// Graus, minutos e segundos: `23°33'01.87" S  46°37'59.91" O`.
    Dms,
    /// Coordenadas métricas `UTM` (`WGS 84` / `SIRGAS 2000`): `23S  333288.45E  7394575.12N`.
    Utm,
}

impl CoordFormat {
    pub const ALL: [Self; 3] = [Self::DecimalDegrees, Self::Dms, Self::Utm];

    /// Rótulo em português para menus.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::DecimalDegrees => "Graus decimais",
            Self::Dms => "Graus, minutos e segundos",
            Self::Utm => "UTM (WGS 84 / SIRGAS 2000)",
        }
    }

    /// Avança ciclicamente entre `GD` -> `GMS` -> `UTM` -> `GD`.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::DecimalDegrees => Self::Dms,
            Self::Dms => Self::Utm,
            Self::Utm => Self::DecimalDegrees,
        }
    }
}

/// Formata uma coordenada no formato escolhido (latitude primeiro para GD/GMS, zona+E+N para UTM).
#[must_use]
pub fn format_lonlat(ll: LonLat, fmt: CoordFormat) -> String {
    match fmt {
        CoordFormat::DecimalDegrees => format!("{:.6}, {:.6}", ll.lat, ll.lon),
        CoordFormat::Dms => {
            let lat = dms(ll.lat, if ll.lat < 0.0 { 'S' } else { 'N' }, 2);
            let lon = dms(ll.lon, if ll.lon < 0.0 { 'O' } else { 'L' }, 3);
            format!("{lat}  {lon}")
        }
        CoordFormat::Utm => format_utm(ll),
    }
}

/// Formata `ll` em `UTM` usando projeção Transversa de Mercator direta sobre `WGS 84`.
fn format_utm(ll: LonLat) -> String {
    const SEMI_MAJOR_A: f64 = 6_378_137.0;
    const FLATTENING: f64 = 1.0 / 298.257_223_563;
    const ECC2: f64 = FLATTENING * (2.0 - FLATTENING);
    const ECC4: f64 = ECC2 * ECC2;
    const ECC6: f64 = ECC4 * ECC2;
    const ECC_PRIME2: f64 = ECC2 / (1.0 - ECC2);
    const SCALE_K0: f64 = 0.9996;

    if !ll.lat.is_finite() || !ll.lon.is_finite() || !(-80.0..=84.0).contains(&ll.lat) {
        return format!("Fora da faixa UTM ({:.6}, {:.6})", ll.lat, ll.lon);
    }

    let (zone, is_south) = crate::utm_zone_for_lonlat(ll);
    let hemi = if is_south { 'S' } else { 'N' };
    let lat_rad = ll.lat.to_radians();
    let lon_rad = ll.lon.clamp(-180.0, 180.0).to_radians();
    let central_meridian_rad = (f64::from(zone) * 6.0 - 183.0).to_radians();

    let sin_lat = lat_rad.sin();
    let cos_lat = lat_rad.cos();
    let tan_lat = lat_rad.tan();

    let nu = SEMI_MAJOR_A / (1.0 - ECC2 * sin_lat * sin_lat).sqrt();
    let tan_sq = tan_lat * tan_lat;
    let ecc_term = ECC_PRIME2 * cos_lat * cos_lat;
    let dlon_cos = cos_lat * (lon_rad - central_meridian_rad);

    let meridional_arc = SEMI_MAJOR_A
        * ((1.0 - ECC2 / 4.0 - 3.0 * ECC4 / 64.0 - 5.0 * ECC6 / 256.0) * lat_rad
            - (3.0 * ECC2 / 8.0 + 3.0 * ECC4 / 32.0 + 45.0 * ECC6 / 1024.0)
                * (2.0 * lat_rad).sin()
            + (15.0 * ECC4 / 256.0 + 45.0 * ECC6 / 1024.0) * (4.0 * lat_rad).sin()
            - (35.0 * ECC6 / 3072.0) * (6.0 * lat_rad).sin());

    let easting = SCALE_K0
        * nu
        * (dlon_cos
            + (1.0 - tan_sq + ecc_term) * dlon_cos.powi(3) / 6.0
            + (5.0 - 18.0 * tan_sq + tan_sq * tan_sq + 72.0 * ecc_term - 58.0 * ECC_PRIME2)
                * dlon_cos.powi(5)
                / 120.0)
        + 500_000.0;

    let mut northing = SCALE_K0
        * (meridional_arc
            + nu * tan_lat
                * (dlon_cos.powi(2) / 2.0
                    + (5.0 - tan_sq + 9.0 * ecc_term + 4.0 * ecc_term * ecc_term)
                        * dlon_cos.powi(4)
                        / 24.0
                    + (61.0 - 58.0 * tan_sq + tan_sq * tan_sq + 600.0 * ecc_term
                        - 330.0 * ECC_PRIME2)
                        * dlon_cos.powi(6)
                        / 720.0));
    if is_south {
        northing += 10_000_000.0;
    }

    format!("{zone}{hemi}  {easting:.2}E  {northing:.2}N")
}

/// Converte graus decimais em `DD°MM'SS.ss" H`, arredondando corretamente
/// (evita resultados como `59.999"` → `60.00"`).
fn dms(value: f64, hemisphere: char, deg_width: usize) -> String {
    // Trabalha em centésimos de segundo inteiros para arredondar uma única vez.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let total_cs = (value.abs() * 360_000.0).round() as u64;
    let deg = total_cs / 360_000;
    let min = (total_cs / 6_000) % 60;
    let cs = total_cs % 6_000;
    format!(
        "{deg:0deg_width$}°{min:02}'{:02}.{:02}\" {hemisphere}",
        cs / 100,
        cs % 100
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graus_decimais() {
        let s = format_lonlat(
            LonLat::new(-46.633_308, -23.550_520),
            CoordFormat::DecimalDegrees,
        );
        assert_eq!(s, "-23.550520, -46.633308");
    }

    #[test]
    fn gms_sao_paulo() {
        let s = format_lonlat(LonLat::new(-46.633_308, -23.550_520), CoordFormat::Dms);
        assert_eq!(s, "23°33'01.87\" S  046°37'59.91\" O");
    }

    #[test]
    fn gms_hemisferios_norte_leste() {
        let s = format_lonlat(LonLat::new(139.5, 35.25), CoordFormat::Dms);
        assert_eq!(s, "35°15'00.00\" N  139°30'00.00\" L");
    }

    #[test]
    fn gms_arredondamento_sem_60_segundos() {
        // 10° 59' 59.999" deve virar 11° 00' 00.00"
        let v = 10.0 + 59.0 / 60.0 + 59.999 / 3600.0;
        let s = format_lonlat(LonLat::new(0.0, v), CoordFormat::Dms);
        assert!(s.starts_with("11°00'00.00\" N"), "{s}");
    }

    #[test]
    fn coord_format_all_e_ciclo_next() {
        assert_eq!(
            CoordFormat::ALL,
            [
                CoordFormat::DecimalDegrees,
                CoordFormat::Dms,
                CoordFormat::Utm
            ]
        );
        assert_eq!(CoordFormat::DecimalDegrees.next(), CoordFormat::Dms);
        assert_eq!(CoordFormat::Dms.next(), CoordFormat::Utm);
        assert_eq!(CoordFormat::Utm.next(), CoordFormat::DecimalDegrees);
        assert_eq!(CoordFormat::Utm.label(), "UTM (WGS 84 / SIRGAS 2000)");
    }

    #[test]
    fn utm_bate_com_reprojector_hemisferio_sul_e_norte() {
        use crate::{CrsSpec, Reprojector, wgs84_utm_epsg};
        use geo_types::Coord;

        let casos = [
            (LonLat::new(-46.633_308, -23.550_520), "23S"),
            (LonLat::new(-47.8825, -15.7942), "23S"),
            (LonLat::new(-60.6758, 2.8235), "20N"),
            (LonLat::new(-0.1276, 51.5074), "30N"),
            (LonLat::new(139.6917, 35.6895), "54N"),
            (LonLat::new(-180.0, 0.0), "1N"),
            (LonLat::new(180.0, -1.0), "60S"),
        ];

        for (ll, esperado_prefixo) in casos {
            let formatted = format_lonlat(ll, CoordFormat::Utm);
            let parts: Vec<&str> = formatted.split_whitespace().collect();
            assert_eq!(parts.len(), 3, "formato inesperado: {formatted}");
            assert_eq!(parts[0], esperado_prefixo, "zona em {formatted}");

            let easting: f64 = parts[1]
                .strip_suffix('E')
                .expect("sufixo E")
                .parse()
                .expect("easting f64");
            let northing: f64 = parts[2]
                .strip_suffix('N')
                .expect("sufixo N")
                .parse()
                .expect("northing f64");

            let epsg = wgs84_utm_epsg(ll);
            let rep = Reprojector::from_wgs84(&CrsSpec::Epsg(epsg)).expect("reprojector");
            let proj_pt = rep
                .transform_coord(Coord {
                    x: ll.lon,
                    y: ll.lat,
                })
                .expect("transform");

            assert!(
                (easting - proj_pt.x).abs() < 0.05,
                "easting divergente para {ll:?}: {easting} vs {}",
                proj_pt.x
            );
            assert!(
                (northing - proj_pt.y).abs() < 0.05,
                "northing divergente para {ll:?}: {northing} vs {}",
                proj_pt.y
            );
        }
    }

    #[test]
    fn utm_fallback_seguro_fora_da_faixa_polar() {
        let sul = format_lonlat(LonLat::new(0.0, -85.0), CoordFormat::Utm);
        assert!(!sul.contains("NaN"), "{sul}");
        assert!(sul.starts_with("Fora da faixa UTM"), "{sul}");
        assert!(sul.contains("-85.000000"), "{sul}");

        let norte = format_lonlat(LonLat::new(15.0, 86.5), CoordFormat::Utm);
        assert!(!norte.contains("NaN"), "{norte}");
        assert!(norte.starts_with("Fora da faixa UTM"), "{norte}");
        assert!(norte.contains("86.500000"), "{norte}");
    }
}
