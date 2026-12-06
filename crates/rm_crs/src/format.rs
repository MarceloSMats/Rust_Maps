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
}

impl CoordFormat {
    pub const ALL: [Self; 2] = [Self::DecimalDegrees, Self::Dms];

    /// Rótulo em português para menus.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::DecimalDegrees => "Graus decimais",
            Self::Dms => "Graus, minutos e segundos",
        }
    }
}

/// Formata uma coordenada no formato escolhido (latitude primeiro, como no Google Earth).
#[must_use]
pub fn format_lonlat(ll: LonLat, fmt: CoordFormat) -> String {
    match fmt {
        CoordFormat::DecimalDegrees => format!("{:.6}, {:.6}", ll.lat, ll.lon),
        CoordFormat::Dms => {
            let lat = dms(ll.lat, if ll.lat < 0.0 { 'S' } else { 'N' }, 2);
            let lon = dms(ll.lon, if ll.lon < 0.0 { 'O' } else { 'L' }, 3);
            format!("{lat}  {lon}")
        }
    }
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
}
