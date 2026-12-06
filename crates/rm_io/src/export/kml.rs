//! Exportação vetorial para `KML` e `KMZ` preservando pastas, estilos, `ExtendedData`,
//! ícones embutidos e `GroundOverlay`.

use super::{
    ExportError, ExportReport, ExportTarget, TargetNode, build_target_tree, collect_layers,
    ensure_parent_dir,
};
use geo_types::{Coord, Geometry, LineString, Polygon};
use rm_core::{AttrValue, ColorRgba, Feature, GroundOverlay, LayerStyle, VectorLayer};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::Write as _;
use std::path::Path;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct StyleKey {
    stroke: [u8; 4],
    stroke_width_bits: u32,
    fill: [u8; 4],
    point: [u8; 4],
    point_radius_bits: u32,
    icon_href: Option<String>,
}

struct StyleEntry {
    id: String,
    style: LayerStyle,
    icon_href: Option<String>,
}

struct StyleRegistry {
    map: HashMap<StyleKey, usize>,
    entries: Vec<StyleEntry>,
}

impl StyleRegistry {
    fn new() -> Self {
        Self {
            map: HashMap::new(),
            entries: Vec::new(),
        }
    }

    fn register(&mut self, style: LayerStyle, icon_href: Option<&str>) -> &str {
        let norm_href = icon_href.map(normalize_zip_path).filter(|s| !s.is_empty());
        let key = StyleKey {
            stroke: style.stroke_color.0,
            stroke_width_bits: style.stroke_width_px.to_bits(),
            fill: style.fill_color.0,
            point: style.point_color.0,
            point_radius_bits: style.point_radius_px.to_bits(),
            icon_href: norm_href.clone(),
        };
        let idx = if let Some(&existing) = self.map.get(&key) {
            existing
        } else {
            let next_idx = self.entries.len();
            let id = format!("style_{next_idx}");
            self.map.insert(key, next_idx);
            self.entries.push(StyleEntry {
                id,
                style,
                icon_href: norm_href,
            });
            next_idx
        };
        &self.entries[idx].id
    }
}

/// Exporta o alvo selecionado para `.kml` ou `.kmz` (`kmz = true`).
pub fn export_kml_or_kmz(
    target: ExportTarget<'_>,
    path: &Path,
    kmz: bool,
) -> Result<ExportReport, ExportError> {
    let layers = collect_layers(target)?;
    let total_items: usize = layers
        .iter()
        .map(|l| l.features.len() + l.ground_overlays.len())
        .sum();
    if total_items == 0 {
        return Err(ExportError::EmptyTarget);
    }

    let tree = build_target_tree(target)?;
    let mut registry = StyleRegistry::new();
    for layer in &layers {
        for feat in &layer.features {
            if !is_synthetic_overlay_feature(feat, layer) {
                let st = layer.resolve_feature_style(feat);
                let _ = registry.register(st, feat.icon_href.as_deref());
            }
        }
    }

    let mut xml = String::with_capacity(4096);
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    xml.push_str("<kml xmlns=\"http://www.opengis.net/kml/2.2\">\n");
    xml.push_str("<Document>\n");
    write_tag(&mut xml, 2, "name", &tree.root_name);
    if tree.single_layer
        && let Some(TargetNode::Layer(layer)) = tree.children.first()
    {
        write_tag(
            &mut xml,
            2,
            "visibility",
            if layer.visible { "1" } else { "0" },
        );
    }

    for entry in &registry.entries {
        write_style_block(&mut xml, entry);
    }

    let mut exported_features = 0usize;
    if tree.single_layer
        && let Some(TargetNode::Layer(layer)) = tree.children.first()
    {
        exported_features += write_layer_items(&mut xml, 2, layer, &mut registry);
    } else {
        for node in &tree.children {
            exported_features += write_target_node(&mut xml, 2, node, &mut registry);
        }
    }

    xml.push_str("</Document>\n");
    xml.push_str("</kml>\n");

    ensure_parent_dir(path)?;
    let mut warnings = Vec::new();
    if kmz {
        write_kmz_archive(path, &xml, &layers, &mut warnings)?;
    } else {
        let has_binary_assets = layers.iter().any(|l| {
            !l.embedded_icons.is_empty()
                || l.ground_overlays.iter().any(|o| o.image_bytes.is_some())
        });
        if has_binary_assets {
            warnings.push(
                "Ícones ou imagens de sobreposição embutidos não são empacotados em .kml simples; use .kmz para incluí-los."
                    .to_owned(),
            );
        }
        fs::write(path, xml.as_bytes())?;
    }

    Ok(ExportReport {
        files_written: vec![path.to_path_buf()],
        feature_count: exported_features,
        layer_count: layers.len(),
        warnings,
    })
}

fn write_kmz_archive(
    path: &Path,
    kml_xml: &str,
    layers: &[&VectorLayer],
    warnings: &mut Vec<String>,
) -> Result<(), ExportError> {
    let file = File::create(path)?;
    let mut zip = ZipWriter::new(file);
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);

    zip.start_file("doc.kml", opts)?;
    zip.write_all(kml_xml.as_bytes())?;

    let mut assets: BTreeMap<String, &[u8]> = BTreeMap::new();
    for layer in layers {
        for (raw_key, bytes) in &layer.embedded_icons {
            let key = normalize_zip_path(raw_key);
            if !key.is_empty() && !key.eq_ignore_ascii_case("doc.kml") {
                if let Some(existing) = assets.get(&key)
                    && *existing != bytes.as_slice()
                {
                    warnings.push(format!(
                        "Ativo duplicado '{key}' no KMZ; mantendo a primeira ocorrência."
                    ));
                    continue;
                }
                assets.insert(key, bytes.as_slice());
            }
        }
        for ov in &layer.ground_overlays {
            if let Some(bytes) = &ov.image_bytes {
                let key = normalize_zip_path(&ov.href);
                if !key.is_empty() && !key.eq_ignore_ascii_case("doc.kml") {
                    assets.entry(key).or_insert(bytes.as_slice());
                }
            }
        }
    }

    for (key, bytes) in assets {
        zip.start_file(&key, opts)?;
        zip.write_all(bytes)?;
    }

    zip.finish()?;
    Ok(())
}

fn write_target_node(
    xml: &mut String,
    indent: usize,
    node: &TargetNode<'_>,
    registry: &mut StyleRegistry,
) -> usize {
    match node {
        TargetNode::Folder {
            name,
            visible,
            children,
        } => {
            push_indent(xml, indent);
            xml.push_str("<Folder>\n");
            write_tag(xml, indent + 2, "name", name);
            write_tag(
                xml,
                indent + 2,
                "visibility",
                if *visible { "1" } else { "0" },
            );
            let mut count = 0usize;
            for child in children {
                count += write_target_node(xml, indent + 2, child, registry);
            }
            push_indent(xml, indent);
            xml.push_str("</Folder>\n");
            count
        }
        TargetNode::Layer(layer) => {
            push_indent(xml, indent);
            xml.push_str("<Folder>\n");
            write_tag(xml, indent + 2, "name", &layer.name);
            write_tag(
                xml,
                indent + 2,
                "visibility",
                if layer.visible { "1" } else { "0" },
            );
            let count = write_layer_items(xml, indent + 2, layer, registry);
            push_indent(xml, indent);
            xml.push_str("</Folder>\n");
            count
        }
    }
}

fn write_layer_items(
    xml: &mut String,
    indent: usize,
    layer: &VectorLayer,
    registry: &mut StyleRegistry,
) -> usize {
    let mut count = 0usize;
    for feat in &layer.features {
        if is_synthetic_overlay_feature(feat, layer) {
            continue;
        }
        let style = layer.resolve_feature_style(feat);
        let style_id = registry
            .register(style, feat.icon_href.as_deref())
            .to_owned();
        write_placemark(xml, indent, feat, &style_id);
        count += 1;
    }
    for overlay in &layer.ground_overlays {
        write_ground_overlay(xml, indent, overlay);
        count += 1;
    }
    count
}

fn is_synthetic_overlay_feature(feat: &Feature, layer: &VectorLayer) -> bool {
    if layer.ground_overlays.is_empty() {
        return false;
    }
    let is_overlay_kind = feat
        .attributes
        .get("tipo")
        .is_some_and(|v| matches!(v, AttrValue::Text(s) if s == "GroundOverlay"));
    if !is_overlay_kind {
        return false;
    }
    let href_attr = feat.attributes.get("href").and_then(|v| match v {
        AttrValue::Text(s) => Some(s.as_str()),
        _ => None,
    });
    layer
        .ground_overlays
        .iter()
        .any(|ov| ov.name == feat.name && href_attr == Some(ov.href.as_str()))
}

fn write_style_block(xml: &mut String, entry: &StyleEntry) {
    let _ = writeln!(xml, "  <Style id=\"{}\">", escape_xml(&entry.id));
    let st = &entry.style;
    let _ = writeln!(
        xml,
        "    <LineStyle><color>{}</color><width>{}</width></LineStyle>",
        color_to_kml_aabbggrr(st.stroke_color),
        st.stroke_width_px
    );
    let fill_flag = i32::from(st.fill_color.0[3] > 0);
    let outline_flag = i32::from(st.stroke_color.0[3] > 0);
    let _ = writeln!(
        xml,
        "    <PolyStyle><color>{}</color><fill>{fill_flag}</fill><outline>{outline_flag}</outline></PolyStyle>",
        color_to_kml_aabbggrr(st.fill_color)
    );
    let icon_scale = (st.point_radius_px / 6.0).max(0.2);
    xml.push_str("    <IconStyle>");
    let _ = write!(
        xml,
        "<color>{}</color><scale>{icon_scale:.3}</scale>",
        color_to_kml_aabbggrr(st.point_color)
    );
    if let Some(href) = &entry.icon_href {
        let _ = write!(xml, "<Icon><href>{}</href></Icon>", escape_xml(href));
    }
    xml.push_str("</IconStyle>\n");
    xml.push_str("  </Style>\n");
}

fn write_placemark(xml: &mut String, indent: usize, feat: &Feature, style_id: &str) {
    push_indent(xml, indent);
    xml.push_str("<Placemark>\n");
    write_tag(xml, indent + 2, "name", &feat.name);
    if !feat.description.is_empty() {
        write_tag(xml, indent + 2, "description", &feat.description);
    }
    write_tag(xml, indent + 2, "styleUrl", &format!("#{style_id}"));
    if !feat.attributes.is_empty() {
        push_indent(xml, indent + 2);
        xml.push_str("<ExtendedData>\n");
        for (key, val) in &feat.attributes {
            let val_str = attr_to_kml_string(val);
            push_indent(xml, indent + 4);
            let _ = writeln!(
                xml,
                "<Data name=\"{}\"><value>{}</value></Data>",
                escape_xml(key),
                escape_xml(&val_str)
            );
        }
        push_indent(xml, indent + 2);
        xml.push_str("</ExtendedData>\n");
    }
    write_kml_geometry(xml, indent + 2, &feat.geometry);
    push_indent(xml, indent);
    xml.push_str("</Placemark>\n");
}

fn write_ground_overlay(xml: &mut String, indent: usize, ov: &GroundOverlay) {
    push_indent(xml, indent);
    xml.push_str("<GroundOverlay>\n");
    write_tag(xml, indent + 2, "name", &ov.name);
    if !ov.description.is_empty() {
        write_tag(xml, indent + 2, "description", &ov.description);
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let alpha = (ov.opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    write_tag(xml, indent + 2, "color", &format!("{alpha:02x}ffffff"));
    push_indent(xml, indent + 2);
    let _ = writeln!(
        xml,
        "<Icon><href>{}</href></Icon>",
        escape_xml(&normalize_zip_path(&ov.href))
    );
    push_indent(xml, indent + 2);
    let _ = writeln!(
        xml,
        "<LatLonBox><north>{}</north><south>{}</south><east>{}</east><west>{}</west><rotation>{}</rotation></LatLonBox>",
        ov.north, ov.south, ov.east, ov.west, ov.rotation_deg
    );
    push_indent(xml, indent);
    xml.push_str("</GroundOverlay>\n");
}

fn write_kml_geometry(xml: &mut String, indent: usize, geom: &Geometry<f64>) {
    match geom {
        Geometry::Point(pt) => {
            push_indent(xml, indent);
            let _ = writeln!(
                xml,
                "<Point><coordinates>{},{},0</coordinates></Point>",
                pt.x(),
                pt.y()
            );
        }
        Geometry::Line(line) => {
            push_indent(xml, indent);
            let _ = writeln!(
                xml,
                "<LineString><coordinates>{},{},0 {},{},0</coordinates></LineString>",
                line.start.x, line.start.y, line.end.x, line.end.y
            );
        }
        Geometry::LineString(ls) => {
            push_indent(xml, indent);
            xml.push_str("<LineString><coordinates>");
            push_coord_list(xml, &ls.0);
            xml.push_str("</coordinates></LineString>\n");
        }
        Geometry::Polygon(poly) => write_kml_polygon(xml, indent, poly),
        Geometry::Rect(rect) => write_kml_polygon(xml, indent, &rect.to_polygon()),
        Geometry::Triangle(tri) => write_kml_polygon(xml, indent, &tri.to_polygon()),
        Geometry::MultiPoint(mp) => {
            push_indent(xml, indent);
            xml.push_str("<MultiGeometry>\n");
            for pt in &mp.0 {
                push_indent(xml, indent + 2);
                let _ = writeln!(
                    xml,
                    "<Point><coordinates>{},{},0</coordinates></Point>",
                    pt.x(),
                    pt.y()
                );
            }
            push_indent(xml, indent);
            xml.push_str("</MultiGeometry>\n");
        }
        Geometry::MultiLineString(mls) => {
            push_indent(xml, indent);
            xml.push_str("<MultiGeometry>\n");
            for ls in &mls.0 {
                push_indent(xml, indent + 2);
                xml.push_str("<LineString><coordinates>");
                push_coord_list(xml, &ls.0);
                xml.push_str("</coordinates></LineString>\n");
            }
            push_indent(xml, indent);
            xml.push_str("</MultiGeometry>\n");
        }
        Geometry::MultiPolygon(mp) => {
            push_indent(xml, indent);
            xml.push_str("<MultiGeometry>\n");
            for poly in &mp.0 {
                write_kml_polygon(xml, indent + 2, poly);
            }
            push_indent(xml, indent);
            xml.push_str("</MultiGeometry>\n");
        }
        Geometry::GeometryCollection(gc) => {
            push_indent(xml, indent);
            xml.push_str("<MultiGeometry>\n");
            for item in &gc.0 {
                write_kml_geometry(xml, indent + 2, item);
            }
            push_indent(xml, indent);
            xml.push_str("</MultiGeometry>\n");
        }
    }
}

fn write_kml_polygon(xml: &mut String, indent: usize, poly: &Polygon<f64>) {
    push_indent(xml, indent);
    xml.push_str("<Polygon>\n");
    push_indent(xml, indent + 2);
    xml.push_str("<outerBoundaryIs><LinearRing><coordinates>");
    push_closed_ring(xml, poly.exterior());
    xml.push_str("</coordinates></LinearRing></outerBoundaryIs>\n");
    for hole in poly.interiors() {
        push_indent(xml, indent + 2);
        xml.push_str("<innerBoundaryIs><LinearRing><coordinates>");
        push_closed_ring(xml, hole);
        xml.push_str("</coordinates></LinearRing></innerBoundaryIs>\n");
    }
    push_indent(xml, indent);
    xml.push_str("</Polygon>\n");
}

fn push_closed_ring(xml: &mut String, ring: &LineString<f64>) {
    push_coord_list(xml, &ring.0);
    if let (Some(first), Some(last)) = (ring.0.first(), ring.0.last())
        && ((first.x - last.x).abs() > 1e-12 || (first.y - last.y).abs() > 1e-12)
    {
        let _ = write!(xml, " {},{},0", first.x, first.y);
    }
}

fn push_coord_list(xml: &mut String, coords: &[Coord<f64>]) {
    for (idx, c) in coords.iter().enumerate() {
        if idx > 0 {
            xml.push(' ');
        }
        let _ = write!(xml, "{},{},0", c.x, c.y);
    }
}

fn color_to_kml_aabbggrr(c: ColorRgba) -> String {
    format!("{:02x}{:02x}{:02x}{:02x}", c.0[3], c.0[2], c.0[1], c.0[0])
}

fn attr_to_kml_string(val: &AttrValue) -> String {
    match val {
        AttrValue::Null => String::new(),
        AttrValue::Bool(b) => b.to_string(),
        AttrValue::Int(i) => i.to_string(),
        AttrValue::Float(f) => f.to_string(),
        AttrValue::Text(s) => s.clone(),
    }
}

fn normalize_zip_path(raw: &str) -> String {
    raw.trim()
        .replace('\\', "/")
        .trim_start_matches("./")
        .trim_start_matches('/')
        .to_owned()
}

fn write_tag(xml: &mut String, indent: usize, tag: &str, text: &str) {
    push_indent(xml, indent);
    let _ = writeln!(xml, "<{tag}>{}</{tag}>", escape_xml(text));
}

fn push_indent(xml: &mut String, indent: usize) {
    for _ in 0..indent {
        xml.push(' ');
    }
}

fn escape_xml(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}
