//! Exportação vetorial para `OGC GeoPackage` (`.gpkg`) com múltiplas camadas,
//! colunas tipadas e reprojeção para o `SRC` alvo.

use super::crs_wkt::crs_to_wkt1;
use super::{
    ExportError, ExportReport, ExportTarget, collect_layers, ensure_parent_dir, fold_ascii_char,
};
use rm_core::{AttrValue, Feature, GeometryKind, VectorLayer};
use rm_crs::{CrsSpec, Reprojector};
use rm_store::gpkg_binary::{encode_gpkg_geometry, geometry_bbox};
use rusqlite::types::Value;
use rusqlite::{Connection, Transaction, params};
use std::collections::HashSet;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

const GPKG_APP_ID: u32 = 0x4750_4B47;
const GPKG_USER_VERSION: u32 = 10301;
const CUSTOM_PROJ4_SRID: i32 = 100_001;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SqlColType {
    Integer,
    Real,
    Text,
}

impl SqlColType {
    const fn as_sql(self) -> &'static str {
        match self {
            Self::Integer => "INTEGER",
            Self::Real => "REAL",
            Self::Text => "TEXT",
        }
    }
}

enum ColSource {
    FeatureName,
    FeatureDescription,
    Attribute(String),
}

struct GpkgColumn {
    sql_name: String,
    col_type: SqlColType,
    source: ColSource,
}

/// Exporta camadas ou pastas do espaço de trabalho para um `GeoPackage` (`.gpkg`).
pub fn export_gpkg(
    target: ExportTarget<'_>,
    path: &Path,
    target_crs: &CrsSpec,
) -> Result<ExportReport, ExportError> {
    let layers = collect_layers(target)?;
    let reproj = Reprojector::from_wgs84(target_crs)?;

    ensure_parent_dir(path)?;
    if path.exists() {
        fs::remove_file(path)?;
    }

    let mut conn = Connection::open(path)?;
    init_gpkg_schema(&conn, target_crs)?;
    let srs_id = resolve_srs_id(target_crs);

    let tx = conn.transaction()?;
    let mut used_tables = HashSet::new();
    let mut used_identifiers = HashSet::new();
    let mut warnings = Vec::new();
    let mut total_features = 0usize;
    let mut exported_layers = 0usize;

    for layer in &layers {
        let table_name = unique_table_name(&layer.name, &mut used_tables);
        let identifier = unique_identifier(&layer.name, &mut used_identifiers);
        let written = write_layer_table(
            &tx,
            layer,
            &table_name,
            &identifier,
            srs_id,
            &reproj,
            &mut warnings,
        )?;
        total_features += written;
        exported_layers += 1;
    }

    tx.commit()?;

    if total_features == 0 {
        return Err(ExportError::EmptyTarget);
    }

    Ok(ExportReport {
        files_written: vec![path.to_path_buf()],
        feature_count: total_features,
        layer_count: exported_layers,
        warnings,
    })
}

fn resolve_srs_id(target_crs: &CrsSpec) -> i32 {
    match target_crs {
        CrsSpec::Epsg(code) => i32::from(*code),
        CrsSpec::Proj4(_) => CUSTOM_PROJ4_SRID,
    }
}

fn init_gpkg_schema(conn: &Connection, target_crs: &CrsSpec) -> Result<(), ExportError> {
    conn.execute_batch(&format!(
        "PRAGMA application_id = {GPKG_APP_ID};
         PRAGMA user_version = {GPKG_USER_VERSION};

         CREATE TABLE gpkg_spatial_ref_sys (
             srs_name TEXT NOT NULL,
             srs_id INTEGER NOT NULL PRIMARY KEY,
             organization TEXT NOT NULL,
             organization_coordsys_id INTEGER NOT NULL,
             definition TEXT NOT NULL,
             description TEXT
         );

         CREATE TABLE gpkg_contents (
             table_name TEXT NOT NULL PRIMARY KEY,
             data_type TEXT NOT NULL,
             identifier TEXT UNIQUE,
             description TEXT DEFAULT '',
             last_change DATETIME NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
             min_x DOUBLE,
             min_y DOUBLE,
             max_x DOUBLE,
             max_y DOUBLE,
             srs_id INTEGER
         );

         CREATE TABLE gpkg_geometry_columns (
             table_name TEXT NOT NULL,
             column_name TEXT NOT NULL,
             geometry_type_name TEXT NOT NULL,
             srs_id INTEGER NOT NULL,
             z TINYINT NOT NULL,
             m TINYINT NOT NULL,
             CONSTRAINT pk_geom_cols PRIMARY KEY (table_name, column_name)
         );"
    ))?;

    let wgs_wkt = crs_to_wkt1(&CrsSpec::wgs84());
    conn.execute_batch(&format!(
        "INSERT INTO gpkg_spatial_ref_sys
         (srs_name, srs_id, organization, organization_coordsys_id, definition, description) VALUES
         ('WGS 84 geodetic', 4326, 'EPSG', 4326, '{}', 'WGS 84'),
         ('Undefined geographic SRS', 0, 'NONE', 0, 'undefined', 'undefined geographic'),
         ('Undefined cartesian SRS', -1, 'NONE', -1, 'undefined', 'undefined cartesian');",
        wgs_wkt.replace('\'', "''")
    ))?;

    let target_srid = resolve_srs_id(target_crs);
    if target_srid != 4326 {
        let (org, org_id) = match target_crs {
            CrsSpec::Epsg(code) => ("EPSG", i32::from(*code)),
            CrsSpec::Proj4(_) => ("NONE", CUSTOM_PROJ4_SRID),
        };
        let def = crs_to_wkt1(target_crs);
        conn.execute(
            "INSERT OR IGNORE INTO gpkg_spatial_ref_sys
             (srs_name, srs_id, organization, organization_coordsys_id, definition, description)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                target_crs.display_label(),
                target_srid,
                org,
                org_id,
                def,
                target_crs.display_label(),
            ],
        )?;
    }

    Ok(())
}

fn write_layer_table(
    tx: &Transaction<'_>,
    layer: &VectorLayer,
    table_name: &str,
    identifier: &str,
    srs_id: i32,
    reproj: &Reprojector,
    warnings: &mut Vec<String>,
) -> Result<usize, ExportError> {
    let cols = build_gpkg_columns(layer);
    let mut create_sql = format!(
        "CREATE TABLE \"{table_name}\" (fid INTEGER PRIMARY KEY AUTOINCREMENT, geom BLOB NOT NULL"
    );
    for col in &cols {
        let _ = write!(
            create_sql,
            ", \"{}\" {}",
            col.sql_name,
            col.col_type.as_sql()
        );
    }
    create_sql.push(')');
    tx.execute_batch(&create_sql)?;

    let placeholders: String = (0..=cols.len())
        .map(|i| format!("?{}", i + 1))
        .collect::<Vec<_>>()
        .join(", ");
    let col_names: String = std::iter::once("\"geom\"".to_owned())
        .chain(cols.iter().map(|c| format!("\"{}\"", c.sql_name)))
        .collect::<Vec<_>>()
        .join(", ");
    let insert_sql = format!("INSERT INTO \"{table_name}\" ({col_names}) VALUES ({placeholders})");
    let mut stmt = tx.prepare(&insert_sql)?;

    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut any_bbox = false;
    let mut written = 0usize;
    let mut skipped = 0usize;

    for feat in &layer.features {
        let mut geom = feat.geometry.clone();
        if reproj.transform_geometry(&mut geom).is_err() {
            skipped += 1;
            continue;
        }
        if let Some([bx0, bx1, by0, by1]) = geometry_bbox(&geom) {
            min_x = min_x.min(bx0);
            max_x = max_x.max(bx1);
            min_y = min_y.min(by0);
            max_y = max_y.max(by1);
            any_bbox = true;
        }

        let mut gpb = encode_gpkg_geometry(&geom);
        if gpb.len() >= 8 {
            gpb[4..8].copy_from_slice(&srs_id.to_le_bytes());
        }

        let mut row_vals: Vec<Value> = Vec::with_capacity(1 + cols.len());
        row_vals.push(Value::Blob(gpb));
        for col in &cols {
            row_vals.push(feature_col_value(feat, col));
        }
        stmt.execute(rusqlite::params_from_iter(row_vals))?;
        written += 1;
    }
    drop(stmt);

    if skipped > 0 {
        warnings.push(format!(
            "Camada '{}': {skipped} feição(ões) fora do domínio do SRC ignorada(s).",
            layer.name
        ));
    }

    let (bx0, by0, bx1, by1) = if any_bbox {
        (Some(min_x), Some(min_y), Some(max_x), Some(max_y))
    } else {
        (None, None, None, None)
    };

    tx.execute(
        "INSERT INTO gpkg_contents
         (table_name, data_type, identifier, description, min_x, min_y, max_x, max_y, srs_id)
         VALUES (?1, 'features', ?2, '', ?3, ?4, ?5, ?6, ?7)",
        params![table_name, identifier, bx0, by0, bx1, by1, srs_id],
    )?;

    let geom_type_name = match layer.geometry_kind() {
        GeometryKind::Point => "POINT",
        GeometryKind::Line => "LINESTRING",
        GeometryKind::Polygon => "POLYGON",
        GeometryKind::Mixed => "GEOMETRY",
    };

    tx.execute(
        "INSERT INTO gpkg_geometry_columns
         (table_name, column_name, geometry_type_name, srs_id, z, m)
         VALUES (?1, 'geom', ?2, ?3, 0, 0)",
        params![table_name, geom_type_name, srs_id],
    )?;

    Ok(written)
}

fn build_gpkg_columns(layer: &VectorLayer) -> Vec<GpkgColumn> {
    let keys = layer.attribute_keys();
    let has_name_attr = keys
        .iter()
        .any(|k| k.eq_ignore_ascii_case("nome") || k.eq_ignore_ascii_case("name"));
    let has_desc_attr = keys
        .iter()
        .any(|k| k.eq_ignore_ascii_case("descricao") || k.eq_ignore_ascii_case("description"));
    let has_any_desc = layer.features.iter().any(|f| !f.description.is_empty());

    let mut used = HashSet::from(["fid".to_owned(), "geom".to_owned()]);
    let mut cols = Vec::new();

    if !has_name_attr {
        let sql_name = unique_ident("nome", &mut used);
        cols.push(GpkgColumn {
            sql_name,
            col_type: SqlColType::Text,
            source: ColSource::FeatureName,
        });
    }

    if !has_desc_attr && has_any_desc {
        let sql_name = unique_ident("descricao", &mut used);
        cols.push(GpkgColumn {
            sql_name,
            col_type: SqlColType::Text,
            source: ColSource::FeatureDescription,
        });
    }

    for key in keys {
        let sql_name = unique_ident(&key, &mut used);
        let col_type = infer_sql_col_type(layer, &key);
        cols.push(GpkgColumn {
            sql_name,
            col_type,
            source: ColSource::Attribute(key),
        });
    }

    cols
}

fn infer_sql_col_type(layer: &VectorLayer, key: &str) -> SqlColType {
    let mut any_int = false;
    let mut any_real = false;
    let mut any_text = false;

    for feat in &layer.features {
        match feat.attributes.get(key) {
            None | Some(AttrValue::Null) => {}
            Some(AttrValue::Bool(_) | AttrValue::Int(_)) => any_int = true,
            Some(AttrValue::Float(_)) => any_real = true,
            Some(AttrValue::Text(_)) => any_text = true,
        }
    }

    if any_text {
        SqlColType::Text
    } else if any_real {
        SqlColType::Real
    } else if any_int {
        SqlColType::Integer
    } else {
        SqlColType::Text
    }
}

fn feature_col_value(feat: &Feature, col: &GpkgColumn) -> Value {
    match &col.source {
        ColSource::FeatureName => Value::Text(feat.name.clone()),
        ColSource::FeatureDescription => Value::Text(feat.description.clone()),
        ColSource::Attribute(key) => match feat.attributes.get(key) {
            None | Some(AttrValue::Null) => Value::Null,
            Some(AttrValue::Bool(b)) => match col.col_type {
                SqlColType::Text => Value::Text(b.to_string()),
                _ => Value::Integer(i64::from(*b)),
            },
            Some(AttrValue::Int(i)) => match col.col_type {
                #[allow(clippy::cast_precision_loss)]
                SqlColType::Real => Value::Real(*i as f64),
                SqlColType::Text => Value::Text(i.to_string()),
                SqlColType::Integer => Value::Integer(*i),
            },
            Some(AttrValue::Float(f)) => match col.col_type {
                SqlColType::Text => Value::Text(f.to_string()),
                _ => {
                    if f.is_finite() {
                        Value::Real(*f)
                    } else {
                        Value::Null
                    }
                }
            },
            Some(AttrValue::Text(s)) => Value::Text(s.clone()),
        },
    }
}

fn unique_table_name(raw: &str, used: &mut HashSet<String>) -> String {
    let mut base = sanitize_ident(raw, "camada");
    if base.starts_with("gpkg_") || base.starts_with("sqlite_") {
        base = format!("layer_{base}");
    }
    if used.insert(base.to_ascii_lowercase()) {
        return base;
    }
    for idx in 2..=9999usize {
        let candidate = format!("{base}_{idx}");
        if used.insert(candidate.to_ascii_lowercase()) {
            return candidate;
        }
    }
    let fallback = format!("camada_{}", used.len());
    used.insert(fallback.clone());
    fallback
}

fn unique_identifier(raw: &str, used: &mut HashSet<String>) -> String {
    let base = if raw.trim().is_empty() {
        "Camada".to_owned()
    } else {
        raw.trim().to_owned()
    };
    if used.insert(base.clone()) {
        return base;
    }
    for idx in 2..=9999usize {
        let candidate = format!("{base} ({idx})");
        if used.insert(candidate.clone()) {
            return candidate;
        }
    }
    let fallback = format!("Camada ({})", used.len());
    used.insert(fallback.clone());
    fallback
}

fn unique_ident(raw: &str, used_lower: &mut HashSet<String>) -> String {
    let base = sanitize_ident(raw, "col");
    if used_lower.insert(base.to_ascii_lowercase()) {
        return base;
    }
    for idx in 2..=9999usize {
        let candidate = format!("{base}_{idx}");
        if used_lower.insert(candidate.to_ascii_lowercase()) {
            return candidate;
        }
    }
    let fallback = format!("col_{}", used_lower.len());
    used_lower.insert(fallback.clone());
    fallback
}

fn sanitize_ident(raw: &str, fallback: &str) -> String {
    let mut out: String = raw
        .chars()
        .map(fold_ascii_char)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    while out.starts_with('_') {
        out.remove(0);
    }
    while out.ends_with('_') {
        out.pop();
    }
    if out.is_empty() {
        return fallback.to_owned();
    }
    if out.as_bytes()[0].is_ascii_digit() {
        out.insert(0, 'c');
    }
    out
}
