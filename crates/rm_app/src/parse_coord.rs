//! Interpretação de coordenadas digitadas na barra de pesquisa (`DD`, `GMS/DMS` e `UTM`).

use geo_types::Coord;
use rm_crs::{CrsSpec, LonLat, Reprojector};

/// Formato identificado em uma consulta de coordenada.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoordInputKind {
    DecimalDegrees,
    Dms,
    Utm,
}

/// Resultado da interpretação de uma coordenada com seu formato de origem.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedCoord {
    pub lonlat: LonLat,
    pub kind: CoordInputKind,
}

/// Tenta interpretar uma string como coordenada (`DD`, `GMS/DMS` ou `UTM`),
/// retornando `LonLat` em `WGS84` junto com o tipo identificado.
pub fn parse_coord_query(input: &str) -> Option<ParsedCoord> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some(lonlat) = parse_utm(trimmed) {
        return Some(ParsedCoord {
            lonlat,
            kind: CoordInputKind::Utm,
        });
    }

    if let Some(lonlat) = parse_dms(trimmed) {
        return Some(ParsedCoord {
            lonlat,
            kind: CoordInputKind::Dms,
        });
    }

    if let Some(lonlat) = parse_dd(trimmed) {
        return Some(ParsedCoord {
            lonlat,
            kind: CoordInputKind::DecimalDegrees,
        });
    }

    None
}

/// Tenta interpretar uma string como par `(latitude, longitude)` em `WGS84`.
///
/// Suporta graus decimais (`DD`), graus/minutos/segundos (`GMS/DMS`) e `UTM`.
#[cfg(test)]
pub fn parse_lonlat_query(input: &str) -> Option<LonLat> {
    parse_coord_query(input).map(|parsed| parsed.lonlat)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Axis {
    Lat,
    Lon,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hemi {
    North,
    South,
    East,
    West,
}

impl Hemi {
    fn from_char(ch: char) -> Option<Self> {
        match ch.to_ascii_uppercase() {
            'N' => Some(Self::North),
            'S' => Some(Self::South),
            'E' | 'L' => Some(Self::East),
            'W' | 'O' => Some(Self::West),
            _ => None,
        }
    }

    const fn axis(self) -> Axis {
        match self {
            Self::North | Self::South => Axis::Lat,
            Self::East | Self::West => Axis::Lon,
        }
    }

    const fn sign(self) -> f64 {
        match self {
            Self::North | Self::East => 1.0,
            Self::South | Self::West => -1.0,
        }
    }
}

fn validate_lonlat(lon: f64, lat: f64) -> Option<LonLat> {
    if !lat.is_finite() || !lon.is_finite() {
        return None;
    }
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
        return None;
    }
    Some(LonLat::new(lon, lat))
}

fn resolve_pair(
    a_val: f64,
    a_hemi: Option<Hemi>,
    b_val: f64,
    b_hemi: Option<Hemi>,
) -> Option<LonLat> {
    let (lat, lon) = match (a_hemi.map(Hemi::axis), b_hemi.map(Hemi::axis)) {
        (Some(Axis::Lat), Some(Axis::Lat)) | (Some(Axis::Lon), Some(Axis::Lon)) => return None,
        (Some(Axis::Lon), _) | (_, Some(Axis::Lat)) => (b_val, a_val),
        _ => (a_val, b_val),
    };
    validate_lonlat(lon, lat)
}

// ---------------------------------------------------------------------------
// Graus Decimais (DD)
// ---------------------------------------------------------------------------

fn parse_dd(input: &str) -> Option<LonLat> {
    let (raw_a, raw_b) = split_dd_pair(input)?;
    let (a_val, a_hemi) = parse_dd_part(raw_a)?;
    let (b_val, b_hemi) = parse_dd_part(raw_b)?;
    resolve_pair(a_val, a_hemi, b_val, b_hemi)
}

fn split_dd_pair(input: &str) -> Option<(&str, &str)> {
    if let Some((a, b)) = input.split_once(';') {
        if b.contains(';') {
            return None;
        }
        return Some((a.trim(), b.trim()));
    }

    if let Some(idx) = find_dd_separator_comma(input) {
        let a = input[..idx].trim();
        let b = input[idx + 1..].trim();
        if !a.is_empty() && !b.is_empty() {
            return Some((a, b));
        }
    }

    // Separação por espaços (ex.: "-23,55 -46,63" ou "23.55 S 46.63 O" ou "S 23.55 W 46.63")
    let tokens: Vec<&str> = input.split_whitespace().collect();
    match tokens.as_slice() {
        [a, b] => Some((a, b)),
        [a1, a2, b1, b2] => {
            if is_hemi_token(a1) && is_hemi_token(b1) {
                // Ambos prefixos não são fatias contíguas; tratamos via fallback abaixo?
                // Melhor: usar split por ponto médio entre tokens!
                let split_at = input.find(b1)?;
                let (left, right) = input.split_at(split_at);
                // Garante que `find(b1)` não achou dentro de `a1`/`a2`.
                let after_a2 = token_end_offset(input, a2)?;
                let (l, r) = input.split_at(after_a2);
                let _ = (left, right);
                Some((l.trim(), r.trim()))
            } else if is_hemi_token(a2) && is_hemi_token(b2) {
                let after_a2 = token_end_offset(input, a2)?;
                let (l, r) = input.split_at(after_a2);
                Some((l.trim(), r.trim()))
            } else {
                None
            }
        }
        [a1, a2, b] if is_hemi_token(a1) || is_hemi_token(a2) => {
            let after_a2 = token_end_offset(input, a2)?;
            let (l, r) = input.split_at(after_a2);
            Some((l.trim(), r.trim()))
        }
        [a, b1, b2] if is_hemi_token(b1) || is_hemi_token(b2) => {
            let after_a = token_end_offset(input, a)?;
            let (l, r) = input.split_at(after_a);
            Some((l.trim(), r.trim()))
        }
        _ => None,
    }
}

fn token_end_offset(full: &str, token: &str) -> Option<usize> {
    let base = full.as_ptr() as usize;
    let ptr = token.as_ptr() as usize;
    if ptr < base {
        return None;
    }
    let end = (ptr - base) + token.len();
    (end <= full.len()).then_some(end)
}

fn is_hemi_token(s: &str) -> bool {
    let mut chars = s.chars();
    matches!((chars.next(), chars.next()), (Some(c), None) if Hemi::from_char(c).is_some())
}

fn find_dd_separator_comma(input: &str) -> Option<usize> {
    let bytes = input.as_bytes();
    let has_dot = input.contains('.');
    let comma_indices: Vec<usize> = input.match_indices(',').map(|(i, _)| i).collect();
    if comma_indices.is_empty() {
        return None;
    }

    let mut non_decimal_commas = Vec::new();
    for &idx in &comma_indices {
        let prev_digit = idx > 0 && bytes[idx - 1].is_ascii_digit();
        let next_digit = idx + 1 < bytes.len() && bytes[idx + 1].is_ascii_digit();
        if !prev_digit || !next_digit || has_dot {
            non_decimal_commas.push(idx);
        }
    }

    if non_decimal_commas.len() == 1 {
        return Some(non_decimal_commas[0]);
    }
    if comma_indices.len() == 1 && !input.contains(char::is_whitespace) {
        return Some(comma_indices[0]);
    }
    None
}

fn parse_dd_part(raw: &str) -> Option<(f64, Option<Hemi>)> {
    let mut s = raw.trim();
    if s.is_empty() {
        return None;
    }

    let mut prefix_hemi = None;
    if let Some(first) = s.chars().next()
        && let Some(h) = Hemi::from_char(first)
    {
        prefix_hemi = Some(h);
        s = s[first.len_utf8()..].trim();
    }

    let mut suffix_hemi = None;
    if let Some(last) = s.chars().next_back()
        && let Some(h) = Hemi::from_char(last)
    {
        suffix_hemi = Some(h);
        s = s[..s.len() - last.len_utf8()].trim();
    }

    if prefix_hemi.is_some() && suffix_hemi.is_some() {
        return None;
    }
    let hemi = prefix_hemi.or(suffix_hemi);

    s = s.trim_end_matches('°').trim();
    if s.is_empty() {
        return None;
    }

    if hemi.is_some() && s.starts_with('-') {
        return None;
    }

    let val = parse_decimal(s)?;
    if !val.is_finite() {
        return None;
    }

    let signed = match hemi {
        Some(h) => val.abs() * h.sign(),
        None => val,
    };
    Some((signed, hemi))
}

fn parse_decimal(s: &str) -> Option<f64> {
    if s.is_empty() || s.contains(char::is_whitespace) {
        return None;
    }
    // Rejeita múltiplos pontos ou vírgulas.
    let dot_count = s.bytes().filter(|&b| b == b'.').count();
    let comma_count = s.bytes().filter(|&b| b == b',').count();
    if dot_count + comma_count > 1 {
        return None;
    }
    let normalized = s.replace(',', ".");
    normalized.parse::<f64>().ok()
}

// ---------------------------------------------------------------------------
// Graus, Minutos e Segundos (GMS / DMS)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
enum DmsToken {
    Sign(f64),
    Num(f64),
    Deg,
    Min,
    Sec,
    Hemi(Hemi),
    Sep,
}

struct DmsCoord {
    val: f64,
    hemi: Option<Hemi>,
    parts_count: u8,
    has_unit: bool,
}

fn parse_dms(input: &str) -> Option<LonLat> {
    let tokens = tokenize_dms(input)?;
    let has_unit_marker = tokens
        .iter()
        .any(|t| matches!(t, DmsToken::Deg | DmsToken::Min | DmsToken::Sec));

    let mut pos = 0;
    let first = parse_dms_coord(&tokens, &mut pos)?;
    if matches!(tokens.get(pos), Some(DmsToken::Sep)) {
        pos += 1;
    }
    let second = parse_dms_coord(&tokens, &mut pos)?;
    if pos != tokens.len() {
        return None;
    }

    if first.parts_count < 2 && second.parts_count < 2 {
        return None;
    }

    let both_multi = first.parts_count >= 2 && second.parts_count >= 2;
    let has_three = first.parts_count == 3 || second.parts_count == 3;
    if !has_unit_marker && !has_three {
        return None;
    }
    if !(both_multi || first.has_unit && second.has_unit) {
        return None;
    }

    resolve_pair(first.val, first.hemi, second.val, second.hemi)
}

fn tokenize_dms(input: &str) -> Option<Vec<DmsToken>> {
    let mut tokens = Vec::new();
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];
        if ch.is_whitespace() {
            i += 1;
            continue;
        }
        match ch {
            '+' => {
                tokens.push(DmsToken::Sign(1.0));
                i += 1;
            }
            '-' => {
                tokens.push(DmsToken::Sign(-1.0));
                i += 1;
            }
            '°' | 'º' => {
                tokens.push(DmsToken::Deg);
                i += 1;
            }
            '\'' | '′' => {
                if ch == '\'' && chars.get(i + 1) == Some(&'\'') {
                    tokens.push(DmsToken::Sec);
                    i += 2;
                } else {
                    tokens.push(DmsToken::Min);
                    i += 1;
                }
            }
            '"' | '″' => {
                tokens.push(DmsToken::Sec);
                i += 1;
            }
            ';' | ',' => {
                tokens.push(DmsToken::Sep);
                i += 1;
            }
            c if c.is_ascii_digit() => {
                let (num, next_i) = read_dms_number(&chars, i)?;
                tokens.push(DmsToken::Num(num));
                i = next_i;
            }
            c if c.is_alphabetic() => {
                // Hemisfério isolado (não parte de uma palavra).
                if chars.get(i + 1).is_some_and(|n| n.is_alphabetic()) {
                    return None;
                }
                let hemi = Hemi::from_char(c)?;
                tokens.push(DmsToken::Hemi(hemi));
                i += 1;
            }
            _ => return None,
        }
    }

    Some(tokens)
}

fn read_dms_number(chars: &[char], start: usize) -> Option<(f64, usize)> {
    let mut i = start;
    let mut buf = String::new();
    let mut has_sep = false;

    while i < chars.len() {
        let c = chars[i];
        if c.is_ascii_digit() {
            buf.push(c);
            i += 1;
        } else if (c == '.' || c == ',')
            && !has_sep
            && chars.get(i + 1).is_some_and(char::is_ascii_digit)
        {
            has_sep = true;
            buf.push('.');
            i += 1;
        } else {
            break;
        }
    }

    let val = buf.parse::<f64>().ok()?;
    val.is_finite().then_some((val, i))
}

fn parse_dms_coord(tokens: &[DmsToken], pos: &mut usize) -> Option<DmsCoord> {
    let mut lead_sign = None;
    let mut lead_hemi = None;

    match tokens.get(*pos) {
        Some(DmsToken::Sign(s)) => {
            lead_sign = Some(*s);
            *pos += 1;
        }
        Some(DmsToken::Hemi(h)) => {
            lead_hemi = Some(*h);
            *pos += 1;
        }
        _ => {}
    }

    let DmsToken::Num(deg) = *tokens.get(*pos)? else {
        return None;
    };
    *pos += 1;

    let mut has_unit = false;
    if matches!(tokens.get(*pos), Some(DmsToken::Deg)) {
        has_unit = true;
        *pos += 1;
    }

    let (min, sec) = read_min_sec(tokens, pos, &mut has_unit)?;

    let mut trail_hemi = None;
    if matches!(tokens.get(*pos), Some(DmsToken::Hemi(_))) {
        if lead_hemi.is_some() || lead_sign.is_some() {
            return None;
        }
        if let Some(DmsToken::Hemi(h)) = tokens.get(*pos) {
            trail_hemi = Some(*h);
            *pos += 1;
        }
    }

    let hemi = lead_hemi.or(trail_hemi);
    let sign = match (lead_sign, hemi) {
        (Some(s), None) => s,
        (None, Some(h)) => h.sign(),
        (None, None) => 1.0,
        (Some(_), Some(_)) => return None,
    };

    let parts_count = 1 + u8::from(min.is_some()) + u8::from(sec.is_some());
    let m_val = min.unwrap_or(0.0);
    let s_val = sec.unwrap_or(0.0);
    if !(0.0..60.0).contains(&m_val) || !(0.0..60.0).contains(&s_val) {
        return None;
    }

    let abs_deg = deg + m_val / 60.0 + s_val / 3600.0;
    Some(DmsCoord {
        val: abs_deg * sign,
        hemi,
        parts_count,
        has_unit,
    })
}

fn read_min_sec(
    tokens: &[DmsToken],
    pos: &mut usize,
    has_unit: &mut bool,
) -> Option<(Option<f64>, Option<f64>)> {
    let mut min = None;
    let mut sec = None;

    if let Some(DmsToken::Num(m)) = tokens.get(*pos).copied() {
        min = Some(m);
        *pos += 1;
        let saw_min_unit = matches!(tokens.get(*pos), Some(DmsToken::Min));
        if saw_min_unit {
            *has_unit = true;
            *pos += 1;
        }

        // Se vimos `'` e o próximo número já vem seguido de `°`, ele pertence à 2ª coordenada.
        let next_starts_deg = matches!(
            (tokens.get(*pos), tokens.get(*pos + 1)),
            (Some(DmsToken::Num(_)), Some(DmsToken::Deg))
        );
        if !next_starts_deg && let Some(DmsToken::Num(s)) = tokens.get(*pos).copied() {
            sec = Some(s);
            *pos += 1;
            if matches!(tokens.get(*pos), Some(DmsToken::Sec)) {
                *has_unit = true;
                *pos += 1;
            }
        }
    }

    if min.is_none()
        && sec.is_none()
        && matches!(tokens.get(*pos), Some(DmsToken::Min | DmsToken::Sec))
    {
        return None;
    }

    Some((min, sec))
}

// ---------------------------------------------------------------------------
// UTM (Zonas WGS 84 + Bandas MGRS / N / S / Sul / Norte)
// ---------------------------------------------------------------------------

fn parse_utm(input: &str) -> Option<LonLat> {
    let tokens = tokenize_utm(input);
    if tokens.len() < 3 {
        return None;
    }

    let mut idx = 0;
    if tokens[idx].eq_ignore_ascii_case("UTM") || tokens[idx].eq_ignore_ascii_case("UTM:") {
        idx += 1;
    }
    if tokens.len().saturating_sub(idx) < 3 {
        return None;
    }

    let (zone, south, consumed) = parse_utm_zone_and_hemi(&tokens[idx..])?;
    idx += consumed;

    let remaining = &tokens[idx..];
    if remaining.len() != 2 {
        return None;
    }

    let (easting, northing) = parse_utm_en(remaining[0].as_str(), remaining[1].as_str())?;
    if !easting.is_finite()
        || !northing.is_finite()
        || !(100_000.0..=900_000.0).contains(&easting)
        || !(0.0..=10_000_000.0).contains(&northing)
    {
        return None;
    }

    let epsg = if south { 32700 + zone } else { 32600 + zone };
    let reproj = Reprojector::to_wgs84(&CrsSpec::Epsg(epsg)).ok()?;
    let out = reproj
        .transform_coord(Coord {
            x: easting,
            y: northing,
        })
        .ok()?;
    validate_lonlat(out.x, out.y)
}

fn tokenize_utm(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in input.replace(';', " ").split_whitespace() {
        let trimmed = raw.trim_matches(',');
        if trimmed.is_empty() {
            continue;
        }
        // Ex.: "23S,333123,7394567" ou "333123,7394567"
        if should_split_utm_comma(trimmed) {
            for part in trimmed.split(',') {
                let p = part.trim();
                if !p.is_empty() {
                    out.push(p.to_owned());
                }
            }
        } else {
            out.push(trimmed.to_owned());
        }
    }
    out
}

fn should_split_utm_comma(token: &str) -> bool {
    let commas = token.bytes().filter(|&b| b == b',').count();
    if commas == 0 {
        return false;
    }
    if commas >= 2 {
        return true;
    }
    // Com uma única vírgula: se não é um único número decimal simples (ex.: "23S,333123" ou
    // "333123,7394567" com >= 6 dígitos à direita), trata vírgula como separador.
    if let Some((left, right)) = token.split_once(',') {
        let left_is_num = left.chars().all(|c| c.is_ascii_digit());
        let right_is_num = right.chars().all(|c| c.is_ascii_digit());
        if !left_is_num || !right_is_num {
            return true;
        }
        if left.len() >= 5 && right.len() >= 6 {
            return true;
        }
    }
    false
}

fn parse_utm_zone_and_hemi(tokens: &[String]) -> Option<(u16, bool, usize)> {
    let first = tokens.first()?.as_str();
    let split_pos = first
        .char_indices()
        .find(|(_, c)| !c.is_ascii_digit())
        .map_or(first.len(), |(i, _)| i);

    if split_pos == 0 {
        return None;
    }

    let zone = first[..split_pos].parse::<u16>().ok()?;
    if !(1..=60).contains(&zone) {
        return None;
    }

    let suffix = first[split_pos..].trim();
    if !suffix.is_empty() {
        let south = parse_utm_band_or_hemi(suffix)?;
        return Some((zone, south, 1));
    }

    let second = tokens.get(1)?.as_str();
    let south = parse_utm_band_or_hemi(second)?;
    Some((zone, south, 2))
}

/// Interpreta letra/palavra de hemisfério ou banda MGRS.
///
/// Convenção adotada:
/// - `S` / `SUL` / `SOUTH` => Hemisfério Sul (padrão brasileiro/SIGEF, ex.: `23S`).
/// - `N` / `NORTE` / `NORTH` => Hemisfério Norte.
/// - Bandas MGRS `C..=M` (exceto `I`) => Sul; `P..=X` (exceto `O`, `S`) => Norte.
fn parse_utm_band_or_hemi(raw: &str) -> Option<bool> {
    let upper = raw.trim().to_ascii_uppercase();
    match upper.as_str() {
        "S" | "SUL" | "SOUTH" => Some(true),
        "N" | "NORTE" | "NORTH" => Some(false),
        _ => {
            let mut chars = upper.chars();
            let ch = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            match ch {
                'C'..='M' if ch != 'I' => Some(true),
                'P'..='X' if ch != 'O' && ch != 'S' => Some(false),
                _ => None,
            }
        }
    }
}

fn parse_utm_en(a: &str, b: &str) -> Option<(f64, f64)> {
    let pa = parse_utm_scalar(a)?;
    let pb = parse_utm_scalar(b)?;

    match (pa.0, pb.0) {
        (Some(Axis::Lon) | None, Some(Axis::Lat) | None) => Some((pa.1, pb.1)),
        (Some(Axis::Lat) | None, Some(Axis::Lon)) | (Some(Axis::Lat), None) => Some((pb.1, pa.1)),
        _ => None,
    }
}

fn parse_utm_scalar(raw: &str) -> Option<(Option<Axis>, f64)> {
    let s = raw.trim();
    let upper = s.to_ascii_uppercase();

    let (axis, num_str) = if let Some(rest) = strip_any_prefix(&upper, &["E=", "E:", "X=", "X:"]) {
        (Some(Axis::Lon), rest)
    } else if let Some(rest) = strip_any_prefix(&upper, &["N=", "N:", "Y=", "Y:"]) {
        (Some(Axis::Lat), rest)
    } else if upper.ends_with('E') && upper.len() > 1 {
        (Some(Axis::Lon), &upper[..upper.len() - 1])
    } else if upper.ends_with('N') && upper.len() > 1 {
        (Some(Axis::Lat), &upper[..upper.len() - 1])
    } else {
        (None, upper.as_str())
    };

    let clean = num_str.trim().trim_end_matches('M').trim();
    let val = parse_decimal(clean)?;
    Some((axis, val))
}

fn strip_any_prefix<'a>(s: &'a str, prefixes: &[&str]) -> Option<&'a str> {
    for p in prefixes {
        if let Some(rest) = s.strip_prefix(p) {
            return Some(rest);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() < tol
    }

    #[test]
    fn aceita_virgula_separadora_padrao() {
        let ll = parse_lonlat_query("-23.550520, -46.633308").expect("deve interpretar");
        assert!(approx(ll.lat, -23.550_520, 1e-9));
        assert!(approx(ll.lon, -46.633_308, 1e-9));
    }

    #[test]
    fn aceita_ponto_e_virgula_com_virgula_decimal() {
        let ll = parse_lonlat_query("-23,55; -46,63").expect("deve interpretar");
        assert!(approx(ll.lat, -23.55, 1e-9));
        assert!(approx(ll.lon, -46.63, 1e-9));
    }

    #[test]
    fn aceita_espaco_com_virgula_decimal() {
        let ll = parse_lonlat_query("-15,7942 -47,8822").expect("deve interpretar");
        assert!(approx(ll.lat, -15.7942, 1e-9));
        assert!(approx(ll.lon, -47.8822, 1e-9));
    }

    #[test]
    fn aceita_dd_com_hemisferios_pt_br_e_en() {
        let p1 = parse_coord_query("23.5505S 46.6333O").expect("DD com sufixo PT-BR");
        assert_eq!(p1.kind, CoordInputKind::DecimalDegrees);
        assert!(approx(p1.lonlat.lat, -23.5505, 1e-6));
        assert!(approx(p1.lonlat.lon, -46.6333, 1e-6));

        let p2 = parse_coord_query("S 23,5505°, W 46,6333°").expect("DD com prefixo");
        assert_eq!(p2.kind, CoordInputKind::DecimalDegrees);
        assert!(approx(p2.lonlat.lat, -23.5505, 1e-6));
        assert!(approx(p2.lonlat.lon, -46.6333, 1e-6));

        let p3 = parse_coord_query("35.6895N, 139.6917L").expect("DD Norte/Leste");
        assert_eq!(p3.kind, CoordInputKind::DecimalDegrees);
        assert!(approx(p3.lonlat.lat, 35.6895, 1e-6));
        assert!(approx(p3.lonlat.lon, 139.6917, 1e-6));

        // Ordem invertida (Lon primeiro, Lat depois) resolvida pelos hemisférios.
        let p4 = parse_coord_query("46.6333O, 23.5505S").expect("DD ordem lon/lat");
        assert!(approx(p4.lonlat.lat, -23.5505, 1e-6));
        assert!(approx(p4.lonlat.lon, -46.6333, 1e-6));
    }

    #[test]
    fn aceita_gms_en_e_pt_br() {
        let p1 = parse_coord_query(r#"23°33'01.8"S 46°37'59.9"W"#).expect("GMS EN compacto");
        assert_eq!(p1.kind, CoordInputKind::Dms);
        assert!(approx(p1.lonlat.lat, -23.5505, 1e-4));
        assert!(approx(p1.lonlat.lon, -46.633_305, 1e-4));

        let p2 = parse_coord_query(r#"23° 33' 01,8" S, 46° 38' 00" O"#).expect("GMS PT-BR");
        assert_eq!(p2.kind, CoordInputKind::Dms);
        assert!(approx(p2.lonlat.lat, -23.5505, 1e-4));
        assert!(approx(p2.lonlat.lon, -46.633_333, 1e-4));

        let p3 = parse_coord_query("23 33 01.8 S 46 38 00 W").expect("GMS separado por espaço");
        assert_eq!(p3.kind, CoordInputKind::Dms);
        assert!(approx(p3.lonlat.lat, -23.5505, 1e-4));
        assert!(approx(p3.lonlat.lon, -46.633_333, 1e-4));
    }

    #[test]
    fn aceita_utm_sul_norte_e_banda_mgrs() {
        let sp_s = parse_coord_query("23S 333123 7394567").expect("UTM 23S");
        assert_eq!(sp_s.kind, CoordInputKind::Utm);
        assert!(approx(sp_s.lonlat.lat, -23.55, 0.02));
        assert!(approx(sp_s.lonlat.lon, -46.63, 0.02));

        let sp_k = parse_coord_query("23K 333123 7394567").expect("UTM 23K MGRS");
        assert_eq!(sp_k.kind, CoordInputKind::Utm);
        assert!(approx(sp_k.lonlat.lat, sp_s.lonlat.lat, 1e-9));
        assert!(approx(sp_k.lonlat.lon, sp_s.lonlat.lon, 1e-9));

        let sp_labeled = parse_coord_query("UTM 23S E=333123 N=7394567").expect("UTM rotulado E/N");
        assert_eq!(sp_labeled.kind, CoordInputKind::Utm);
        assert!(approx(sp_labeled.lonlat.lat, sp_s.lonlat.lat, 1e-9));

        let sp_semicolon =
            parse_coord_query("23 Sul; 333123; 7394567").expect("UTM 23 Sul com ponto e vírgula");
        assert!(approx(sp_semicolon.lonlat.lat, sp_s.lonlat.lat, 1e-9));

        // Hemisfério Norte (ex.: Londres, zona 30U ou 30N, E=699335, N=5710164 -> ~51.507, -0.127)
        let london_n = parse_coord_query("30N 699335 5710164").expect("UTM 30N");
        assert_eq!(london_n.kind, CoordInputKind::Utm);
        assert!(approx(london_n.lonlat.lat, 51.507, 0.02));
        assert!(approx(london_n.lonlat.lon, -0.127, 0.02));

        let london_u = parse_coord_query("30U 699335 5710164").expect("UTM 30U MGRS");
        assert!(approx(london_u.lonlat.lat, london_n.lonlat.lat, 1e-9));
    }

    #[test]
    fn rejeita_fora_de_faixa_ou_texto() {
        assert!(parse_lonlat_query("").is_none());
        assert!(parse_lonlat_query("São Paulo").is_none());
        assert!(parse_lonlat_query("95.0, -46.0").is_none());
        assert!(parse_lonlat_query("-23.5, 185.0").is_none());
        assert!(parse_lonlat_query("-23.5, -46.6, 10.0").is_none());
        assert!(parse_lonlat_query("NaN, 0.0").is_none());
        assert!(parse_coord_query("99S 333123 7394567").is_none());
        assert!(parse_coord_query("23I 333123 7394567").is_none());
    }

    #[test]
    fn roundtrip_format_lonlat_utm_com_parse_coord_query() {
        let casos = [
            LonLat::new(-46.633_308, -23.550_520),
            LonLat::new(-47.8825, -15.7942),
            LonLat::new(-60.6758, 2.8235),
            LonLat::new(-0.1276, 51.5074),
        ];
        for ll in casos {
            let formatted = rm_crs::format_lonlat(ll, rm_crs::CoordFormat::Utm);
            let parsed = parse_coord_query(&formatted).expect("deve interpretar UTM formatado");
            assert_eq!(parsed.kind, CoordInputKind::Utm, "{formatted}");
            assert!(
                approx(parsed.lonlat.lat, ll.lat, 1e-4),
                "lat divergente para {formatted}: {} vs {}",
                parsed.lonlat.lat,
                ll.lat
            );
            assert!(
                approx(parsed.lonlat.lon, ll.lon, 1e-4),
                "lon divergente para {formatted}: {} vs {}",
                parsed.lonlat.lon,
                ll.lon
            );
        }
    }
}
