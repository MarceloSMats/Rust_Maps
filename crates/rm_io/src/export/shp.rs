//! Exportação vetorial para `Shapefile` (`.shp`, `.shx`, `.dbf`, `.cpg`, `.prj`)
//! com reprojeção para o `SRC` alvo e separação automática por família geométrica.

use super::crs_wkt::crs_to_wkt1;
use super::{
    ExportError, ExportReport, ExportTarget, collect_layers, ensure_parent_dir, fold_ascii_char,
};
use crate::encoding::TextEncoding;
use geo_types::{Geometry, LineString, MultiPoint, Point, Polygon};
use rm_core::AttrValue;
use rm_crs::{CrsSpec, Reprojector};
use shapefile::dbase::{self, FieldName, FieldValue, encoding::EncodingRs};
use shapefile::{
    Multipoint as ShpMultipoint, Point as ShpPoint, Polygon as ShpPolygon, Polyline as ShpPolyline,
    Writer as ShpWriter,
};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
struct FamilyItem {
    name: String,
    geom: Geometry<f64>,
    attributes: BTreeMap<String, AttrValue>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DbfColType {
    Logical,
    IntNumeric,
    FloatNumeric(u8),
    Double,
    Character(u8),
}

struct DbfColumnSpec {
    source_key: Option<String>,
    dbf_name: String,
    kind: DbfColType,
}

struct FamilyBuckets {
    points: Vec<FamilyItem>,
    lines: Vec<FamilyItem>,
    polygons: Vec<FamilyItem>,
}

/// Exporta camadas ou pastas do espaço de trabalho para `Shapefile`.
pub fn export_shapefile(
    target: ExportTarget<'_>,
    path: &Path,
    target_crs: &CrsSpec,
    encoding: TextEncoding,
) -> Result<ExportReport, ExportError> {
    let layers = collect_layers(target)?;
    let reproj = Reprojector::from_wgs84(target_crs)?;

    let mut warnings = Vec::new();
    let dbf_encoding = resolve_dbf_encoding(encoding, &mut warnings);
    let buckets = collect_family_buckets(&layers, &reproj, target_crs, &mut warnings);

    let family_count = usize::from(!buckets.points.is_empty())
        + usize::from(!buckets.lines.is_empty())
        + usize::from(!buckets.polygons.is_empty());
    if family_count == 0 {
        return Err(ExportError::EmptyTarget);
    }

    if family_count > 1 {
        warnings.push(
            "Múltiplos tipos geométricos detectados: exportado em arquivos separados (_pontos, _linhas, _poligonos)."
                .to_owned(),
        );
    }

    ensure_parent_dir(path)?;
    let prj_wkt = crs_to_wkt1(target_crs);
    let cpg_text = cpg_label(dbf_encoding);

    let mut files_written = Vec::new();
    let mut feature_count = 0usize;

    if !buckets.points.is_empty() {
        let out_path = family_output_path(path, family_count > 1, "pontos");
        feature_count += write_point_shapefile(
            &out_path,
            &buckets.points,
            dbf_encoding,
            &prj_wkt,
            cpg_text,
            &mut files_written,
            &mut warnings,
        )?;
    }
    if !buckets.lines.is_empty() {
        let out_path = family_output_path(path, family_count > 1, "linhas");
        feature_count += write_line_shapefile(
            &out_path,
            &buckets.lines,
            dbf_encoding,
            &prj_wkt,
            cpg_text,
            &mut files_written,
            &mut warnings,
        )?;
    }
    if !buckets.polygons.is_empty() {
        let out_path = family_output_path(path, family_count > 1, "poligonos");
        feature_count += write_polygon_shapefile(
            &out_path,
            &buckets.polygons,
            dbf_encoding,
            &prj_wkt,
            cpg_text,
            &mut files_written,
            &mut warnings,
        )?;
    }

    if feature_count == 0 {
        return Err(ExportError::EmptyTarget);
    }

    Ok(ExportReport {
        files_written,
        feature_count,
        layer_count: layers.len(),
        warnings,
    })
}

fn collect_family_buckets(
    layers: &[&rm_core::VectorLayer],
    reproj: &Reprojector,
    target_crs: &CrsSpec,
    warnings: &mut Vec<String>,
) -> FamilyBuckets {
    let mut buckets = FamilyBuckets {
        points: Vec::new(),
        lines: Vec::new(),
        polygons: Vec::new(),
    };
    let mut skipped_reproj = 0usize;
    let mut split_collection = false;

    for layer in layers {
        for feat in &layer.features {
            let mut geom = feat.geometry.clone();
            if reproj.transform_geometry(&mut geom).is_err() {
                skipped_reproj += 1;
                continue;
            }
            push_geometry_to_families(
                &feat.name,
                geom,
                &feat.attributes,
                &mut buckets.points,
                &mut buckets.lines,
                &mut buckets.polygons,
                &mut split_collection,
            );
        }
    }

    if skipped_reproj > 0 {
        warnings.push(format!(
            "{skipped_reproj} feição(ões) não puderam ser reprojetadas para {} e foram ignoradas.",
            target_crs.display_label()
        ));
    }
    if split_collection {
        warnings.push(
            "Geometrias compostas (GeometryCollection) foram divididas em feições por tipo geométrico."
                .to_owned(),
        );
    }

    buckets
}

fn push_geometry_to_families(
    name: &str,
    geom: Geometry<f64>,
    attrs: &BTreeMap<String, AttrValue>,
    points: &mut Vec<FamilyItem>,
    lines: &mut Vec<FamilyItem>,
    polygons: &mut Vec<FamilyItem>,
    split_collection: &mut bool,
) {
    match geom {
        Geometry::Point(_) | Geometry::MultiPoint(_) => points.push(FamilyItem {
            name: name.to_owned(),
            geom,
            attributes: attrs.clone(),
        }),
        Geometry::Line(_) | Geometry::LineString(_) | Geometry::MultiLineString(_) => {
            lines.push(FamilyItem {
                name: name.to_owned(),
                geom,
                attributes: attrs.clone(),
            });
        }
        Geometry::Polygon(_)
        | Geometry::MultiPolygon(_)
        | Geometry::Rect(_)
        | Geometry::Triangle(_) => polygons.push(FamilyItem {
            name: name.to_owned(),
            geom,
            attributes: attrs.clone(),
        }),
        Geometry::GeometryCollection(gc) => {
            *split_collection = true;
            for item in gc.0 {
                push_geometry_to_families(
                    name,
                    item,
                    attrs,
                    points,
                    lines,
                    polygons,
                    split_collection,
                );
            }
        }
    }
}

fn family_output_path(base_path: &Path, split: bool, suffix: &str) -> PathBuf {
    if !split {
        return base_path.with_extension("shp");
    }
    let stem = base_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("export");
    let file_name = format!("{stem}_{suffix}.shp");
    base_path.with_file_name(file_name)
}

fn resolve_dbf_encoding(encoding: TextEncoding, warnings: &mut Vec<String>) -> TextEncoding {
    match encoding {
        TextEncoding::Auto => TextEncoding::Utf8,
        TextEncoding::Utf16Le | TextEncoding::Utf16Be => {
            warnings.push("Formato DBF não suporta UTF-16; usando UTF-8.".to_owned());
            TextEncoding::Utf8
        }
        other => other,
    }
}

const fn cpg_label(encoding: TextEncoding) -> &'static str {
    match encoding {
        TextEncoding::Windows1252 => "CP1252",
        TextEncoding::Iso8859_15 => "ISO-8859-15",
        TextEncoding::Auto | TextEncoding::Utf8 | TextEncoding::Utf16Le | TextEncoding::Utf16Be => {
            "UTF-8"
        }
    }
}

fn write_point_shapefile(
    shp_path: &Path,
    items: &[FamilyItem],
    encoding: TextEncoding,
    prj_wkt: &str,
    cpg_text: &str,
    files_written: &mut Vec<PathBuf>,
    warnings: &mut Vec<String>,
) -> Result<usize, ExportError> {
    let use_multipoint = items
        .iter()
        .any(|it| matches!(it.geom, Geometry::MultiPoint(_)));
    let cols = build_dbf_columns(items, encoding, warnings);
    let builder = build_table_writer(&cols, encoding)?;
    let mut writer = ShpWriter::from_path(shp_path, builder)
        .map_err(|e| ExportError::Shapefile(e.to_string()))?;

    let mut written = 0usize;
    for item in items {
        let rec = build_dbf_record(item, &cols, encoding);
        if use_multipoint {
            let mp = match &item.geom {
                Geometry::Point(p) => ShpMultipoint::from(MultiPoint::new(vec![*p])),
                Geometry::MultiPoint(mp) => {
                    if mp.0.is_empty() {
                        continue;
                    }
                    ShpMultipoint::from(mp.clone())
                }
                _ => continue,
            };
            writer
                .write_shape_and_record(&mp, &rec)
                .map_err(|e| ExportError::Shapefile(e.to_string()))?;
        } else if let Geometry::Point(pt) = item.geom {
            let shp_pt = ShpPoint::from(pt);
            writer
                .write_shape_and_record(&shp_pt, &rec)
                .map_err(|e| ExportError::Shapefile(e.to_string()))?;
        } else {
            continue;
        }
        written += 1;
    }
    drop(writer);
    write_companion_files(shp_path, prj_wkt, cpg_text, files_written)?;
    Ok(written)
}

fn write_line_shapefile(
    shp_path: &Path,
    items: &[FamilyItem],
    encoding: TextEncoding,
    prj_wkt: &str,
    cpg_text: &str,
    files_written: &mut Vec<PathBuf>,
    warnings: &mut Vec<String>,
) -> Result<usize, ExportError> {
    let cols = build_dbf_columns(items, encoding, warnings);
    let builder = build_table_writer(&cols, encoding)?;
    let mut writer = ShpWriter::from_path(shp_path, builder)
        .map_err(|e| ExportError::Shapefile(e.to_string()))?;

    let mut written = 0usize;
    for item in items {
        let Some(polyline) = to_shp_polyline(&item.geom) else {
            warnings.push(format!(
                "Linha '{}' possui menos de 2 vértices e foi ignorada no Shapefile.",
                item.name
            ));
            continue;
        };
        let rec = build_dbf_record(item, &cols, encoding);
        writer
            .write_shape_and_record(&polyline, &rec)
            .map_err(|e| ExportError::Shapefile(e.to_string()))?;
        written += 1;
    }
    drop(writer);
    write_companion_files(shp_path, prj_wkt, cpg_text, files_written)?;
    Ok(written)
}

fn write_polygon_shapefile(
    shp_path: &Path,
    items: &[FamilyItem],
    encoding: TextEncoding,
    prj_wkt: &str,
    cpg_text: &str,
    files_written: &mut Vec<PathBuf>,
    warnings: &mut Vec<String>,
) -> Result<usize, ExportError> {
    let cols = build_dbf_columns(items, encoding, warnings);
    let builder = build_table_writer(&cols, encoding)?;
    let mut writer = ShpWriter::from_path(shp_path, builder)
        .map_err(|e| ExportError::Shapefile(e.to_string()))?;

    let mut written = 0usize;
    for item in items {
        let Some(polygon) = to_shp_polygon(&item.geom) else {
            warnings.push(format!(
                "Polígono '{}' é degenerado e foi ignorado no Shapefile.",
                item.name
            ));
            continue;
        };
        let rec = build_dbf_record(item, &cols, encoding);
        writer
            .write_shape_and_record(&polygon, &rec)
            .map_err(|e| ExportError::Shapefile(e.to_string()))?;
        written += 1;
    }
    drop(writer);
    write_companion_files(shp_path, prj_wkt, cpg_text, files_written)?;
    Ok(written)
}

fn write_companion_files(
    shp_path: &Path,
    prj_wkt: &str,
    cpg_text: &str,
    files_written: &mut Vec<PathBuf>,
) -> Result<(), ExportError> {
    let prj_path = shp_path.with_extension("prj");
    let cpg_path = shp_path.with_extension("cpg");
    fs::write(&prj_path, prj_wkt)?;
    fs::write(&cpg_path, format!("{cpg_text}\n"))?;

    files_written.push(shp_path.to_path_buf());
    files_written.push(shp_path.with_extension("shx"));
    files_written.push(shp_path.with_extension("dbf"));
    files_written.push(cpg_path);
    files_written.push(prj_path);
    Ok(())
}

fn to_shp_polyline(geom: &Geometry<f64>) -> Option<ShpPolyline> {
    match geom {
        Geometry::Line(line) => Some(ShpPolyline::from(*line)),
        Geometry::LineString(ls) => (ls.0.len() >= 2).then(|| ShpPolyline::from(ls.clone())),
        Geometry::MultiLineString(mls) => {
            let valid: Vec<LineString<f64>> =
                mls.0.iter().filter(|ls| ls.0.len() >= 2).cloned().collect();
            (!valid.is_empty()).then(|| ShpPolyline::from(geo_types::MultiLineString::new(valid)))
        }
        _ => None,
    }
}

fn to_shp_polygon(geom: &Geometry<f64>) -> Option<ShpPolygon> {
    match geom {
        Geometry::Polygon(poly) => {
            (poly.exterior().0.len() >= 3).then(|| ShpPolygon::from(close_polygon_rings(poly)))
        }
        Geometry::MultiPolygon(mp) => {
            let valid: Vec<Polygon<f64>> =
                mp.0.iter()
                    .filter(|p| p.exterior().0.len() >= 3)
                    .map(close_polygon_rings)
                    .collect();
            (!valid.is_empty()).then(|| ShpPolygon::from(geo_types::MultiPolygon::new(valid)))
        }
        Geometry::Rect(rect) => Some(ShpPolygon::from(rect.to_polygon())),
        Geometry::Triangle(tri) => Some(ShpPolygon::from(tri.to_polygon())),
        _ => None,
    }
}

fn close_polygon_rings(poly: &Polygon<f64>) -> Polygon<f64> {
    let ext = close_ring(poly.exterior());
    let holes = poly
        .interiors()
        .iter()
        .filter(|h| h.0.len() >= 3)
        .map(close_ring)
        .collect();
    Polygon::new(ext, holes)
}

fn close_ring(ring: &LineString<f64>) -> LineString<f64> {
    let mut pts = ring.0.clone();
    if let (Some(first), Some(last)) = (pts.first().copied(), pts.last().copied())
        && ((first.x - last.x).abs() > 1e-12 || (first.y - last.y).abs() > 1e-12)
    {
        pts.push(first);
    }
    LineString::new(pts)
}

fn build_dbf_columns(
    items: &[FamilyItem],
    encoding: TextEncoding,
    warnings: &mut Vec<String>,
) -> Vec<DbfColumnSpec> {
    let mut raw_keys = BTreeSet::new();
    for item in items {
        for k in item.attributes.keys() {
            raw_keys.insert(k.as_str());
        }
    }

    let has_name_attr = raw_keys
        .iter()
        .any(|k| k.eq_ignore_ascii_case("nome") || k.eq_ignore_ascii_case("name"));
    let include_synthetic_name = !has_name_attr
        && (items.iter().any(|it| !it.name.trim().is_empty()) || raw_keys.is_empty());

    let mut used_names = HashSet::new();
    let mut cols = Vec::new();

    if include_synthetic_name {
        let dbf_name = unique_dbf_name("NOME", &mut used_names);
        let max_len = max_encoded_len(
            items.iter().map(|it| it.name.as_str()),
            encoding,
            warnings,
            "NOME",
        );
        cols.push(DbfColumnSpec {
            source_key: None,
            dbf_name,
            kind: DbfColType::Character(max_len),
        });
    }

    for key in raw_keys {
        let dbf_name = unique_dbf_name(key, &mut used_names);
        let kind = infer_dbf_col_type(items, key, encoding, warnings);
        cols.push(DbfColumnSpec {
            source_key: Some(key.to_owned()),
            dbf_name,
            kind,
        });
    }

    cols
}

fn infer_dbf_col_type(
    items: &[FamilyItem],
    key: &str,
    encoding: TextEncoding,
    warnings: &mut Vec<String>,
) -> DbfColType {
    let mut any_bool = false;
    let mut any_int = false;
    let mut any_float = false;
    let mut any_text = false;
    let mut max_abs_float = 0.0_f64;
    let mut max_abs_int = 0_i128;

    for item in items {
        match item.attributes.get(key) {
            None | Some(AttrValue::Null) => {}
            Some(AttrValue::Bool(_)) => any_bool = true,
            Some(AttrValue::Int(i)) => {
                any_int = true;
                max_abs_int = max_abs_int.max(i128::from(*i).abs());
            }
            Some(AttrValue::Float(f)) => {
                any_float = true;
                if f.is_finite() {
                    max_abs_float = max_abs_float.max(f.abs());
                } else {
                    any_text = true;
                }
            }
            Some(AttrValue::Text(_)) => any_text = true,
        }
    }

    if !any_text && !any_float && !any_int && any_bool {
        return DbfColType::Logical;
    }
    if !any_text && !any_bool && !any_float && any_int && max_abs_int <= 999_999_999_999_999 {
        return DbfColType::IntNumeric;
    }
    if !any_text && !any_bool && (any_float || any_int) {
        if max_abs_float < 1e11 && max_abs_int < 100_000_000_000 {
            return DbfColType::FloatNumeric(6);
        }
        return DbfColType::Double;
    }

    let texts = items.iter().filter_map(|it| match it.attributes.get(key) {
        Some(AttrValue::Text(s)) => Some(s.clone()),
        Some(AttrValue::Bool(b)) => Some(b.to_string()),
        Some(AttrValue::Int(i)) => Some(i.to_string()),
        Some(AttrValue::Float(f)) => Some(f.to_string()),
        None | Some(AttrValue::Null) => None,
    });
    let owned_texts: Vec<String> = texts.collect();
    let max_len = max_encoded_len(
        owned_texts.iter().map(String::as_str),
        encoding,
        warnings,
        key,
    );
    DbfColType::Character(max_len)
}

fn max_encoded_len<'a>(
    texts: impl Iterator<Item = &'a str>,
    encoding: TextEncoding,
    warnings: &mut Vec<String>,
    col_label: &str,
) -> u8 {
    let enc = encoding.to_encoding_rs();
    let mut max_bytes = 1usize;
    let mut truncated = false;
    for s in texts {
        let (encoded, _, _) = enc.encode(s);
        if encoded.len() > 254 {
            truncated = true;
        }
        max_bytes = max_bytes.max(encoded.len().min(254));
    }
    if truncated {
        warnings.push(format!(
            "Coluna '{col_label}' no Shapefile possui textos acima de 254 bytes e foi truncada."
        ));
    }
    u8::try_from(max_bytes).unwrap_or(254)
}

fn unique_dbf_name(raw: &str, used: &mut HashSet<String>) -> String {
    let mut base: String = raw
        .chars()
        .map(fold_ascii_char)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    while base.starts_with('_') {
        base.remove(0);
    }
    if base.is_empty() || base.as_bytes()[0].is_ascii_digit() {
        base.insert(0, 'F');
    }
    base.truncate(10);

    if used.insert(base.clone()) {
        return base;
    }

    for idx in 1..=999usize {
        let suffix = format!("_{idx}");
        let keep = 10usize.saturating_sub(suffix.len());
        let mut candidate: String = base.chars().take(keep).collect();
        candidate.push_str(&suffix);
        if used.insert(candidate.clone()) {
            return candidate;
        }
    }
    let fallback = format!("C{:09}", used.len());
    used.insert(fallback.clone());
    fallback
}

fn build_table_writer(
    cols: &[DbfColumnSpec],
    encoding: TextEncoding,
) -> Result<dbase::TableWriterBuilder, ExportError> {
    let enc = EncodingRs::from(encoding.to_encoding_rs());
    let mut builder = dbase::TableWriterBuilder::with_encoding(enc);
    for col in cols {
        let fname = FieldName::try_from(col.dbf_name.as_str())
            .map_err(|e| ExportError::Shapefile(e.to_owned()))?;
        builder = match col.kind {
            DbfColType::Logical => builder.add_logical_field(fname),
            DbfColType::IntNumeric => builder.add_numeric_field(fname, 18, 0),
            DbfColType::FloatNumeric(dec) => builder.add_numeric_field(fname, 20, dec),
            DbfColType::Double => builder.add_double_field(fname),
            DbfColType::Character(len) => builder.add_character_field(fname, len.max(1)),
        };
    }
    Ok(builder)
}

fn build_dbf_record(
    item: &FamilyItem,
    cols: &[DbfColumnSpec],
    encoding: TextEncoding,
) -> dbase::Record {
    let mut rec = dbase::Record::default();
    for col in cols {
        let val = match &col.source_key {
            None => FieldValue::Character(nonempty_truncated_text(&item.name, encoding, 254)),
            Some(key) => attr_to_dbf_value(item.attributes.get(key), col.kind, encoding),
        };
        rec.insert(col.dbf_name.clone(), val);
    }
    rec
}

fn attr_to_dbf_value(
    attr: Option<&AttrValue>,
    kind: DbfColType,
    encoding: TextEncoding,
) -> FieldValue {
    match kind {
        DbfColType::Logical => match attr {
            Some(AttrValue::Bool(b)) => FieldValue::Logical(Some(*b)),
            _ => FieldValue::Logical(None),
        },
        DbfColType::IntNumeric => match attr {
            #[allow(clippy::cast_precision_loss)]
            Some(AttrValue::Int(i)) => FieldValue::Numeric(Some(*i as f64)),
            _ => FieldValue::Numeric(None),
        },
        DbfColType::FloatNumeric(_) => match attr {
            #[allow(clippy::cast_precision_loss)]
            Some(AttrValue::Int(i)) => FieldValue::Numeric(Some(*i as f64)),
            Some(AttrValue::Float(f)) if f.is_finite() => FieldValue::Numeric(Some(*f)),
            _ => FieldValue::Numeric(None),
        },
        DbfColType::Double => match attr {
            #[allow(clippy::cast_precision_loss)]
            Some(AttrValue::Int(i)) => FieldValue::Double(*i as f64),
            Some(AttrValue::Float(f)) if f.is_finite() => FieldValue::Double(*f),
            _ => FieldValue::Double(f64::NAN),
        },
        DbfColType::Character(max_len) => {
            let text = match attr {
                None | Some(AttrValue::Null) => return FieldValue::Character(None),
                Some(AttrValue::Bool(b)) => b.to_string(),
                Some(AttrValue::Int(i)) => i.to_string(),
                Some(AttrValue::Float(f)) => f.to_string(),
                Some(AttrValue::Text(s)) => s.clone(),
            };
            FieldValue::Character(nonempty_truncated_text(
                &text,
                encoding,
                usize::from(max_len),
            ))
        }
    }
}

fn nonempty_truncated_text(raw: &str, encoding: TextEncoding, max_bytes: usize) -> Option<String> {
    if raw.is_empty() {
        return None;
    }
    let enc = encoding.to_encoding_rs();
    let mut end = raw.len();
    loop {
        let slice = &raw[..end];
        let (encoded, _, _) = enc.encode(slice);
        if encoded.len() <= max_bytes || end == 0 {
            return (!slice.is_empty()).then(|| slice.to_owned());
        }
        end -= 1;
        while end > 0 && !raw.is_char_boundary(end) {
            end -= 1;
        }
    }
}

#[allow(dead_code)]
fn _ensure_point_used(_: Point<f64>) {}
