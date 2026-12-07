//! Testes integrados e benchmark dos importadores vetoriais (`SHP`, `KML`/`KMZ`, `GPKG`, `CSV`/`WKT`).

use geo_types::{Geometry, LineString, Point, Polygon, coord};
use rm_core::{AttrValue, ColorRgba, TreeNodeKind};
use rm_crs::CrsSpec;
use rm_io::{
    CsvGeometryMode, CsvOptions, GpkgOptions, ImportProgress, KmlOptions, ShapefileOptions,
    TextEncoding, import_csv, import_csv_with_progress, import_gpkg, import_gpkg_with_progress,
    import_kml_or_kmz, import_kml_or_kmz_with_progress, import_shapefile,
    import_shapefile_with_progress, import_shapefile_zip_with_progress, inspect_csv, inspect_gpkg,
    inspect_shapefile,
};
use rm_store::gpkg_binary::encode_gpkg_geometry;
use rusqlite::{Connection, params};
use shapefile::dbase::{self, FieldValue, encoding::EncodingRs};
use shapefile::{Point as ShpPoint, Polygon as ShpPolygon, PolygonRing, Writer as ShpWriter};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

fn write_test_polygon_shapefile(shp_path: &Path, count: usize, with_prj: bool, with_cpg: bool) {
    let table_builder =
        dbase::TableWriterBuilder::with_encoding(EncodingRs::from(encoding_rs::WINDOWS_1252))
            .add_character_field("MUNICIPIO".try_into().unwrap(), 32)
            .add_numeric_field("AREA_HA".try_into().unwrap(), 10, 2);

    let mut writer = ShpWriter::from_path(shp_path, table_builder).expect("criar shp");
    for i in 0..count {
        #[allow(clippy::cast_precision_loss)]
        let dx = (i % 100) as f64 * 120.0;
        #[allow(clippy::cast_precision_loss)]
        let dy = (i / 100) as f64 * 120.0;
        let x0 = 333_000.0 + dx;
        let y0 = 7_394_000.0 + dy;
        let ring = PolygonRing::Outer(vec![
            ShpPoint::new(x0, y0),
            ShpPoint::new(x0, y0 + 100.0),
            ShpPoint::new(x0 + 100.0, y0 + 100.0),
            ShpPoint::new(x0 + 100.0, y0),
            ShpPoint::new(x0, y0),
        ]);
        let poly = ShpPolygon::new(ring);

        let mut rec = dbase::Record::default();
        let label = if i == 0 {
            "São Paulo — Região Área 1".to_owned()
        } else {
            format!("Município {i}")
        };
        rec.insert("MUNICIPIO".to_owned(), FieldValue::Character(Some(label)));
        rec.insert("AREA_HA".to_owned(), FieldValue::Numeric(Some(1.0)));
        writer
            .write_shape_and_record(&poly, &rec)
            .expect("gravar shape");
    }
    drop(writer);

    if with_prj {
        let prj = r#"PROJCS["SIRGAS_2000_UTM_Zone_23S",GEOGCS["GCS_SIRGAS_2000",DATUM["D_SIRGAS_2000",SPHEROID["GRS_1980",6378137.0,298.257222101]],PRIMEM["Greenwich",0.0],UNIT["Degree",0.0174532925199433]],PROJECTION["Transverse_Mercator"],PARAMETER["False_Easting",500000.0],PARAMETER["False_Northing",10000000.0],PARAMETER["Central_Meridian",-45.0],PARAMETER["Scale_Factor",0.9996],PARAMETER["Latitude_Of_Origin",0.0],UNIT["Meter",1.0]]"#;
        fs::write(shp_path.with_extension("prj"), prj).expect("gravar prj");
    }
    if with_cpg {
        fs::write(shp_path.with_extension("cpg"), "ISO-8859-1\n").expect("gravar cpg");
    }
}

#[test]
fn importa_shapefile_sirgas_2000_utm_com_acentos_latin1() {
    let dir = std::env::temp_dir().join("rustmaps_test_shp_utm");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let shp_path = dir.join("lotes_sigef.shp");

    write_test_polygon_shapefile(&shp_path, 3, true, true);

    let inspection = inspect_shapefile(&shp_path, None).expect("inspecionar shp");
    let det = inspection.detected_crs.expect("CRS detectado do .prj");
    assert_eq!(det.spec, CrsSpec::Epsg(31983));
    assert!(inspection.from_cpg);
    assert_eq!(inspection.detected_encoding, TextEncoding::Windows1252);
    assert_eq!(inspection.preview_rows.len(), 3);
    assert_eq!(inspection.preview_rows[0][0], "São Paulo — Região Área 1");

    let res = import_shapefile(
        &shp_path,
        &ShapefileOptions {
            crs: det.spec,
            encoding: inspection.detected_encoding,
            layer_name: None,
            style_index: 0,
        },
    )
    .expect("importar shp");

    assert_eq!(res.layers.len(), 1);
    let layer = &res.layers[0];
    assert_eq!(layer.features.len(), 3);
    assert_eq!(layer.features[0].name, "São Paulo — Região Área 1");

    let bounds = layer.bounds_wgs84().expect("bounds");
    assert!((bounds[0] - (-46.636)).abs() < 0.02);
    assert!((bounds[1] - (-23.556)).abs() < 0.02);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn importa_shapefile_com_data_invalida_nao_aborta() {
    let dir = std::env::temp_dir().join("rustmaps_test_shp_bad_date");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let shp_path = dir.join("lotes.shp");

    // Grava .shp/.dbf/.shx com campos NOME (texto) e DATA (date) e 2 registros,
    // ambos com datas inicialmente válidas.
    let table_builder =
        dbase::TableWriterBuilder::with_encoding(EncodingRs::from(encoding_rs::WINDOWS_1252))
            .add_character_field("NOME".try_into().unwrap(), 32)
            .add_date_field("DATA".try_into().unwrap());

    let mut writer = ShpWriter::from_path(&shp_path, table_builder).expect("criar shp");
    let point = ShpPoint::new(0.0, 0.0);
    for i in 0..2 {
        let mut rec = dbase::Record::default();
        rec.insert(
            "NOME".to_owned(),
            FieldValue::Character(Some(format!("Lote {i}"))),
        );
        rec.insert(
            "DATA".to_owned(),
            FieldValue::Date(Some(dbase::Date::new(15, 6, 2025).unwrap())),
        );
        writer
            .write_shape_and_record(&point, &rec)
            .expect("gravar shape");
    }
    drop(writer);

    // Corrompe o campo DATA do segundo registro para mês 0 (bytes "20250001"),
    // reproduzindo "Invalid date: Month must be 1..=12, got 0" na leitura.
    let mut dbf = fs::read(shp_path.with_extension("dbf")).expect("ler dbf");
    let header_size = u16::from_le_bytes([dbf[8], dbf[9]]) as usize;
    let record_size = u16::from_le_bytes([dbf[10], dbf[11]]) as usize;
    // Segundo registro (índice 1): cabecalho + 1 registro completo + deletion flag(1) + NOME(32).
    let date_offset = header_size + record_size + 1 + 32;
    dbf[date_offset..date_offset + 8].copy_from_slice(b"20250001");
    fs::write(shp_path.with_extension("dbf"), &dbf).expect("reescrever dbf com data invalida");

    let inspection = inspect_shapefile(&shp_path, None).expect("inspecionar shp");
    assert_eq!(inspection.preview_columns, vec!["NOME", "DATA"]);

    let res = import_shapefile(
        &shp_path,
        &ShapefileOptions {
            crs: CrsSpec::Epsg(4326),
            encoding: TextEncoding::Utf8,
            layer_name: None,
            style_index: 0,
        },
    )
    .expect("importar shp nao deve abortar por data invalida");

    assert_eq!(res.layers.len(), 1);
    assert!(
        !res.warnings.is_empty(),
        "deve haver aviso sobre o registro invalido"
    );
    let layer = &res.layers[0];
    assert_eq!(
        layer.features.len(),
        2,
        "ambas as feicoes devem ser importadas"
    );

    let f0 = &layer.features[0];
    assert_eq!(
        f0.attributes.get("NOME"),
        Some(&AttrValue::Text("Lote 0".to_owned()))
    );
    assert_eq!(
        f0.attributes.get("DATA"),
        Some(&AttrValue::Text("2025-06-15".to_owned()))
    );

    let f1 = &layer.features[1];
    // Registro com campo de data invalido: o dbase nao entrega nenhum atributo
    // desse registro, mas a feicao (geometria) ainda e importada.
    assert!(f1.attributes.is_empty());
    assert!(!f1.attributes.contains_key("DATA"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn shapefile_sem_prj_exige_escolha_e_aceita_sirgas_manual() {
    let dir = std::env::temp_dir().join("rustmaps_test_shp_noprj");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let shp_path = dir.join("sem_prj.shp");

    write_test_polygon_shapefile(&shp_path, 1, false, false);

    let inspection = inspect_shapefile(&shp_path, None).expect("inspecionar");
    assert!(inspection.detected_crs.is_none());

    let res = import_shapefile(
        &shp_path,
        &ShapefileOptions {
            crs: CrsSpec::Epsg(31983),
            encoding: TextEncoding::Windows1252,
            layer_name: Some("Manual".to_owned()),
            style_index: 1,
        },
    )
    .expect("importar shp com CRS manual");
    assert_eq!(res.layers[0].features.len(), 1);

    let _ = fs::remove_dir_all(&dir);
}

const KMZ_TEST_KML: &str = r##"<?xml version="1.0" encoding="UTF-8"?>
<kml xmlns="http://www.opengis.net/kml/2.2">
<Document>
  <name>Projeto Campo</name>
  <Style id="estiloVerde">
    <LineStyle><color>ff10b981</color><width>3.5</width></LineStyle>
    <PolyStyle><color>6610b981</color><fill>1</fill><outline>1</outline></PolyStyle>
    <IconStyle><color>ff00ff00</color><scale>1.2</scale><Icon><href>files/pin.png</href></Icon></IconStyle>
  </Style>
  <StyleMap id="mapaEstilo">
    <Pair><key>normal</key><styleUrl>#estiloVerde</styleUrl></Pair>
    <Pair><key>highlight</key><styleUrl>#estiloVerde</styleUrl></Pair>
  </StyleMap>
  <Folder>
    <name>Talhões</name>
    <Placemark>
      <name>Talhão Norte</name>
      <description><![CDATA[<b>Área produtiva</b>]]></description>
      <styleUrl>#mapaEstilo</styleUrl>
      <ExtendedData>
        <Data name="cultura"><value>Soja</value></Data>
        <SchemaData schemaUrl="#s1">
          <SimpleData name="area_ha">125.5</SimpleData>
        </SchemaData>
      </ExtendedData>
      <Polygon>
        <outerBoundaryIs><LinearRing><coordinates>-47.9,-15.8,0 -47.8,-15.8,0 -47.8,-15.9,0 -47.9,-15.9,0 -47.9,-15.8,0</coordinates></LinearRing></outerBoundaryIs>
        <innerBoundaryIs><LinearRing><coordinates>-47.87,-15.83,0 -47.83,-15.83,0 -47.83,-15.87,0 -47.87,-15.87,0 -47.87,-15.83,0</coordinates></LinearRing></innerBoundaryIs>
      </Polygon>
    </Placemark>
    <Placemark>
      <name>Sede</name>
      <styleUrl>#mapaEstilo</styleUrl>
      <Point><coordinates>-47.85,-15.85,0</coordinates></Point>
    </Placemark>
    <Placemark>
      <name>Múltiplo</name>
      <MultiGeometry>
        <LineString><coordinates>-47.9,-15.85,0 -47.8,-15.85,0</coordinates></LineString>
        <Point><coordinates>-47.85,-15.80,0</coordinates></Point>
      </MultiGeometry>
    </Placemark>
  </Folder>
  <Folder>
    <name>Cartas</name>
    <GroundOverlay>
      <name>Ortofoto 2026</name>
      <color>ccffffff</color>
      <Icon><href>files/overlay.png</href></Icon>
      <LatLonBox><north>-15.7</north><south>-15.9</south><east>-47.7</east><west>-47.9</west><rotation>15</rotation></LatLonBox>
    </GroundOverlay>
  </Folder>
</Document>
</kml>"##;

#[test]
fn importa_kmz_com_pastas_estilos_extended_data_icone_e_ground_overlay() {
    let dir = std::env::temp_dir().join("rustmaps_test_kmz");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let kmz_path = dir.join("projeto_campo.kmz");

    let kml_body = KMZ_TEST_KML;

    let file = File::create(&kmz_path).expect("criar kmz");
    let mut zip = ZipWriter::new(file);
    zip.start_file("doc.kml", SimpleFileOptions::default())
        .unwrap();
    zip.write_all(kml_body.as_bytes()).unwrap();
    zip.start_file("files/pin.png", SimpleFileOptions::default())
        .unwrap();
    zip.write_all(&[137, 80, 78, 71, 1, 2]).unwrap();
    zip.start_file("files/overlay.png", SimpleFileOptions::default())
        .unwrap();
    zip.write_all(&[137, 80, 78, 71, 9, 8]).unwrap();
    zip.finish().unwrap();

    let res = import_kml_or_kmz(
        &kmz_path,
        &KmlOptions {
            style_index: 0,
            layer_name: None,
        },
    )
    .expect("importar kmz");

    assert_eq!(res.layers.len(), 2);
    assert!(matches!(
        res.nodes.iter().find(|n| n.id == res.root_node).map(|n| &n.kind),
        Some(TreeNodeKind::Folder(f)) if f.name == "Projeto Campo"
    ));

    let talhoes = res
        .layers
        .iter()
        .find(|l| l.name == "Talhões")
        .expect("talhoes");
    assert_eq!(talhoes.features.len(), 3);
    assert_eq!(
        talhoes.features[0].attributes.get("cultura"),
        Some(&AttrValue::Text("Soja".to_owned()))
    );
    assert_eq!(
        talhoes.features[0].attributes.get("area_ha"),
        Some(&AttrValue::Float(125.5))
    );
    // Verifica conversão KML aabbggrr `ff10b981` -> RGBA (r=0x81=129, g=0xb9=185, b=0x10=16, a=255)
    assert_eq!(
        talhoes.style.stroke_color,
        ColorRgba::from_rgba(129, 185, 16, 255)
    );
    assert_eq!(
        talhoes.features[1].icon_href.as_deref(),
        Some("files/pin.png")
    );
    assert_eq!(
        talhoes.embedded_icons.get("files/pin.png"),
        Some(&vec![137, 80, 78, 71, 1, 2])
    );
    assert!(
        matches!(talhoes.features[0].geometry, Geometry::Polygon(ref p) if p.interiors().len() == 1)
    );
    assert!(matches!(
        talhoes.features[2].geometry,
        Geometry::GeometryCollection(_)
    ));

    let cartas = res
        .layers
        .iter()
        .find(|l| l.name == "Cartas")
        .expect("cartas");
    assert_eq!(cartas.ground_overlays.len(), 1);
    assert_eq!(
        cartas.ground_overlays[0].image_bytes,
        Some(vec![137, 80, 78, 71, 9, 8])
    );
    assert!((cartas.ground_overlays[0].rotation_deg - 15.0).abs() < 1e-9);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn inspeciona_e_importa_geopackage_multicamada_com_reprojecao() {
    let dir = std::env::temp_dir().join("rustmaps_test_gpkg_ext");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let gpkg_path = dir.join("base_ibge.gpkg");

    let conn = Connection::open(&gpkg_path).expect("criar gpkg");
    conn.execute_batch(
        "CREATE TABLE gpkg_spatial_ref_sys (srs_name TEXT NOT NULL, srs_id INTEGER NOT NULL PRIMARY KEY, organization TEXT NOT NULL, organization_coordsys_id INTEGER NOT NULL, definition TEXT NOT NULL, description TEXT);
         CREATE TABLE gpkg_contents (table_name TEXT NOT NULL PRIMARY KEY, data_type TEXT NOT NULL, identifier TEXT, description TEXT DEFAULT '', last_change DATETIME, min_x DOUBLE, min_y DOUBLE, max_x DOUBLE, max_y DOUBLE, srs_id INTEGER);
         CREATE TABLE gpkg_geometry_columns (table_name TEXT NOT NULL, column_name TEXT NOT NULL, geometry_type_name TEXT NOT NULL, srs_id INTEGER NOT NULL, z TINYINT NOT NULL, m TINYINT NOT NULL);
         INSERT INTO gpkg_spatial_ref_sys VALUES ('SIRGAS 2000', 4674, 'EPSG', 4674, 'GEOGCS[\"SIRGAS 2000\"]', '');
         INSERT INTO gpkg_spatial_ref_sys VALUES ('SIRGAS 2000 UTM 23S', 31983, 'EPSG', 31983, 'PROJCS[\"SIRGAS 2000 / UTM zone 23S\"]', '');
         CREATE TABLE municipios (fid INTEGER PRIMARY KEY, geom BLOB, nome TEXT);
         CREATE TABLE imoveis (fid INTEGER PRIMARY KEY, shape BLOB, codigo TEXT);
         INSERT INTO gpkg_contents (table_name, data_type, identifier, srs_id) VALUES ('municipios', 'features', 'Municípios', 4674);
         INSERT INTO gpkg_contents (table_name, data_type, identifier, srs_id) VALUES ('imoveis', 'features', 'Imóveis SIGEF', 31983);
         INSERT INTO gpkg_geometry_columns VALUES ('municipios', 'geom', 'POINT', 4674, 0, 0);
         INSERT INTO gpkg_geometry_columns VALUES ('imoveis', 'shape', 'POLYGON', 31983, 0, 0);",
    )
    .unwrap();

    let pt_gpb = encode_gpkg_geometry(&Geometry::Point(Point::new(-46.6333, -23.5505)));
    conn.execute(
        "INSERT INTO municipios (geom, nome) VALUES (?1, ?2)",
        params![pt_gpb, "São Paulo"],
    )
    .unwrap();

    let poly_utm = Geometry::Polygon(Polygon::new(
        LineString::from(vec![
            coord! { x: 333_000.0, y: 7_394_000.0 },
            coord! { x: 333_200.0, y: 7_394_000.0 },
            coord! { x: 333_200.0, y: 7_394_200.0 },
            coord! { x: 333_000.0, y: 7_394_000.0 },
        ]),
        vec![],
    ));
    let poly_gpb = encode_gpkg_geometry(&poly_utm);
    conn.execute(
        "INSERT INTO imoveis (shape, codigo) VALUES (?1, ?2)",
        params![poly_gpb, "SIGEF-001"],
    )
    .unwrap();
    drop(conn);

    let insp = inspect_gpkg(&gpkg_path).expect("inspecionar gpkg");
    assert_eq!(insp.tables.len(), 2);
    assert_eq!(insp.tables[0].table_name, "imoveis");
    assert_eq!(insp.tables[1].table_name, "municipios");

    let res = import_gpkg(
        &gpkg_path,
        &GpkgOptions {
            selected_tables: vec!["imoveis".to_owned(), "municipios".to_owned()],
            crs_overrides: HashMap::new(),
            style_index: 0,
        },
    )
    .expect("importar gpkg");

    assert_eq!(res.layers.len(), 2);
    let imoveis = res
        .layers
        .iter()
        .find(|l| l.name == "Imóveis SIGEF")
        .unwrap();
    let bounds = imoveis.bounds_wgs84().unwrap();
    assert!((bounds[0] - (-46.636)).abs() < 0.02);
    assert!((bounds[1] - (-23.556)).abs() < 0.02);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn importa_csv_latlon_virgula_decimal_e_csv_wkt_reprojetado() {
    let dir = std::env::temp_dir().join("rustmaps_test_csv");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    // 1) CSV brasileiro com ';', vírgula decimal e codificação Windows-1252.
    let csv_latlon = dir.join("pontos_br.csv");
    let text_latlon = "nome;latitude;longitude;altitude\nSão Paulo;-23,5505;-46,6333;760\nBrasília;-15,7942;-47,8825;1172\nlinha;invalida;abc;0\n";
    let (encoded, _, _) = encoding_rs::WINDOWS_1252.encode(text_latlon);
    fs::write(&csv_latlon, &*encoded).unwrap();

    let insp = inspect_csv(&csv_latlon, None, None).expect("inspecionar csv latlon");
    assert_eq!(insp.delimiter, b';');
    assert_eq!(
        insp.suggested_mode,
        Some(CsvGeometryMode::LatLon {
            lon_col: 2,
            lat_col: 1,
            decimal_comma: true,
        })
    );
    let res = import_csv(
        &csv_latlon,
        &CsvOptions {
            encoding: insp.encoding,
            delimiter: insp.delimiter,
            has_headers: true,
            geometry_mode: insp.suggested_mode.unwrap(),
            crs: CrsSpec::Epsg(4674),
            layer_name: None,
            style_index: 0,
        },
    )
    .expect("importar csv latlon");
    assert_eq!(res.layers[0].features.len(), 2);
    assert_eq!(res.stats.skipped_count, 1);
    assert_eq!(res.layers[0].features[0].name, "São Paulo");

    // 2) CSV com coluna WKT em SIRGAS 2000 / UTM 23S.
    let csv_wkt = dir.join("talhoes_wkt.csv");
    fs::write(
        &csv_wkt,
        "id,nome,wkt\n1,Talhão A,\"POLYGON((333000 7394000, 333100 7394000, 333100 7394100, 333000 7394000))\"\n",
    )
    .unwrap();
    let insp_wkt = inspect_csv(&csv_wkt, None, None).expect("inspecionar csv wkt");
    assert_eq!(
        insp_wkt.suggested_mode,
        Some(CsvGeometryMode::Wkt { wkt_col: 2 })
    );
    let res_wkt = import_csv(
        &csv_wkt,
        &CsvOptions {
            encoding: TextEncoding::Utf8,
            delimiter: b',',
            has_headers: true,
            geometry_mode: CsvGeometryMode::Wkt { wkt_col: 2 },
            crs: CrsSpec::Epsg(31983),
            layer_name: None,
            style_index: 1,
        },
    )
    .expect("importar csv wkt");
    assert_eq!(res_wkt.layers[0].features.len(), 1);
    let bounds = res_wkt.layers[0].bounds_wgs84().unwrap();
    assert!((bounds[0] - (-46.636)).abs() < 0.02);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn importa_shapefile_10mil_poligonos_sirgas_2000_utm() {
    let dir = std::env::temp_dir().join("rustmaps_test_shp_10k");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let shp_path = dir.join("grid_10k.shp");

    write_test_polygon_shapefile(&shp_path, 10_000, true, true);
    let res = import_shapefile(
        &shp_path,
        &ShapefileOptions {
            crs: CrsSpec::Epsg(31983),
            encoding: TextEncoding::Windows1252,
            layer_name: None,
            style_index: 0,
        },
    )
    .expect("importar 10k");
    assert_eq!(res.layers[0].features.len(), 10_000);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "Benchmark de escala (100 mil polígonos) executado em --release"]
fn benchmark_shapefile_100mil_poligonos_abaixo_de_3s() {
    let dir = std::env::temp_dir().join("rustmaps_bench_shp_100k");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let shp_path = dir.join("grid_100k.shp");

    write_test_polygon_shapefile(&shp_path, 100_000, true, true);

    let start = Instant::now();
    let res = import_shapefile(
        &shp_path,
        &ShapefileOptions {
            crs: CrsSpec::Epsg(31983),
            encoding: TextEncoding::Windows1252,
            layer_name: None,
            style_index: 0,
        },
    )
    .expect("importar 100k");
    let elapsed_ms = start.elapsed().as_millis();
    println!("BENCH_100K_SHP_MS={elapsed_ms}");

    assert_eq!(res.layers[0].features.len(), 100_000);
    assert!(
        elapsed_ms < 3000,
        "Importação de 100 mil polígonos demorou {elapsed_ms} ms (> 3000 ms)"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn detecta_e_rejeita_zip_sem_shapefile() {
    let dir = std::env::temp_dir().join("rustmaps_test_zip_empty");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let zip_path = dir.join("vazio.zip");

    // Cria um ZIP vazio (sem nenhum .shp).
    let file = File::create(&zip_path).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default();
    zip.start_file("leia-me.txt", options).unwrap();
    zip.write_all(b"sem shapefile aqui").unwrap();
    zip.finish().unwrap();

    // detect_format reconhece a extensão .zip.
    assert_eq!(
        rm_io::detect_format(&zip_path),
        Some(rm_io::ImportFormat::ZipShapefile)
    );

    // inspect_shapefile_zip deve rejeitar um zip sem .shp.
    let err = rm_io::inspect_shapefile_zip(&zip_path).unwrap_err();
    assert!(
        err.to_string().contains("Nenhum arquivo .shp encontrado"),
        "erro inesperado: {err}"
    );

    let _ = fs::remove_dir_all(&dir);
}

fn make_progress_tracker() -> (ImportProgress, Arc<Mutex<Vec<f32>>>, Arc<AtomicUsize>) {
    let history = Arc::new(Mutex::new(Vec::new()));
    let calls = Arc::new(AtomicUsize::new(0));
    let history_clone = Arc::clone(&history);
    let calls_clone = Arc::clone(&calls);

    let progress = ImportProgress::default();
    let progress_ref = progress.clone();
    // Usa o notificador via `with_notifier` com referência interna ao clone?
    // Como `with_notifier` recebe uma closure `'static`, capturamos o próprio `Arc<Mutex<_>>`
    // e validamos o valor via `fraction()` do clone após o retorno ou via outro clone.
    drop(progress_ref);

    let slot: Arc<Mutex<Option<ImportProgress>>> = Arc::new(Mutex::new(None));
    let slot_cb = Arc::clone(&slot);
    let tracked = ImportProgress::with_notifier(move || {
        calls_clone.fetch_add(1, Ordering::Relaxed);
        if let Some(p) = slot_cb.lock().unwrap().as_ref() {
            history_clone.lock().unwrap().push(p.fraction());
        }
    });
    *slot.lock().unwrap() = Some(tracked.clone());
    let _ = progress;
    (tracked, history, calls)
}

fn assert_monotonic_and_finished(progress: &ImportProgress, history: &[f32], calls: usize) {
    assert!((progress.fraction() - 1.0).abs() < 1e-6);
    assert!(
        calls >= 2,
        "esperava ao menos 2 notificações (intermediária + final), obteve {calls}"
    );
    assert!(!history.is_empty(), "histórico de notificações vazio");
    for win in history.windows(2) {
        assert!(
            win[0] <= win[1] + 1e-6,
            "progresso não monotônico: {} -> {}",
            win[0],
            win[1]
        );
    }
    let last = *history.last().unwrap();
    assert!(
        (last - 1.0).abs() < 1e-6,
        "última notificação deveria ser 1.0, foi {last}"
    );
}

#[test]
fn import_progress_monotonico_throttle_e_finish() {
    let empty = ImportProgress::new();
    assert!((empty.fraction() - 0.0).abs() < 1e-6);
    empty.set_step(0, 0);
    assert!((empty.fraction() - 0.0).abs() < 1e-6);

    let (progress, history, calls) = make_progress_tracker();
    let cloned = progress.clone();

    // Ignora NaN e limita 0.0..=1.0
    progress.set_fraction(f32::NAN);
    assert!((progress.fraction() - 0.0).abs() < 1e-6);
    assert_eq!(calls.load(Ordering::Relaxed), 0);

    progress.set_fraction(-0.5);
    assert!((progress.fraction() - 0.0).abs() < 1e-6);
    assert_eq!(calls.load(Ordering::Relaxed), 0);

    // Avanços menores que 0.5% (50 unidades) não disparam notificador
    progress.set_fraction(0.001);
    progress.set_fraction(0.004);
    assert!((cloned.fraction() - 0.004).abs() < 1e-5);
    assert_eq!(calls.load(Ordering::Relaxed), 0);

    // Atingir >= 0.5% dispara notificador uma vez
    progress.set_fraction(0.005);
    assert_eq!(calls.load(Ordering::Relaxed), 1);

    // Regressão é ignorada
    progress.set_fraction(0.002);
    assert!((progress.fraction() - 0.005).abs() < 1e-5);
    assert_eq!(calls.load(Ordering::Relaxed), 1);

    // set_step e clamp > 1.0
    progress.set_step(1, 2);
    assert!((progress.fraction() - 0.5).abs() < 1e-5);
    assert_eq!(calls.load(Ordering::Relaxed), 2);

    progress.finish();
    assert!((progress.fraction() - 1.0).abs() < 1e-6);
    assert_eq!(calls.load(Ordering::Relaxed), 3);

    // Segunda chamada de finish não duplica notificação
    progress.finish();
    assert_eq!(calls.load(Ordering::Relaxed), 3);

    let hist = history.lock().unwrap().clone();
    assert_monotonic_and_finished(&progress, &hist, calls.load(Ordering::Relaxed));
}

#[test]
fn progresso_shapefile_monotonico_ate_um() {
    let dir = std::env::temp_dir().join("rustmaps_test_progress_shp");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let shp_path = dir.join("lotes_prog.shp");

    write_test_polygon_shapefile(&shp_path, 250, true, true);

    let (progress, history, calls) = make_progress_tracker();
    let res = import_shapefile_with_progress(
        &shp_path,
        &ShapefileOptions {
            crs: CrsSpec::Epsg(31983),
            encoding: TextEncoding::Windows1252,
            layer_name: None,
            style_index: 0,
        },
        Some(&progress),
    )
    .expect("importar shp com progresso");

    assert_eq!(res.layers[0].features.len(), 250);
    let hist = history.lock().unwrap().clone();
    assert_monotonic_and_finished(&progress, &hist, calls.load(Ordering::Relaxed));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn progresso_shapefile_zip_monotonico_ate_um() {
    let dir = std::env::temp_dir().join("rustmaps_test_progress_shp_zip");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let shp_path = dir.join("talhoes.shp");
    write_test_polygon_shapefile(&shp_path, 150, true, true);

    let zip_path = dir.join("pacote_shp.zip");
    let zip_file = File::create(&zip_path).unwrap();
    let mut zip = ZipWriter::new(zip_file);
    let opts = SimpleFileOptions::default();
    for ext in ["shp", "dbf", "shx", "prj", "cpg"] {
        let src = shp_path.with_extension(ext);
        let bytes = fs::read(&src).unwrap();
        zip.start_file(format!("talhoes.{ext}"), opts).unwrap();
        zip.write_all(&bytes).unwrap();
    }
    zip.finish().unwrap();

    let (progress, history, calls) = make_progress_tracker();
    let res = import_shapefile_zip_with_progress(
        &zip_path,
        &ShapefileOptions {
            crs: CrsSpec::Epsg(31983),
            encoding: TextEncoding::Windows1252,
            layer_name: None,
            style_index: 0,
        },
        Some(&progress),
    )
    .expect("importar shp zip com progresso");

    assert_eq!(res.layers.len(), 1);
    assert_eq!(res.layers[0].features.len(), 150);
    let hist = history.lock().unwrap().clone();
    assert_monotonic_and_finished(&progress, &hist, calls.load(Ordering::Relaxed));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn progresso_geopackage_monotonico_ate_um() {
    let dir = std::env::temp_dir().join("rustmaps_test_progress_gpkg");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let gpkg_path = dir.join("progresso.gpkg");

    let conn = Connection::open(&gpkg_path).expect("criar gpkg");
    conn.execute_batch(
        "CREATE TABLE gpkg_spatial_ref_sys (srs_name TEXT NOT NULL, srs_id INTEGER NOT NULL PRIMARY KEY, organization TEXT NOT NULL, organization_coordsys_id INTEGER NOT NULL, definition TEXT NOT NULL, description TEXT);
         CREATE TABLE gpkg_contents (table_name TEXT NOT NULL PRIMARY KEY, data_type TEXT NOT NULL, identifier TEXT, description TEXT DEFAULT '', last_change DATETIME, min_x DOUBLE, min_y DOUBLE, max_x DOUBLE, max_y DOUBLE, srs_id INTEGER);
         CREATE TABLE gpkg_geometry_columns (table_name TEXT NOT NULL, column_name TEXT NOT NULL, geometry_type_name TEXT NOT NULL, srs_id INTEGER NOT NULL, z TINYINT NOT NULL, m TINYINT NOT NULL);
         INSERT INTO gpkg_spatial_ref_sys VALUES ('SIRGAS 2000 UTM 23S', 31983, 'EPSG', 31983, 'PROJCS[\"SIRGAS 2000 / UTM zone 23S\"]', '');
         CREATE TABLE talhoes (fid INTEGER PRIMARY KEY, geom BLOB, nome TEXT);
         INSERT INTO gpkg_contents (table_name, data_type, identifier, srs_id) VALUES ('talhoes', 'features', 'Talhões', 31983);
         INSERT INTO gpkg_geometry_columns VALUES ('talhoes', 'geom', 'POLYGON', 31983, 0, 0);",
    )
    .unwrap();

    let tx = conn.unchecked_transaction().unwrap();
    {
        let mut stmt = tx
            .prepare("INSERT INTO talhoes (geom, nome) VALUES (?1, ?2)")
            .unwrap();
        for i in 0..200 {
            let x0 = 333_000.0 + f64::from(i) * 10.0;
            let poly = Geometry::Polygon(Polygon::new(
                LineString::from(vec![
                    coord! { x: x0, y: 7_394_000.0 },
                    coord! { x: x0 + 5.0, y: 7_394_000.0 },
                    coord! { x: x0 + 5.0, y: 7_394_005.0 },
                    coord! { x: x0, y: 7_394_000.0 },
                ]),
                vec![],
            ));
            let gpb = encode_gpkg_geometry(&poly);
            stmt.execute(params![gpb, format!("Talhão {i}")]).unwrap();
        }
    }
    tx.commit().unwrap();
    drop(conn);

    let (progress, history, calls) = make_progress_tracker();
    let res = import_gpkg_with_progress(
        &gpkg_path,
        &GpkgOptions {
            selected_tables: vec!["talhoes".to_owned()],
            crs_overrides: HashMap::new(),
            style_index: 0,
        },
        Some(&progress),
    )
    .expect("importar gpkg com progresso");

    assert_eq!(res.layers[0].features.len(), 200);
    let hist = history.lock().unwrap().clone();
    assert_monotonic_and_finished(&progress, &hist, calls.load(Ordering::Relaxed));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn progresso_csv_monotonico_ate_um() {
    use std::fmt::Write as _;

    let dir = std::env::temp_dir().join("rustmaps_test_progress_csv");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let csv_path = dir.join("pontos_prog.csv");

    let mut content = String::from("nome;latitude;longitude\n");
    for i in 0..300 {
        let lat = -23.5 - f64::from(i) * 0.001;
        let lon = -46.6 - f64::from(i) * 0.001;
        writeln!(content, "Ponto {i};{lat:.6};{lon:.6}").unwrap();
    }
    fs::write(&csv_path, content).unwrap();

    let (progress, history, calls) = make_progress_tracker();
    let res = import_csv_with_progress(
        &csv_path,
        &CsvOptions {
            encoding: TextEncoding::Utf8,
            delimiter: b';',
            has_headers: true,
            geometry_mode: CsvGeometryMode::LatLon {
                lon_col: 2,
                lat_col: 1,
                decimal_comma: false,
            },
            crs: CrsSpec::Epsg(4674),
            layer_name: None,
            style_index: 0,
        },
        Some(&progress),
    )
    .expect("importar csv com progresso");

    assert_eq!(res.layers[0].features.len(), 300);
    let hist = history.lock().unwrap().clone();
    assert_monotonic_and_finished(&progress, &hist, calls.load(Ordering::Relaxed));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn progresso_kml_e_kmz_monotonico_ate_um() {
    use std::fmt::Write as _;

    let dir = std::env::temp_dir().join("rustmaps_test_progress_kml");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    let mut kml = String::from(
        r#"<?xml version="1.0" encoding="UTF-8"?><kml xmlns="http://www.opengis.net/kml/2.2"><Document><name>Prog</name>"#,
    );
    for i in 0..250 {
        let lon = -47.9 + f64::from(i) * 0.001;
        let lat = -15.8 - f64::from(i) * 0.001;
        write!(
            kml,
            "<Placemark><name>P{i}</name><Point><coordinates>{lon:.5},{lat:.5},0</coordinates></Point></Placemark>"
        )
        .unwrap();
    }
    kml.push_str("</Document></kml>");

    let kml_path = dir.join("pontos.kml");
    fs::write(&kml_path, &kml).unwrap();

    {
        let (progress, history, calls) = make_progress_tracker();
        let res = import_kml_or_kmz_with_progress(
            &kml_path,
            &KmlOptions {
                style_index: 0,
                layer_name: None,
            },
            Some(&progress),
        )
        .expect("importar kml com progresso");
        assert_eq!(res.layers[0].features.len(), 250);
        let hist = history.lock().unwrap().clone();
        assert_monotonic_and_finished(&progress, &hist, calls.load(Ordering::Relaxed));
    }

    let kmz_path = dir.join("pontos.kmz");
    let file = File::create(&kmz_path).unwrap();
    let mut zip = ZipWriter::new(file);
    zip.start_file("doc.kml", SimpleFileOptions::default())
        .unwrap();
    zip.write_all(kml.as_bytes()).unwrap();
    zip.finish().unwrap();

    {
        let (progress, history, calls) = make_progress_tracker();
        let res = import_kml_or_kmz_with_progress(
            &kmz_path,
            &KmlOptions {
                style_index: 0,
                layer_name: None,
            },
            Some(&progress),
        )
        .expect("importar kmz com progresso");
        assert_eq!(res.layers[0].features.len(), 250);
        let hist = history.lock().unwrap().clone();
        assert_monotonic_and_finished(&progress, &hist, calls.load(Ordering::Relaxed));
    }

    let _ = fs::remove_dir_all(&dir);
}
