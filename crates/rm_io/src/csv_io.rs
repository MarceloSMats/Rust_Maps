//! Leitura e inspeção de arquivos `CSV`/`TSV` com coordenadas `Lat/Lon` ou `WKT`.

use crate::encoding::{TextEncoding, decode_text, detect_bytes_encoding};
use crate::{
    ImportError, ImportProgress, ImportResult, default_style, pick_feature_name,
    reproject_features_to_wgs84_with_progress, single_layer_result,
};
use geo_types::{Geometry, Point};
use rm_core::{AttrValue, Feature, FeatureId, VectorLayer};
use rm_crs::CrsSpec;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use wkt::TryFromWkt;

/// Modo de interpretação geométrica das colunas do `CSV`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CsvGeometryMode {
    LatLon {
        lon_col: usize,
        lat_col: usize,
        decimal_comma: bool,
    },
    Wkt {
        wkt_col: usize,
    },
}

/// Resultado da pré-inspeção de um arquivo `CSV`/`TSV`.
#[derive(Debug, Clone)]
pub struct CsvInspection {
    pub path: PathBuf,
    pub layer_name: String,
    pub encoding: TextEncoding,
    pub delimiter: u8,
    pub has_headers: bool,
    pub headers: Vec<String>,
    pub preview_rows: Vec<Vec<String>>,
    pub suggested_mode: Option<CsvGeometryMode>,
}

/// Parâmetros escolhidos no assistente para importar um `CSV`.
#[derive(Debug, Clone)]
pub struct CsvOptions {
    pub encoding: TextEncoding,
    pub delimiter: u8,
    pub has_headers: bool,
    pub geometry_mode: CsvGeometryMode,
    pub crs: CrsSpec,
    pub layer_name: Option<String>,
    pub style_index: usize,
}

/// Inspeciona codificação, delimitador, cabeçalhos, amostra de linhas e colunas geométricas sugeridas.
pub fn inspect_csv(
    path: &Path,
    encoding_override: Option<TextEncoding>,
    delimiter_override: Option<u8>,
) -> Result<CsvInspection, ImportError> {
    let raw = fs::read(path)?;
    let sample_len = raw.len().min(64 * 1024);
    let encoding = encoding_override.unwrap_or_else(|| detect_bytes_encoding(&raw[..sample_len]).0);
    let decoded = decode_text(&raw[..sample_len], encoding);
    let delimiter = delimiter_override.unwrap_or_else(|| detect_delimiter(&decoded));

    let mut rdr = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .has_headers(false)
        .flexible(true)
        .from_reader(decoded.as_bytes());

    let mut all_rows: Vec<Vec<String>> = Vec::new();
    for rec in rdr.records().take(9) {
        let rec = rec.map_err(|e| ImportError::Csv(e.to_string()))?;
        all_rows.push(rec.iter().map(|s| s.trim().to_owned()).collect());
    }

    let (headers, preview_rows, has_headers) = if let Some(first) = all_rows.first() {
        let rest = all_rows[1..].to_vec();
        (first.clone(), rest, true)
    } else {
        (Vec::new(), Vec::new(), true)
    };

    let suggested_mode = suggest_geometry_mode(&headers, &preview_rows, delimiter);
    let layer_name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Camada CSV")
        .to_owned();

    Ok(CsvInspection {
        path: path.to_path_buf(),
        layer_name,
        encoding,
        delimiter,
        has_headers,
        headers,
        preview_rows,
        suggested_mode,
    })
}

/// Importa um arquivo `CSV` para `VectorLayer` reprojetando as feições para `WGS 84`.
pub fn import_csv(path: &Path, options: &CsvOptions) -> Result<ImportResult, ImportError> {
    import_csv_with_progress(path, options, None)
}

/// Importa um arquivo `CSV` reportando progresso lock-free baseado em bytes lidos e reprojeção.
pub fn import_csv_with_progress(
    path: &Path,
    options: &CsvOptions,
    progress: Option<&ImportProgress>,
) -> Result<ImportResult, ImportError> {
    let raw = fs::read(path)?;
    let decoded = decode_text(&raw, options.encoding);
    let total_bytes = decoded.len();
    let layer_name = options.layer_name.clone().unwrap_or_else(|| {
        path.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Camada CSV")
            .to_owned()
    });

    let mut rdr = csv::ReaderBuilder::new()
        .delimiter(options.delimiter)
        .has_headers(options.has_headers)
        .flexible(true)
        .from_reader(decoded.as_bytes());

    let headers: Vec<String> = if options.has_headers {
        rdr.headers()
            .map_err(|e| ImportError::Csv(e.to_string()))?
            .iter()
            .map(|s| s.trim().to_owned())
            .collect()
    } else {
        Vec::new()
    };

    let needs_reproj = !matches!(options.crs, CrsSpec::Epsg(4326));
    let read_end = if needs_reproj { 0.60 } else { 1.0 };

    let mut features = Vec::new();
    let mut skipped_parse = 0usize;

    for (idx, rec_res) in rdr.records().enumerate() {
        let Ok(rec) = rec_res else {
            skipped_parse += 1;
            continue;
        };

        if let Some(p) = progress
            && total_bytes > 0
            && (total_bytes <= 64 * 1024 || idx.trailing_zeros() >= 6)
            && let Some(pos) = rec.position()
        {
            let byte_pos = usize::try_from(pos.byte()).unwrap_or(total_bytes);
            p.set_range_step(byte_pos, total_bytes, 0.0, read_end);
        }

        let Some(geometry) = parse_row_geometry(&rec, options.geometry_mode) else {
            skipped_parse += 1;
            continue;
        };

        let mut attrs = BTreeMap::new();
        for (col_idx, cell) in rec.iter().enumerate() {
            if is_geometry_column(col_idx, options.geometry_mode) {
                continue;
            }
            let key = headers
                .get(col_idx)
                .filter(|h| !h.is_empty())
                .cloned()
                .unwrap_or_else(|| format!("col_{}", col_idx + 1));
            let val = parse_csv_attr(cell);
            attrs.insert(key, val);
        }

        let name = pick_feature_name(&attrs, &layer_name, idx);
        features.push(Feature {
            id: FeatureId::new(),
            name,
            description: String::new(),
            geometry,
            attributes: attrs,
            style_override: None,
            label_override: None,
            icon_href: None,
        });
    }

    if let Some(p) = progress {
        p.set_fraction(read_end);
    }

    let skipped_reproj = reproject_features_to_wgs84_with_progress(
        &mut features,
        &options.crs,
        progress,
        read_end,
        1.0,
    )?;
    let skipped_total = skipped_parse + skipped_reproj;
    let mut warnings = Vec::new();
    if skipped_total > 0 {
        warnings.push(format!(
            "{skipped_total} linha(s) com geometria ausente, malformada ou fora do SRC foram ignoradas."
        ));
    }

    if features.is_empty() {
        return Err(ImportError::EmptyResult);
    }

    let mut layer = VectorLayer::new_empty(layer_name, default_style(options.style_index));
    layer.features = features;

    if let Some(p) = progress {
        p.finish();
    }

    Ok(single_layer_result(
        layer,
        warnings,
        skipped_total,
        options.crs.display_label(),
    ))
}

fn is_geometry_column(col_idx: usize, mode: CsvGeometryMode) -> bool {
    match mode {
        CsvGeometryMode::LatLon {
            lon_col, lat_col, ..
        } => col_idx == lon_col || col_idx == lat_col,
        CsvGeometryMode::Wkt { wkt_col } => col_idx == wkt_col,
    }
}

fn parse_row_geometry(rec: &csv::StringRecord, mode: CsvGeometryMode) -> Option<Geometry<f64>> {
    match mode {
        CsvGeometryMode::LatLon {
            lon_col,
            lat_col,
            decimal_comma,
        } => {
            let x_str = rec.get(lon_col)?.trim();
            let y_str = rec.get(lat_col)?.trim();
            let x = parse_csv_number(x_str, decimal_comma)?;
            let y = parse_csv_number(y_str, decimal_comma)?;
            if x.is_finite() && y.is_finite() {
                Some(Geometry::Point(Point::new(x, y)))
            } else {
                None
            }
        }
        CsvGeometryMode::Wkt { wkt_col } => {
            let raw = rec.get(wkt_col)?.trim();
            if raw.is_empty() {
                return None;
            }
            Geometry::<f64>::try_from_wkt_str(raw).ok()
        }
    }
}

fn parse_csv_number(raw: &str, decimal_comma: bool) -> Option<f64> {
    if raw.is_empty() {
        return None;
    }
    if decimal_comma {
        raw.replace(',', ".").parse::<f64>().ok()
    } else {
        raw.parse::<f64>().ok()
    }
}

fn parse_csv_attr(raw: &str) -> AttrValue {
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

fn detect_delimiter(sample: &str) -> u8 {
    let lines: Vec<&str> = sample
        .lines()
        .take(5)
        .filter(|l| !l.trim().is_empty())
        .collect();
    let candidates = *b";,\t|";
    let mut best_delim = b',';
    let mut best_score = 0usize;

    for &delim in &candidates {
        let counts: Vec<usize> = lines
            .iter()
            .map(|line| count_unquoted(line, delim))
            .collect();
        let min_count = counts.iter().copied().min().unwrap_or(0);
        if min_count > best_score {
            best_score = min_count;
            best_delim = delim;
        }
    }
    best_delim
}

fn count_unquoted(line: &str, delim: u8) -> usize {
    let mut in_quotes = false;
    let mut count = 0usize;
    for &b in line.as_bytes() {
        if b == b'"' {
            in_quotes = !in_quotes;
        } else if b == delim && !in_quotes {
            count += 1;
        }
    }
    count
}

fn suggest_geometry_mode(
    headers: &[String],
    rows: &[Vec<String>],
    delimiter: u8,
) -> Option<CsvGeometryMode> {
    if headers.is_empty() {
        return None;
    }

    // Procura coluna WKT por nome ou conteúdo.
    let wkt_by_header = headers.iter().position(|h| {
        let low = h.to_ascii_lowercase();
        matches!(
            low.as_str(),
            "wkt" | "geom" | "geometry" | "the_geom" | "wkt_geom"
        )
    });
    let wkt_by_value = (0..headers.len()).find(|&col| {
        rows.iter().any(|row| {
            row.get(col).is_some_and(|cell| {
                let up = cell.trim_start().to_ascii_uppercase();
                up.starts_with("POINT")
                    || up.starts_with("LINESTRING")
                    || up.starts_with("POLYGON")
                    || up.starts_with("MULTI")
            })
        })
    });
    if let Some(wkt_col) = wkt_by_header.or(wkt_by_value) {
        return Some(CsvGeometryMode::Wkt { wkt_col });
    }

    // Procura colunas Lat/Lon.
    let lat_col = headers.iter().position(|h| {
        let low = h.to_ascii_lowercase();
        matches!(low.as_str(), "lat" | "latitude" | "y" | "norte" | "coord_y")
            || low.starts_with("lat_")
    });
    let lon_col = headers.iter().position(|h| {
        let low = h.to_ascii_lowercase();
        matches!(
            low.as_str(),
            "lon" | "lng" | "long" | "longitude" | "x" | "leste" | "coord_x"
        ) || low.starts_with("lon_")
    });

    if let (Some(lat_col), Some(lon_col)) = (lat_col, lon_col) {
        let decimal_comma = delimiter == b';'
            || rows.iter().any(|r| {
                r.get(lat_col).is_some_and(|s| s.contains(','))
                    || r.get(lon_col).is_some_and(|s| s.contains(','))
            });
        return Some(CsvGeometryMode::LatLon {
            lon_col,
            lat_col,
            decimal_comma,
        });
    }

    if headers.len() >= 2 {
        Some(CsvGeometryMode::LatLon {
            lon_col: 0,
            lat_col: 1,
            decimal_comma: delimiter == b';',
        })
    } else {
        None
    }
}
