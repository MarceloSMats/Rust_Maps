//! Exportação vetorial para `CSV`/`TSV` nos modos `Lat/Lon` (ou `X/Y`) e `WKT`.

use super::{ExportError, ExportReport, ExportTarget, collect_layers, ensure_parent_dir};
use crate::encoding::TextEncoding;
use geo_types::Coord;
use rm_core::{AttrValue, Feature, VectorLayer};
use rm_crs::{CrsSpec, Reprojector};
use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::Path;
use wkt::ToWkt as _;

/// Modo de representação geométrica na exportação para `CSV`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CsvExportMode {
    #[default]
    LatLon,
    Wkt,
}

/// Opções para exportação tabular `CSV`/`TSV`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CsvExportOptions {
    pub geometry_mode: CsvExportMode,
    pub delimiter: u8,
    pub target_crs: CrsSpec,
    pub encoding: TextEncoding,
    pub utf8_bom: bool,
}

impl Default for CsvExportOptions {
    fn default() -> Self {
        Self {
            geometry_mode: CsvExportMode::LatLon,
            delimiter: b',',
            target_crs: CrsSpec::wgs84(),
            encoding: TextEncoding::Utf8,
            utf8_bom: false,
        }
    }
}

struct CsvAttrCol {
    header: String,
    attr_key: String,
}

/// Exporta camadas ou pastas para um arquivo `CSV`/`TSV`.
pub fn export_csv(
    target: ExportTarget<'_>,
    path: &Path,
    opts: &CsvExportOptions,
) -> Result<ExportReport, ExportError> {
    let layers = collect_layers(target)?;
    let reproj = Reprojector::from_wgs84(&opts.target_crs)?;

    let total_raw: usize = layers.iter().map(|l| l.features.len()).sum();
    if total_raw == 0 {
        return Err(ExportError::EmptyTarget);
    }

    let include_layer_col = layers.len() > 1;
    let is_geographic = is_geographic_crs(&opts.target_crs);
    let attr_cols = build_attr_columns(
        &layers,
        opts.geometry_mode,
        is_geographic,
        include_layer_col,
    );

    let mut wtr = csv::WriterBuilder::new()
        .delimiter(opts.delimiter)
        .from_writer(Vec::new());

    let mut headers = Vec::new();
    match opts.geometry_mode {
        CsvExportMode::LatLon => {
            if is_geographic {
                headers.push("longitude");
                headers.push("latitude");
            } else {
                headers.push("x");
                headers.push("y");
            }
        }
        CsvExportMode::Wkt => headers.push("wkt"),
    }
    headers.push("nome");
    headers.push("descricao");
    if include_layer_col {
        headers.push("camada");
    }
    for col in &attr_cols {
        headers.push(col.header.as_str());
    }
    wtr.write_record(&headers)?;

    let mut warnings = Vec::new();
    let mut used_anchor_for_non_point = false;
    let mut skipped = 0usize;
    let mut written = 0usize;

    for layer in &layers {
        for feat in &layer.features {
            let Some(geom_cells) = serialize_feature_geom(
                feat,
                opts.geometry_mode,
                &reproj,
                &mut used_anchor_for_non_point,
            ) else {
                skipped += 1;
                continue;
            };

            let mut row = Vec::with_capacity(headers.len());
            row.extend(geom_cells);
            row.push(feat.name.clone());
            row.push(feat.description.clone());
            if include_layer_col {
                row.push(layer.name.clone());
            }
            for col in &attr_cols {
                row.push(attr_cell_text(feat.attributes.get(&col.attr_key)));
            }
            wtr.write_record(&row)?;
            written += 1;
        }
    }

    if used_anchor_for_non_point {
        warnings.push(
            "Feições de linha ou polígono foram exportadas pelo ponto âncora/centroide no modo Lat/Lon."
                .to_owned(),
        );
    }
    if skipped > 0 {
        warnings.push(format!(
            "{skipped} feição(ões) não puderam ser reprojetadas ou convertidas para o CSV."
        ));
    }
    if written == 0 {
        return Err(ExportError::EmptyTarget);
    }

    let utf8_bytes = wtr
        .into_inner()
        .map_err(|e| ExportError::Io(e.into_error()))?;
    let utf8_str = String::from_utf8_lossy(&utf8_bytes);
    let final_bytes = encode_csv_bytes(&utf8_str, opts.encoding, opts.utf8_bom, &mut warnings);

    ensure_parent_dir(path)?;
    fs::write(path, final_bytes)?;

    Ok(ExportReport {
        files_written: vec![path.to_path_buf()],
        feature_count: written,
        layer_count: layers.len(),
        warnings,
    })
}

fn serialize_feature_geom(
    feat: &Feature,
    mode: CsvExportMode,
    reproj: &Reprojector,
    used_anchor_for_non_point: &mut bool,
) -> Option<Vec<String>> {
    match mode {
        CsvExportMode::LatLon => {
            let coord = if let geo_types::Geometry::Point(pt) = &feat.geometry {
                pt.0
            } else {
                let [lon, lat] = feat.label_anchor_wgs84()?;
                *used_anchor_for_non_point = true;
                Coord { x: lon, y: lat }
            };
            let mapped = reproj.transform_coord(coord).ok()?;
            Some(vec![mapped.x.to_string(), mapped.y.to_string()])
        }
        CsvExportMode::Wkt => {
            let mut geom = feat.geometry.clone();
            reproj.transform_geometry(&mut geom).ok()?;
            Some(vec![geom.wkt_string()])
        }
    }
}

fn build_attr_columns(
    layers: &[&VectorLayer],
    mode: CsvExportMode,
    is_geographic: bool,
    include_layer_col: bool,
) -> Vec<CsvAttrCol> {
    let mut keys = BTreeSet::new();
    for layer in layers {
        for key in layer.attribute_keys() {
            keys.insert(key);
        }
    }

    let mut used_lower: HashSet<String> =
        HashSet::from(["nome".to_owned(), "descricao".to_owned()]);
    match mode {
        CsvExportMode::LatLon => {
            if is_geographic {
                used_lower.insert("longitude".to_owned());
                used_lower.insert("latitude".to_owned());
            } else {
                used_lower.insert("x".to_owned());
                used_lower.insert("y".to_owned());
            }
        }
        CsvExportMode::Wkt => {
            used_lower.insert("wkt".to_owned());
        }
    }
    if include_layer_col {
        used_lower.insert("camada".to_owned());
    }

    let mut cols = Vec::with_capacity(keys.len());
    for key in keys {
        let mut header = key.clone();
        if used_lower.contains(&header.to_ascii_lowercase()) {
            header = format!("attr_{key}");
        }
        let base = header.clone();
        let mut idx = 2usize;
        while !used_lower.insert(header.to_ascii_lowercase()) {
            header = format!("{base}_{idx}");
            idx += 1;
        }
        cols.push(CsvAttrCol {
            header,
            attr_key: key,
        });
    }
    cols
}

fn attr_cell_text(val: Option<&AttrValue>) -> String {
    match val {
        None | Some(AttrValue::Null) => String::new(),
        Some(AttrValue::Bool(b)) => b.to_string(),
        Some(AttrValue::Int(i)) => i.to_string(),
        Some(AttrValue::Float(f)) => {
            if f.is_finite() {
                f.to_string()
            } else {
                String::new()
            }
        }
        Some(AttrValue::Text(s)) => s.clone(),
    }
}

fn is_geographic_crs(crs: &CrsSpec) -> bool {
    crs.to_proj4()
        .is_ok_and(|p4| p4.contains("+proj=longlat") || p4.contains("+proj=latlong"))
}

fn encode_csv_bytes(
    utf8_text: &str,
    encoding: TextEncoding,
    utf8_bom: bool,
    warnings: &mut Vec<String>,
) -> Vec<u8> {
    match encoding {
        TextEncoding::Auto | TextEncoding::Utf8 => {
            let mut out = Vec::with_capacity(utf8_text.len() + 3);
            if utf8_bom {
                out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            }
            out.extend_from_slice(utf8_text.as_bytes());
            out
        }
        TextEncoding::Windows1252 | TextEncoding::Iso8859_15 => {
            let (cow, _, had_unmappable) = encoding.to_encoding_rs().encode(utf8_text);
            if had_unmappable {
                warnings.push(format!(
                    "Alguns caracteres não existem em {} e foram substituídos na exportação CSV.",
                    encoding.label()
                ));
            }
            cow.into_owned()
        }
        TextEncoding::Utf16Le => {
            let mut out = Vec::with_capacity(utf8_text.len() * 2 + 2);
            out.extend_from_slice(&[0xFF, 0xFE]);
            for u in utf8_text.encode_utf16() {
                out.extend_from_slice(&u.to_le_bytes());
            }
            out
        }
        TextEncoding::Utf16Be => {
            let mut out = Vec::with_capacity(utf8_text.len() * 2 + 2);
            out.extend_from_slice(&[0xFE, 0xFF]);
            for u in utf8_text.encode_utf16() {
                out.extend_from_slice(&u.to_be_bytes());
            }
            out
        }
    }
}
