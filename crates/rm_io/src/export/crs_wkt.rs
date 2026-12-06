//! Geração de definições `WKT1` (`ESRI`/`OGC`) a partir de `CrsSpec` para `.prj` e `GPKG`.

use rm_crs::CrsSpec;
use std::collections::HashMap;

const WGS84_GEOGCS: &str = r#"GEOGCS["WGS 84",DATUM["WGS_1984",SPHEROID["WGS 84",6378137,298.257223563]],PRIMEM["Greenwich",0],UNIT["degree",0.0174532925199433],AUTHORITY["EPSG","4326"]]"#;
const SIRGAS_GEOGCS_BODY: &str = r#"GEOGCS["SIRGAS 2000",DATUM["Sistema_de_Referencia_Geocentrico_para_las_AmericaS_2000",SPHEROID["GRS 1980",6378137,298.257222101]],PRIMEM["Greenwich",0],UNIT["degree",0.0174532925199433]"#;
const SAD69_GEOGCS_BODY: &str = r#"GEOGCS["SAD69",DATUM["South_American_Datum_1969",SPHEROID["GRS 1967 Modified",6378160,2500]],PRIMEM["Greenwich",0],UNIT["degree",0.0174532925199433]"#;
const WGS84_GEOGCS_BODY: &str = r#"GEOGCS["WGS 84",DATUM["WGS_1984",SPHEROID["WGS 84",6378137,298.257223563]],PRIMEM["Greenwich",0],UNIT["degree",0.0174532925199433]"#;

/// Gera uma string `WKT1` válida para uso em arquivos `.prj` e tabela `gpkg_spatial_ref_sys`.
#[must_use]
pub fn crs_to_wkt1(crs: &CrsSpec) -> String {
    match crs {
        CrsSpec::Epsg(code) => epsg_to_wkt1(*code),
        CrsSpec::Proj4(def) => proj4_to_wkt1(def, None),
    }
}

fn epsg_to_wkt1(code: u16) -> String {
    match code {
        4326 => WGS84_GEOGCS.to_owned(),
        4674 => format!("{SIRGAS_GEOGCS_BODY},AUTHORITY[\"EPSG\",\"4674\"]]"),
        4618 => format!("{SAD69_GEOGCS_BODY},AUTHORITY[\"EPSG\",\"4618\"]]"),
        3857 => concat!(
            r#"PROJCS["WGS 84 / Pseudo-Mercator","#,
            r#"GEOGCS["WGS 84",DATUM["WGS_1984",SPHEROID["WGS 84",6378137,298.257223563]],PRIMEM["Greenwich",0],UNIT["degree",0.0174532925199433]],"#,
            r#"PROJECTION["Mercator_1SP"],"#,
            r#"PARAMETER["central_meridian",0],"#,
            r#"PARAMETER["scale_factor",1],"#,
            r#"PARAMETER["false_easting",0],"#,
            r#"PARAMETER["false_northing",0],"#,
            r#"UNIT["metre",1],"#,
            r#"AUTHORITY["EPSG","3857"]]"#,
        )
        .to_owned(),
        31978..=31985 => utm_wkt1(
            &format!("SIRGAS 2000 / UTM zone {}S", code - 31960),
            SIRGAS_GEOGCS_BODY,
            code - 31960,
            true,
            code,
        ),
        31965..=31976 => utm_wkt1(
            &format!("SIRGAS 2000 / UTM zone {}N", code - 31954),
            SIRGAS_GEOGCS_BODY,
            code - 31954,
            false,
            code,
        ),
        29188..=29195 => utm_wkt1(
            &format!("SAD69 / UTM zone {}S", code - 29170),
            SAD69_GEOGCS_BODY,
            code - 29170,
            true,
            code,
        ),
        29168..=29172 => utm_wkt1(
            &format!("SAD69 / UTM zone {}N", code - 29150),
            SAD69_GEOGCS_BODY,
            code - 29150,
            false,
            code,
        ),
        32701..=32760 => utm_wkt1(
            &format!("WGS 84 / UTM zone {}S", code - 32700),
            WGS84_GEOGCS_BODY,
            code - 32700,
            true,
            code,
        ),
        32601..=32660 => utm_wkt1(
            &format!("WGS 84 / UTM zone {}N", code - 32600),
            WGS84_GEOGCS_BODY,
            code - 32600,
            false,
            code,
        ),
        _ => {
            if let Ok(proj4) = CrsSpec::Epsg(code).to_proj4() {
                proj4_to_wkt1(&proj4, Some(code))
            } else {
                format!(
                    r#"LOCAL_CS["EPSG:{code}",UNIT["metre",1],AUTHORITY["EPSG","{code}"]]"#
                )
            }
        }
    }
}

fn utm_wkt1(name: &str, geogcs_body: &str, zone: u16, south: bool, epsg: u16) -> String {
    let central_meridian = -183.0 + 6.0 * f64::from(zone);
    let false_northing = if south { "10000000" } else { "0" };
    format!(
        r#"PROJCS["{name}",{geogcs_body}],PROJECTION["Transverse_Mercator"],PARAMETER["latitude_of_origin",0],PARAMETER["central_meridian",{central_meridian}],PARAMETER["scale_factor",0.9996],PARAMETER["false_easting",500000],PARAMETER["false_northing",{false_northing}],UNIT["metre",1],AUTHORITY["EPSG","{epsg}"]]"#
    )
}

fn proj4_to_wkt1(def: &str, epsg: Option<u16>) -> String {
    let mut params = HashMap::new();
    for tok in def.split_whitespace() {
        if let Some(rest) = tok.strip_prefix('+') {
            if let Some((k, v)) = rest.split_once('=') {
                params.insert(k.to_ascii_lowercase(), v.to_owned());
            } else {
                params.insert(rest.to_ascii_lowercase(), String::new());
            }
        }
    }

    let auth = epsg.map_or_else(String::new, |c| format!(r#",AUTHORITY["EPSG","{c}"]"#));
    let proj = params.get("proj").map_or("", String::as_str);

    if proj == "longlat" || proj == "latlong" {
        return format!("{WGS84_GEOGCS_BODY}{auth}]");
    }

    if proj == "utm" {
        let zone = params
            .get("zone")
            .and_then(|z| z.parse::<u16>().ok())
            .unwrap_or(23);
        let south = params.contains_key("south");
        let central_meridian = -183.0 + 6.0 * f64::from(zone);
        let false_northing = if south { "10000000" } else { "0" };
        let hemi = if south { 'S' } else { 'N' };
        return format!(
            r#"PROJCS["UTM zone {zone}{hemi}",{WGS84_GEOGCS_BODY}],PROJECTION["Transverse_Mercator"],PARAMETER["latitude_of_origin",0],PARAMETER["central_meridian",{central_meridian}],PARAMETER["scale_factor",0.9996],PARAMETER["false_easting",500000],PARAMETER["false_northing",{false_northing}],UNIT["metre",1]{auth}]"#
        );
    }

    let proj_wkt = match proj {
        "merc" => "Mercator_1SP",
        "aea" => "Albers_Conic_Equal_Area",
        "lcc" => "Lambert_Conformal_Conic_2SP",
        "poly" => "Polyconic",
        _ => "Transverse_Mercator",
    };
    let lat0 = params.get("lat_0").map_or("0", String::as_str);
    let lon0 = params.get("lon_0").map_or("0", String::as_str);
    let k0 = params
        .get("k_0")
        .or_else(|| params.get("k"))
        .map_or("1", String::as_str);
    let x0 = params.get("x_0").map_or("0", String::as_str);
    let y0 = params.get("y_0").map_or("0", String::as_str);

    format!(
        r#"PROJCS["Custom",{WGS84_GEOGCS_BODY}],PROJECTION["{proj_wkt}"],PARAMETER["latitude_of_origin",{lat0}],PARAMETER["central_meridian",{lon0}],PARAMETER["scale_factor",{k0}],PARAMETER["false_easting",{x0}],PARAMETER["false_northing",{y0}],UNIT["metre",1]{auth}]"#
    )
}
