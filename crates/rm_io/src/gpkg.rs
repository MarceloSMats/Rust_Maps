//! Leitura e inspeção de arquivos `GeoPackage` externos (`.gpkg`).

use crate::{
    ImportError, ImportProgress, ImportResult, default_style, multi_layer_folder_result,
    pick_feature_name, reproject_features_to_wgs84_with_progress, single_layer_result,
};
use rm_core::{AttrValue, Feature, FeatureId, VectorLayer};
use rm_crs::{CrsSpec, DetectedCrs, lookup_epsg, parse_wkt_crs};
use rm_store::gpkg_binary::decode_gpkg_geometry_with_srid;
use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

/// Metadados de uma tabela de feições encontrada em um `.gpkg`.
#[derive(Debug, Clone)]
pub struct GpkgTableInfo {
    pub table_name: String,
    pub identifier: String,
    pub geom_column: String,
    pub geom_type: String,
    pub srs_id: i32,
    pub detected_crs: Option<DetectedCrs>,
    pub feature_count: usize,
}

/// Resultado da inspeção inicial de um `.gpkg`.
#[derive(Debug, Clone)]
pub struct GpkgInspection {
    pub path: PathBuf,
    pub name: String,
    pub tables: Vec<GpkgTableInfo>,
}

/// Opções selecionadas pelo usuário para importar tabelas de um `.gpkg`.
#[derive(Debug, Clone)]
pub struct GpkgOptions {
    pub selected_tables: Vec<String>,
    pub crs_overrides: HashMap<String, CrsSpec>,
    pub style_index: usize,
}

/// Lista todas as camadas vetoriais (`data_type = 'features'`) presentes no `GeoPackage`.
pub fn inspect_gpkg(path: &Path) -> Result<GpkgInspection, ImportError> {
    let conn = open_gpkg_readonly(path)?;
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("GeoPackage")
        .to_owned();

    let srs_map = load_srs_map(&conn)?;
    let mut stmt = conn
        .prepare(
            "SELECT c.table_name,
                    COALESCE(NULLIF(c.identifier, ''), c.table_name),
                    gc.column_name,
                    gc.geometry_type_name,
                    COALESCE(gc.srs_id, c.srs_id, 4326)
             FROM gpkg_contents c
             JOIN gpkg_geometry_columns gc ON gc.table_name = c.table_name
             WHERE LOWER(c.data_type) = 'features'
             ORDER BY c.table_name ASC",
        )
        .map_err(|e| {
            ImportError::GeoPackage(format!("Metadados GPKG ausentes ou inválidos: {e}"))
        })?;

    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i32>(4)?,
            ))
        })
        .map_err(|e| ImportError::GeoPackage(e.to_string()))?;

    let mut tables = Vec::new();
    for row in rows {
        let (table_name, identifier, geom_column, geom_type, srs_id) =
            row.map_err(|e| ImportError::GeoPackage(e.to_string()))?;
        let count = count_table_rows(&conn, &table_name).unwrap_or(0);
        let detected_crs = srs_map.get(&srs_id).cloned().flatten();
        tables.push(GpkgTableInfo {
            table_name,
            identifier,
            geom_column,
            geom_type,
            srs_id,
            detected_crs,
            feature_count: count,
        });
    }

    Ok(GpkgInspection {
        path: path.to_path_buf(),
        name,
        tables,
    })
}

/// Importa as tabelas selecionadas de um `.gpkg`, reprojetando-as para `WGS 84`.
pub fn import_gpkg(path: &Path, options: &GpkgOptions) -> Result<ImportResult, ImportError> {
    import_gpkg_with_progress(path, options, None)
}

/// Importa as tabelas selecionadas de um `.gpkg` reportando progresso lock-free.
#[allow(clippy::too_many_lines)]
pub fn import_gpkg_with_progress(
    path: &Path,
    options: &GpkgOptions,
    progress: Option<&ImportProgress>,
) -> Result<ImportResult, ImportError> {
    if options.selected_tables.is_empty() {
        return Err(ImportError::EmptyResult);
    }

    let inspection = inspect_gpkg(path)?;
    let conn = open_gpkg_readonly(path)?;
    let srs_map = load_srs_map(&conn)?;

    let total_expected: usize = options
        .selected_tables
        .iter()
        .filter_map(|name| inspection.tables.iter().find(|t| &t.table_name == name))
        .map(|t| t.feature_count)
        .sum();
    let table_count = options.selected_tables.len();

    let mut layers = Vec::new();
    let mut warnings = Vec::new();
    let mut skipped_total = 0usize;
    let mut crs_labels = Vec::new();
    let mut processed_weight = 0usize;

    for (offset, table_name) in options.selected_tables.iter().enumerate() {
        let Some(info) = inspection
            .tables
            .iter()
            .find(|t| &t.table_name == table_name)
        else {
            warnings.push(format!("Tabela '{table_name}' não encontrada no arquivo."));
            continue;
        };

        let (table_start, table_end) = if total_expected > 0 {
            #[allow(clippy::cast_precision_loss)]
            let start = processed_weight as f32 / total_expected as f32;
            processed_weight += info.feature_count;
            #[allow(clippy::cast_precision_loss)]
            let end = processed_weight as f32 / total_expected as f32;
            (start, end)
        } else {
            #[allow(clippy::cast_precision_loss)]
            let start = offset as f32 / table_count as f32;
            #[allow(clippy::cast_precision_loss)]
            let end = (offset + 1) as f32 / table_count as f32;
            (start, end)
        };

        let source_crs = options
            .crs_overrides
            .get(table_name)
            .cloned()
            .or_else(|| info.detected_crs.as_ref().map(|c| c.spec.clone()))
            .or_else(|| {
                u16::try_from(info.srs_id)
                    .ok()
                    .filter(|code| lookup_epsg(*code).is_some())
                    .map(CrsSpec::Epsg)
            })
            .unwrap_or_else(CrsSpec::wgs84);

        crs_labels.push(source_crs.display_label());

        let needs_reproj = !matches!(source_crs, CrsSpec::Epsg(4326));
        let read_end = if needs_reproj {
            table_start + (table_end - table_start) * 0.65
        } else {
            table_end
        };

        let (mut features, skipped_geom) = read_gpkg_table_features(
            &conn,
            info,
            &srs_map,
            &source_crs,
            progress,
            table_start,
            read_end,
        )?;
        let skipped_reproj = reproject_features_to_wgs84_with_progress(
            &mut features,
            &source_crs,
            progress,
            read_end,
            table_end,
        )?;
        let table_skipped = skipped_geom + skipped_reproj;
        skipped_total += table_skipped;

        if table_skipped > 0 {
            warnings.push(format!(
                "Tabela '{}': {table_skipped} feição(ões) vazia(s) ou inválida(s) ignorada(s).",
                info.identifier
            ));
        }

        let mut layer = VectorLayer::new_empty(
            info.identifier.clone(),
            default_style(options.style_index + offset),
        );
        layer.features = features;
        layers.push(layer);
    }

    let total_features: usize = layers.iter().map(|l| l.features.len()).sum();
    if total_features == 0 {
        return Err(ImportError::EmptyResult);
    }

    let crs_summary = if crs_labels.is_empty() {
        CrsSpec::wgs84().display_label()
    } else {
        crs_labels[0].clone()
    };

    if let Some(p) = progress {
        p.finish();
    }

    if layers.len() == 1 {
        Ok(single_layer_result(
            layers.remove(0),
            warnings,
            skipped_total,
            crs_summary,
        ))
    } else {
        Ok(multi_layer_folder_result(
            inspection.name,
            layers,
            warnings,
            skipped_total,
            crs_summary,
        ))
    }
}

fn open_gpkg_readonly(path: &Path) -> Result<Connection, ImportError> {
    Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| ImportError::GeoPackage(format!("Falha ao abrir GeoPackage: {e}")))
}

fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn count_table_rows(conn: &Connection, table: &str) -> Result<usize, ImportError> {
    let sql = format!("SELECT COUNT(*) FROM {}", quote_ident(table));
    let count: i64 = conn
        .query_row(&sql, [], |r| r.get(0))
        .map_err(|e| ImportError::GeoPackage(e.to_string()))?;
    Ok(count.max(0) as usize)
}

fn load_srs_map(conn: &Connection) -> Result<HashMap<i32, Option<DetectedCrs>>, ImportError> {
    let mut stmt = conn
        .prepare(
            "SELECT srs_id, srs_name, organization, organization_coordsys_id, definition
             FROM gpkg_spatial_ref_sys",
        )
        .map_err(|e| ImportError::GeoPackage(e.to_string()))?;

    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, i32>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i32>(3)?,
                row.get::<_, String>(4)?,
            ))
        })
        .map_err(|e| ImportError::GeoPackage(e.to_string()))?;

    let mut out = HashMap::new();
    for row in rows {
        let (srs_id, srs_name, org, org_code, wkt_def) =
            row.map_err(|e| ImportError::GeoPackage(e.to_string()))?;
        let detected = if org.eq_ignore_ascii_case("EPSG")
            && let Ok(code) = u16::try_from(org_code)
            && lookup_epsg(code).is_some()
        {
            Some(DetectedCrs {
                spec: CrsSpec::Epsg(code),
                label: if srs_name.trim().is_empty() {
                    format!("EPSG:{code}")
                } else {
                    format!("EPSG:{code} — {srs_name}")
                },
            })
        } else {
            parse_wkt_crs(&wkt_def)
        };
        out.insert(srs_id, detected);
    }
    Ok(out)
}

fn read_gpkg_table_features(
    conn: &Connection,
    info: &GpkgTableInfo,
    srs_map: &HashMap<i32, Option<DetectedCrs>>,
    _fallback_crs: &CrsSpec,
    progress: Option<&ImportProgress>,
    range_start: f32,
    range_end: f32,
) -> Result<(Vec<Feature>, usize), ImportError> {
    let _ = srs_map;
    let table_q = quote_ident(&info.table_name);
    let pragma_sql = format!("PRAGMA table_info({table_q})");
    let mut col_stmt = conn
        .prepare(&pragma_sql)
        .map_err(|e| ImportError::GeoPackage(e.to_string()))?;

    let columns: Vec<String> = col_stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|e| ImportError::GeoPackage(e.to_string()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| ImportError::GeoPackage(e.to_string()))?;

    let Some(geom_idx) = columns
        .iter()
        .position(|c| c.eq_ignore_ascii_case(&info.geom_column))
    else {
        return Err(ImportError::GeoPackage(format!(
            "Coluna geométrica '{}' não encontrada na tabela '{}'.",
            info.geom_column, info.table_name
        )));
    };

    let col_list: String = columns
        .iter()
        .map(|c| quote_ident(c))
        .collect::<Vec<_>>()
        .join(", ");
    let select_sql = format!("SELECT {col_list} FROM {table_q}");
    let mut stmt = conn
        .prepare(&select_sql)
        .map_err(|e| ImportError::GeoPackage(e.to_string()))?;

    let mut rows = stmt
        .query([])
        .map_err(|e| ImportError::GeoPackage(e.to_string()))?;

    let mut features = Vec::with_capacity(info.feature_count);
    let mut skipped = 0usize;
    let mut idx = 0usize;

    while let Some(row) = rows
        .next()
        .map_err(|e| ImportError::GeoPackage(e.to_string()))?
    {
        if let Some(p) = progress
            && info.feature_count > 0
            && (info.feature_count <= 1024
                || idx.trailing_zeros() >= 6
                || idx + 1 >= info.feature_count)
        {
            p.set_range_step(idx + 1, info.feature_count, range_start, range_end);
        }

        let geom_ref = row
            .get_ref(geom_idx)
            .map_err(|e| ImportError::GeoPackage(e.to_string()))?;
        let ValueRef::Blob(blob) = geom_ref else {
            skipped += 1;
            idx += 1;
            continue;
        };

        let Ok((_, Some(geometry))) = decode_gpkg_geometry_with_srid(blob) else {
            skipped += 1;
            idx += 1;
            continue;
        };

        let mut attrs = BTreeMap::new();
        for (col_i, col_name) in columns.iter().enumerate() {
            if col_i == geom_idx {
                continue;
            }
            let val = match row
                .get_ref(col_i)
                .map_err(|e| ImportError::GeoPackage(e.to_string()))?
            {
                ValueRef::Null => AttrValue::Null,
                ValueRef::Integer(i) => AttrValue::Int(i),
                ValueRef::Real(f) => AttrValue::Float(f),
                ValueRef::Text(t) => AttrValue::Text(String::from_utf8_lossy(t).into_owned()),
                ValueRef::Blob(b) => AttrValue::Text(format!("<BLOB {} bytes>", b.len())),
            };
            attrs.insert(col_name.clone(), val);
        }

        let name = pick_feature_name(&attrs, &info.identifier, idx);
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
        idx += 1;
    }

    Ok((features, skipped))
}
