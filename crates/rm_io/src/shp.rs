//! Leitura e inspeção de Shapefiles (`.shp`, `.dbf`, `.prj`, `.cpg`).

use crate::encoding::{TextEncoding, detect_bytes_encoding};
use crate::{
    ImportError, ImportProgress, ImportResult, default_style, multi_layer_folder_result,
    pick_feature_name, reproject_features_to_wgs84_with_progress, single_layer_result,
};
use geo_types::Geometry;
use rm_core::{AttrValue, Feature, FeatureId, VectorLayer};
use rm_crs::{CrsSpec, DetectedCrs, parse_wkt_crs};
use shapefile::Shape;
use shapefile::dbase::{self, FieldValue, encoding::EncodingRs};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Path, PathBuf};
use zip::ZipArchive;

/// Metadados detectados para um conjunto Shapefile antes da importação completa.
#[derive(Debug, Clone)]
pub struct ShapefileInspection {
    pub path: PathBuf,
    pub layer_name: String,
    pub detected_crs: Option<DetectedCrs>,
    pub detected_encoding: TextEncoding,
    pub from_cpg: bool,
    pub encoding_uncertain: bool,
    pub has_dbf: bool,
    pub preview_columns: Vec<String>,
    pub preview_rows: Vec<Vec<String>>,
    pub record_count: Option<usize>,
}

/// Parâmetros escolhidos para importar um Shapefile.
#[derive(Debug, Clone)]
pub struct ShapefileOptions {
    pub crs: CrsSpec,
    pub encoding: TextEncoding,
    pub layer_name: Option<String>,
    pub style_index: usize,
}

/// Inspeciona arquivos `.prj`, `.cpg` e amostra do `.dbf` para pré-visualização e escolha de `SRC`/codificação.
pub fn inspect_shapefile(
    path: &Path,
    encoding_override: Option<TextEncoding>,
) -> Result<ShapefileInspection, ImportError> {
    if !path.is_file() {
        return Err(ImportError::Shapefile(format!(
            "Arquivo não encontrado: {}",
            path.display()
        )));
    }

    let layer_name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Camada SHP")
        .to_owned();

    let detected_crs = find_companion_file(path, "prj")
        .and_then(|prj| fs::read_to_string(prj).ok())
        .and_then(|wkt| parse_wkt_crs(&wkt));

    let cpg_encoding = find_companion_file(path, "cpg")
        .and_then(|cpg| fs::read_to_string(cpg).ok())
        .and_then(|txt| TextEncoding::from_cpg(&txt));

    let dbf_path = find_companion_file(path, "dbf");
    let has_dbf = dbf_path.is_some();

    let (detected_encoding, from_cpg, encoding_uncertain) = if let Some(ov) = encoding_override {
        (ov, false, false)
    } else if let Some(enc) = cpg_encoding {
        (enc, true, false)
    } else if let Some(dbf) = &dbf_path {
        let sample = read_dbf_sample_bytes(dbf, 64 * 1024).unwrap_or_default();
        let (enc, uncertain) = detect_bytes_encoding(&sample);
        (enc, false, uncertain)
    } else {
        (TextEncoding::Utf8, false, false)
    };

    let shape_reader = shapefile::ShapeReader::from_path(path)
        .map_err(|e| ImportError::Shapefile(e.to_string()))?;
    let record_count = shape_reader.shape_count().ok();

    let mut preview_columns = Vec::new();
    let mut preview_rows = Vec::new();
    if let Some(dbf) = &dbf_path {
        let mut reader = open_dbf_reader(dbf, detected_encoding)?;
        preview_columns = reader
            .fields()
            .iter()
            .map(|f| f.name().to_owned())
            .collect();
        for rec_res in reader.iter_records().take(5) {
            let Ok(rec) = rec_res else {
                continue;
            };
            let row = preview_columns
                .iter()
                .map(|col| {
                    rec.get(col)
                        .map_or_else(String::new, field_value_to_preview_string)
                })
                .collect();
            preview_rows.push(row);
        }
    }

    Ok(ShapefileInspection {
        path: path.to_path_buf(),
        layer_name,
        detected_crs,
        detected_encoding,
        from_cpg,
        encoding_uncertain,
        has_dbf,
        preview_columns,
        preview_rows,
        record_count,
    })
}

/// Importa um Shapefile (`.shp` + `.dbf` opcional) reprojetando todas as geometrias para `WGS 84`.
pub fn import_shapefile(
    path: &Path,
    options: &ShapefileOptions,
) -> Result<ImportResult, ImportError> {
    import_shapefile_with_progress(path, options, None)
}

/// Importa um Shapefile (`.shp` + `.dbf` opcional) reportando progresso lock-free.
pub fn import_shapefile_with_progress(
    path: &Path,
    options: &ShapefileOptions,
    progress: Option<&ImportProgress>,
) -> Result<ImportResult, ImportError> {
    let result = import_shapefile_range(path, options, progress, 0.0, 1.0)?;
    if let Some(p) = progress {
        p.finish();
    }
    Ok(result)
}

fn import_shapefile_range(
    path: &Path,
    options: &ShapefileOptions,
    progress: Option<&ImportProgress>,
    range_start: f32,
    range_end: f32,
) -> Result<ImportResult, ImportError> {
    let layer_name = options.layer_name.clone().unwrap_or_else(|| {
        path.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Camada SHP")
            .to_owned()
    });

    let mut shape_reader = shapefile::ShapeReader::from_path(path)
        .map_err(|e| ImportError::Shapefile(e.to_string()))?;
    let total_hint = shape_reader.shape_count().unwrap_or(0);
    let _span = tracing::info_span!("import_shapefile", records = total_hint).entered();

    let mut dbf_reader = find_companion_file(path, "dbf")
        .map(|dbf| open_dbf_reader(&dbf, options.encoding))
        .transpose()?;

    let mut warnings = Vec::new();
    if dbf_reader.is_none() {
        warnings.push("Arquivo .dbf ausente; atributos não carregados.".to_owned());
    }

    let needs_reproj = !matches!(options.crs, CrsSpec::Epsg(4326));
    let read_end = if needs_reproj {
        range_start + (range_end - range_start) * 0.60
    } else {
        range_end
    };

    let mut features = Vec::with_capacity(total_hint);
    let mut skipped_nulls = 0usize;

    let mut shape_iter = shape_reader.iter_shapes();
    let mut rec_iter = dbf_reader.as_mut().map(dbase::Reader::iter_records);

    for idx in 0usize.. {
        let Some(shape_res) = shape_iter.next() else {
            break;
        };
        let shape = shape_res.map_err(|e| ImportError::Shapefile(e.to_string()))?;

        if let Some(p) = progress
            && total_hint > 0
            && (total_hint <= 1024 || idx.trailing_zeros() >= 6 || idx + 1 >= total_hint)
        {
            p.set_range_step(idx + 1, total_hint, range_start, read_end);
        }

        let Some(geometry) = shape_to_geometry(shape)? else {
            skipped_nulls += 1;
            continue;
        };

        let rec_opt = match rec_iter.as_mut().and_then(Iterator::next) {
            Some(Ok(rec)) => Some(rec),
            Some(Err(e)) => {
                warnings.push(format!(
                    "Registro {idx}: atributos ignorados devido a dado inválido ({e})."
                ));
                None
            }
            None => None,
        };

        let attributes = rec_opt.map_or_default(record_to_attrs);
        let name = pick_feature_name(&attributes, &layer_name, idx);
        features.push(Feature {
            id: FeatureId::new(),
            name,
            description: String::new(),
            geometry,
            attributes,
            style_override: None,
            label_override: None,
            icon_href: None,
        });
    }

    let skipped_reproj = reproject_features_to_wgs84_with_progress(
        &mut features,
        &options.crs,
        progress,
        read_end,
        range_end,
    )?;
    let skipped_total = skipped_nulls + skipped_reproj;
    if skipped_total > 0 {
        warnings.push(format!(
            "{skipped_total} feição(ões) vazia(s) ou com coordenada fora do domínio do SRC ignorada(s)."
        ));
    }

    if features.is_empty() {
        return Err(ImportError::EmptyResult);
    }

    let mut layer = VectorLayer::new_empty(layer_name, default_style(options.style_index));
    layer.features = features;

    Ok(single_layer_result(
        layer,
        warnings,
        skipped_total,
        options.crs.display_label(),
    ))
}

fn open_dbf_reader(
    dbf_path: &Path,
    encoding: TextEncoding,
) -> Result<dbase::Reader<BufReader<File>>, ImportError> {
    let builder = match encoding {
        TextEncoding::Auto => dbase::ReaderBuilder::new(),
        other => {
            let enc = EncodingRs::from(other.to_encoding_rs());
            dbase::ReaderBuilder::new().with_encoding(enc)
        }
    };
    builder
        .open(dbf_path)
        .map_err(|e| ImportError::Shapefile(format!("Falha ao ler .dbf: {e}")))
}

fn find_companion_file(shp_path: &Path, ext_lower: &str) -> Option<PathBuf> {
    let direct = shp_path.with_extension(ext_lower);
    if direct.is_file() {
        return Some(direct);
    }
    let upper = shp_path.with_extension(ext_lower.to_ascii_uppercase());
    if upper.is_file() {
        return Some(upper);
    }
    let parent = shp_path.parent()?;
    let target_stem = shp_path.file_stem()?.to_string_lossy();
    let entries = fs::read_dir(parent).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if let (Some(stem), Some(ext)) = (p.file_stem(), p.extension())
            && stem.to_string_lossy().eq_ignore_ascii_case(&target_stem)
            && ext.to_string_lossy().eq_ignore_ascii_case(ext_lower)
            && p.is_file()
        {
            return Some(p);
        }
    }
    None
}

fn read_dbf_sample_bytes(path: &Path, max_bytes: usize) -> std::io::Result<Vec<u8>> {
    use std::io::Read as _;
    let mut file = File::open(path)?;
    let mut buf = vec![0u8; max_bytes];
    let n = file.read(&mut buf)?;
    buf.truncate(n);
    Ok(buf)
}

fn shape_to_geometry(shape: Shape) -> Result<Option<Geometry<f64>>, ImportError> {
    if matches!(shape, Shape::NullShape) {
        return Ok(None);
    }
    let geom = Geometry::<f64>::try_from(shape)
        .map_err(|e| ImportError::Shapefile(format!("Geometria inválida: {e}")))?;
    Ok(Some(geom))
}

fn record_to_attrs(record: dbase::Record) -> BTreeMap<String, AttrValue> {
    let mut out = BTreeMap::new();
    for (name, value) in record {
        let attr = match value {
            FieldValue::Character(Some(s)) | FieldValue::Memo(s) => AttrValue::Text(s),
            FieldValue::Numeric(Some(n)) => float_or_int(n),
            FieldValue::Float(Some(f)) => AttrValue::Float(f64::from(f)),
            FieldValue::Integer(i) => AttrValue::Int(i64::from(i)),
            FieldValue::Double(d) | FieldValue::Currency(d) => AttrValue::Float(d),
            FieldValue::Logical(Some(b)) => AttrValue::Bool(b),
            FieldValue::Date(Some(d)) => {
                AttrValue::Text(format!("{:04}-{:02}-{:02}", d.year(), d.month(), d.day()))
            }
            FieldValue::DateTime(dt) => {
                let d = dt.date();
                let t = dt.time();
                AttrValue::Text(format!(
                    "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
                    d.year(),
                    d.month(),
                    d.day(),
                    t.hours(),
                    t.minutes(),
                    t.seconds()
                ))
            }
            FieldValue::Character(None)
            | FieldValue::Numeric(None)
            | FieldValue::Float(None)
            | FieldValue::Logical(None)
            | FieldValue::Date(None) => AttrValue::Null,
        };
        out.insert(name, attr);
    }
    out
}

#[allow(clippy::cast_possible_truncation)]
fn float_or_int(v: f64) -> AttrValue {
    if v.is_finite()
        && v.fract() == 0.0
        && (-9_007_199_254_740_991.0..=9_007_199_254_740_991.0).contains(&v)
    {
        AttrValue::Int(v as i64)
    } else {
        AttrValue::Float(v)
    }
}

fn field_value_to_preview_string(value: &FieldValue) -> String {
    match value {
        FieldValue::Character(Some(s)) | FieldValue::Memo(s) => s.clone(),
        FieldValue::Numeric(Some(n)) => n.to_string(),
        FieldValue::Float(Some(f)) => f.to_string(),
        FieldValue::Integer(i) => i.to_string(),
        FieldValue::Double(d) | FieldValue::Currency(d) => d.to_string(),
        FieldValue::Logical(Some(b)) => b.to_string(),
        FieldValue::Date(Some(d)) => format!("{:04}-{:02}-{:02}", d.year(), d.month(), d.day()),
        FieldValue::DateTime(dt) => format!(
            "{:04}-{:02}-{:02}",
            dt.date().year(),
            dt.date().month(),
            dt.date().day()
        ),
        FieldValue::Character(None)
        | FieldValue::Numeric(None)
        | FieldValue::Float(None)
        | FieldValue::Logical(None)
        | FieldValue::Date(None) => String::new(),
    }
}

/// Inspeciona todos os `.shp` contidos em um `.zip`, lendo os arquivos companheiros
/// (`.prj`, `.cpg`, `.dbf`) diretamente do arquivo compactado.
pub fn inspect_shapefile_zip(zip_path: &Path) -> Result<Vec<ShapefileInspection>, ImportError> {
    let file = File::open(zip_path)
        .map_err(|e| ImportError::ZipShapefile(format!("Falha ao abrir .zip: {e}")))?;
    let mut archive = ZipArchive::new(BufReader::new(file))
        .map_err(|e| ImportError::ZipShapefile(format!("Falha ao ler .zip: {e}")))?;

    let mut shp_entries: Vec<String> = Vec::new();
    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| ImportError::ZipShapefile(format!("Falha ao ler entrada do .zip: {e}")))?;
        if entry.is_dir() {
            continue;
        }
        let name = entry
            .name()
            .map_err(|e| ImportError::ZipShapefile(format!("Falha ao ler nome da entrada: {e}")))?;
        if name.to_ascii_lowercase().ends_with(".shp") {
            shp_entries.push(name.to_string());
        }
    }

    if shp_entries.is_empty() {
        return Err(ImportError::ZipShapefile(
            "Nenhum arquivo .shp encontrado no .zip.".to_owned(),
        ));
    }

    let mut inspections = Vec::new();
    for shp_name in shp_entries {
        let _layer_name = std::path::Path::new(&shp_name)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Camada SHP")
            .to_owned();

        // Extrai o conjunto de arquivos do shapefile para um diretório temporário.
        let tmp_dir = std::env::temp_dir().join(format!(
            "rm_shp_zip_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        fs::create_dir_all(&tmp_dir).map_err(|e| {
            ImportError::ZipShapefile(format!("Falha ao criar diretório temporário: {e}"))
        })?;

        let stem = std::path::Path::new(&shp_name)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("layer");
        for ext in ["shp", "dbf", "prj", "cpg", "SHX", "shx"] {
            let entry_name = format!("{stem}.{ext}");
            if let Ok(mut entry) = archive.by_name(&entry_name) {
                let out_path = tmp_dir.join(&entry_name);
                let mut out_file = File::create(&out_path).map_err(|e| {
                    ImportError::ZipShapefile(format!("Falha ao gravar {entry_name}: {e}"))
                })?;
                std::io::copy(&mut entry, &mut out_file).map_err(|e| {
                    ImportError::ZipShapefile(format!("Falha ao extrair {entry_name}: {e}"))
                })?;
            }
        }

        let shp_path = tmp_dir.join(format!("{stem}.shp"));
        let inspection = inspect_shapefile(&shp_path, None)
            .map_err(|e| ImportError::ZipShapefile(e.to_string()))?;
        inspections.push(inspection);

        // Limpa o diretório temporário desta camada.
        let _ = fs::remove_dir_all(&tmp_dir);
    }

    Ok(inspections)
}

/// Importa todos os `.shp` contidos em um `.zip` como camadas separadas em uma pasta.
pub fn import_shapefile_zip(
    zip_path: &Path,
    options: &ShapefileOptions,
) -> Result<ImportResult, ImportError> {
    import_shapefile_zip_with_progress(zip_path, options, None)
}

/// Importa todos os `.shp` contidos em um `.zip` reportando progresso lock-free.
#[allow(clippy::too_many_lines)]
pub fn import_shapefile_zip_with_progress(
    zip_path: &Path,
    options: &ShapefileOptions,
    progress: Option<&ImportProgress>,
) -> Result<ImportResult, ImportError> {
    let file = File::open(zip_path)
        .map_err(|e| ImportError::ZipShapefile(format!("Falha ao abrir .zip: {e}")))?;
    let mut archive = ZipArchive::new(BufReader::new(file))
        .map_err(|e| ImportError::ZipShapefile(format!("Falha ao ler .zip: {e}")))?;

    let mut shp_entries: Vec<String> = Vec::new();
    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| ImportError::ZipShapefile(format!("Falha ao ler entrada do .zip: {e}")))?;
        if entry.is_dir() {
            continue;
        }
        if entry
            .name()
            .map_err(|e| ImportError::ZipShapefile(format!("Falha ao ler nome da entrada: {e}")))?
            .to_ascii_lowercase()
            .ends_with(".shp")
        {
            shp_entries.push(
                entry
                    .name()
                    .map_err(|e| {
                        ImportError::ZipShapefile(format!("Falha ao ler nome da entrada: {e}"))
                    })?
                    .to_string(),
            );
        }
    }

    if shp_entries.is_empty() {
        return Err(ImportError::ZipShapefile(
            "Nenhum arquivo .shp encontrado no .zip.".to_owned(),
        ));
    }

    let folder_name = zip_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Shapefile ZIP")
        .to_owned();

    let mut layers = Vec::new();
    let mut warnings = Vec::new();
    let mut total_skipped = 0usize;
    let total_entries = shp_entries.len();

    for (idx, shp_name) in shp_entries.into_iter().enumerate() {
        #[allow(clippy::cast_precision_loss)]
        let layer_start = idx as f32 / total_entries as f32;
        #[allow(clippy::cast_precision_loss)]
        let layer_end = (idx + 1) as f32 / total_entries as f32;

        let stem = std::path::Path::new(&shp_name)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("layer");
        let layer_name = options
            .layer_name
            .clone()
            .unwrap_or_else(|| format!("{folder_name} / {stem}"));

        let tmp_dir = std::env::temp_dir().join(format!(
            "rm_shp_zip_{}_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos()),
            idx
        ));
        fs::create_dir_all(&tmp_dir).map_err(|e| {
            ImportError::ZipShapefile(format!("Falha ao criar diretório temporário: {e}"))
        })?;

        // Extrai arquivos companheiros deste shapefile.
        for ext in ["shp", "dbf", "prj", "cpg", "SHX", "shx"] {
            let entry_name = format!("{stem}.{ext}");
            if let Ok(mut entry) = archive.by_name(&entry_name) {
                let out_path = tmp_dir.join(&entry_name);
                let mut out_file = File::create(&out_path).map_err(|e| {
                    ImportError::ZipShapefile(format!("Falha ao gravar {entry_name}: {e}"))
                })?;
                std::io::copy(&mut entry, &mut out_file).map_err(|e| {
                    ImportError::ZipShapefile(format!("Falha ao extrair {entry_name}: {e}"))
                })?;
            }
        }

        let shp_path = tmp_dir.join(format!("{stem}.shp"));
        let layer_opts = ShapefileOptions {
            crs: options.crs.clone(),
            encoding: options.encoding,
            layer_name: Some(layer_name.clone()),
            style_index: options.style_index,
        };
        let result =
            import_shapefile_range(&shp_path, &layer_opts, progress, layer_start, layer_end)
                .map_err(|e| {
                    ImportError::ZipShapefile(format!("Falha ao importar {layer_name}: {e}"))
                })?;

        // Reverte o parent do snapshot para None (será ajustado por multi_layer_folder_result).
        let layer = result.layers.into_iter().next().ok_or_else(|| {
            ImportError::ZipShapefile(format!("Nenhuma camada retornada para {layer_name}"))
        })?;
        total_skipped += result.stats.skipped_count;
        if !result.warnings.is_empty() {
            warnings.extend(result.warnings);
        }
        layers.push(layer);

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    if layers.is_empty() {
        return Err(ImportError::EmptyResult);
    }

    if let Some(p) = progress {
        p.finish();
    }

    Ok(multi_layer_folder_result(
        folder_name,
        layers,
        warnings,
        total_skipped,
        options.crs.display_label(),
    ))
}
