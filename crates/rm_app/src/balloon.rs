//! Balão informativo de feições (`KML/KMZ HTML` + atributos `ExtendedData`).

use crate::strings;
use egui::text::LayoutJob;
use egui::{
    CollapsingHeader, FontFamily, FontId, RichText, ScrollArea, Stroke, TextFormat, Window,
};
use rm_core::{AttrValue, Feature, FeatureId, LayerId, VectorLayer, WorkspaceState};
use std::collections::{BTreeMap, HashMap};

const UNTITLED_FEATURE: &str = "Feição sem nome";
const LAYER_PREFIX: &str = "Camada:";
const ATTR_COL_KEY: &str = "Campo";
const ATTR_COL_VAL: &str = "Valor";
const EMPTY_BALLOON_MSG: &str = "Nenhuma descrição ou atributo registrado para esta feição.";
const IMAGE_UNAVAILABLE_PREFIX: &str = "Imagem indisponível offline";

/// Trecho de texto formatado dentro de um bloco HTML de balão KML.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BalloonSpan {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub link: Option<String>,
}

/// Bloco estrutural extraído da descrição HTML de uma feição KML/KMZ.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BalloonBlock {
    Heading {
        level: u8,
        spans: Vec<BalloonSpan>,
    },
    Paragraph(Vec<BalloonSpan>),
    ListItem {
        ordered: bool,
        index: usize,
        spans: Vec<BalloonSpan>,
    },
    Table(Vec<Vec<(bool, Vec<BalloonSpan>)>>),
    Image {
        src: String,
        alt: String,
    },
    Separator,
}

enum CachedImage {
    Loaded(egui::TextureHandle),
    Failed,
}

/// Estado persistente da janela de balão informativo da feição selecionada.
#[derive(Default)]
pub struct BalloonWindowState {
    pub target: Option<(LayerId, FeatureId)>,
    textures: HashMap<(LayerId, String), CachedImage>,
}

impl BalloonWindowState {
    /// Abre o balão informativo para a feição especificada.
    pub fn open(&mut self, layer_id: LayerId, feature_id: FeatureId) {
        self.target = Some((layer_id, feature_id));
    }

    /// Fecha a janela de balão, se estiver aberta.
    #[allow(dead_code)]
    pub fn close(&mut self) {
        self.target = None;
    }

    /// Renderiza a janela flutuante do balão informativo, se houver feição ativa.
    pub fn show(&mut self, ctx: &egui::Context, workspace: &WorkspaceState) {
        let Some((layer_id, feature_id)) = self.target else {
            return;
        };
        let Some(layer) = workspace.layers.get(&layer_id) else {
            self.target = None;
            return;
        };
        let Some(feature) = layer.features.iter().find(|f| f.id == feature_id) else {
            self.target = None;
            return;
        };

        let feat_name = display_feature_name(feature);
        let win_title = format!("{feat_name} — {}", layer.name);
        let mut open = true;

        Window::new(win_title)
            .id(egui::Id::unique(("rm_balloon_win", layer_id, feature_id)))
            .open(&mut open)
            .default_width(420.0)
            .max_width(560.0)
            .default_height(380.0)
            .resizable(true)
            .collapsible(true)
            .show(ctx, |ui| {
                self.draw_window_body(ui, ctx, layer, feature, feat_name);
            });

        if !open {
            self.target = None;
        }
    }

    fn draw_window_body(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        layer: &VectorLayer,
        feature: &Feature,
        feat_name: &str,
    ) {
        ui.heading(feat_name);
        ui.label(
            RichText::new(format!("{LAYER_PREFIX} {}", layer.name))
                .small()
                .color(ui.visuals().weak_text_color()),
        );
        ui.separator();

        ScrollArea::vertical().max_height(480.0).show(ui, |ui| {
            let has_desc = !feature.description.trim().is_empty();
            let has_attrs = !feature.attributes.is_empty();

            if has_desc {
                let blocks = parse_kml_html(&feature.description);
                for (idx, block) in blocks.iter().enumerate() {
                    self.draw_block(ui, ctx, layer, feature.id, idx, block);
                }
            }

            if !has_desc && has_attrs {
                ui.label(
                    RichText::new(strings::BALLOON_NO_DESC)
                        .small()
                        .color(ui.visuals().weak_text_color()),
                );
                ui.add_space(4.0);
            }

            if has_attrs {
                if has_desc {
                    ui.add_space(6.0);
                    ui.separator();
                }
                draw_attributes_section(ui, layer.id, feature, !has_desc);
            }

            if !has_desc && !has_attrs {
                ui.label(
                    RichText::new(EMPTY_BALLOON_MSG)
                        .small()
                        .color(ui.visuals().weak_text_color()),
                );
            }
        });
    }

    fn draw_block(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        layer: &VectorLayer,
        feature_id: FeatureId,
        block_idx: usize,
        block: &BalloonBlock,
    ) {
        match block {
            BalloonBlock::Heading { level, spans } => {
                let size = heading_font_size(*level);
                draw_spans(ui, ctx, spans, size, true);
                ui.add_space(3.0);
            }
            BalloonBlock::Paragraph(spans) => {
                draw_spans(ui, ctx, spans, 13.0, false);
                ui.add_space(4.0);
            }
            BalloonBlock::ListItem {
                ordered,
                index,
                spans,
            } => {
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    let marker = if *ordered {
                        format!("{index}.")
                    } else {
                        "•".to_owned()
                    };
                    ui.label(RichText::new(marker).strong());
                    ui.vertical(|ui| {
                        draw_spans(ui, ctx, spans, 13.0, false);
                    });
                });
            }
            BalloonBlock::Table(rows) => {
                let grid_id =
                    ui.make_persistent_id(("rm_balloon_tbl", layer.id, feature_id, block_idx));
                egui::Grid::new(grid_id)
                    .striped(true)
                    .spacing([10.0, 4.0])
                    .show(ui, |ui| {
                        for row in rows {
                            for (is_header, cell_spans) in row {
                                draw_spans(ui, ctx, cell_spans, 12.5, *is_header);
                            }
                            ui.end_row();
                        }
                    });
                ui.add_space(4.0);
            }
            BalloonBlock::Image { src, alt } => {
                self.draw_image(ui, ctx, layer, src, alt);
                ui.add_space(4.0);
            }
            BalloonBlock::Separator => {
                ui.separator();
            }
        }
    }

    fn draw_image(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        layer: &VectorLayer,
        src: &str,
        alt: &str,
    ) {
        if let Some(handle) = self.resolve_kmz_texture(ctx, layer, src) {
            let max_w = ui.available_width().clamp(80.0, 480.0);
            let img = egui::Image::new((handle.id(), handle.resolution_vec2()))
                .max_width(max_w)
                .maintain_aspect_ratio(true);
            ui.add(img);
            if !alt.trim().is_empty() {
                ui.label(
                    RichText::new(alt)
                        .small()
                        .italics()
                        .color(ui.visuals().weak_text_color()),
                );
            }
        } else {
            let desc = if alt.trim().is_empty() { src } else { alt };
            ui.label(
                RichText::new(format!("[{IMAGE_UNAVAILABLE_PREFIX}: {desc}]"))
                    .small()
                    .italics()
                    .color(ui.visuals().weak_text_color()),
            );
        }
    }

    fn resolve_kmz_texture(
        &mut self,
        ctx: &egui::Context,
        layer: &VectorLayer,
        src: &str,
    ) -> Option<egui::TextureHandle> {
        let key = (layer.id, src.to_owned());
        if let Some(cached) = self.textures.get(&key) {
            return match cached {
                CachedImage::Loaded(handle) => Some(handle.clone()),
                CachedImage::Failed => None,
            };
        }

        let loaded = find_embedded_icon(&layer.embedded_icons, src).and_then(|bytes| {
            let decoded = image::load_from_memory(bytes).ok()?;
            let rgba = decoded.to_rgba8();
            let size = [rgba.width() as usize, rgba.height() as usize];
            let color_image = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
            let tex_name = format!("rm_balloon_img_{:?}_{src}", layer.id);
            Some(ctx.load_texture(tex_name, color_image, egui::TextureOptions::LINEAR))
        });

        if let Some(handle) = loaded {
            self.textures
                .insert(key, CachedImage::Loaded(handle.clone()));
            Some(handle)
        } else {
            self.textures.insert(key, CachedImage::Failed);
            None
        }
    }
}

fn display_feature_name(feature: &Feature) -> &str {
    let trimmed = feature.name.trim();
    if trimmed.is_empty() {
        UNTITLED_FEATURE
    } else {
        trimmed
    }
}

const fn heading_font_size(level: u8) -> f32 {
    match level {
        1 => 19.0,
        2 => 17.0,
        3 => 15.5,
        4 => 14.5,
        5 => 13.5,
        _ => 13.0,
    }
}

fn draw_spans(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    spans: &[BalloonSpan],
    font_size: f32,
    force_bold: bool,
) {
    if spans.is_empty() {
        ui.label("");
        return;
    }

    let has_links = spans.iter().any(|s| s.link.is_some());
    if !has_links {
        let job = build_layout_job(ui, spans, font_size, force_bold);
        ui.label(job);
        return;
    }

    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for span in spans {
            let mut rt = RichText::new(&span.text).size(font_size);
            if force_bold || span.bold {
                rt = rt.strong();
            }
            if span.italic {
                rt = rt.italics();
            }
            if span.underline {
                rt = rt.underline();
            }
            if let Some(url) = &span.link {
                let resp = ui.link(rt).on_hover_text(url);
                if resp.clicked() {
                    ctx.open_url(egui::OpenUrl::new_tab(url));
                }
            } else {
                ui.label(rt);
            }
        }
    });
}

fn build_layout_job(
    ui: &egui::Ui,
    spans: &[BalloonSpan],
    font_size: f32,
    force_bold: bool,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    let text_color = ui.visuals().text_color();

    for span in spans {
        let family = FontFamily::Proportional;
        let bold = force_bold || span.bold;
        let underline = if span.underline {
            Stroke::new(1.0, text_color)
        } else {
            Stroke::NONE
        };
        let color = if bold {
            ui.visuals().strong_text_color()
        } else {
            text_color
        };
        let format = TextFormat {
            font_id: FontId::new(font_size, family),
            color,
            italics: span.italic,
            underline,
            ..Default::default()
        };
        job.append(&span.text, 0.0, format);
    }

    job
}

fn draw_attributes_section(
    ui: &mut egui::Ui,
    layer_id: LayerId,
    feature: &Feature,
    default_open: bool,
) {
    let title = format!("{} ({})", strings::BALLOON_ATTRS, feature.attributes.len());
    CollapsingHeader::new(RichText::new(title).strong())
        .id_salt(("rm_balloon_attrs", layer_id, feature.id))
        .default_open(default_open)
        .show(ui, |ui| {
            let grid_id = ui.make_persistent_id(("rm_balloon_attr_grid", layer_id, feature.id));
            egui::Grid::new(grid_id)
                .striped(true)
                .num_columns(2)
                .spacing([12.0, 4.0])
                .show(ui, |ui| {
                    ui.label(RichText::new(ATTR_COL_KEY).small().strong());
                    ui.label(RichText::new(ATTR_COL_VAL).small().strong());
                    ui.end_row();

                    for (key, val) in &feature.attributes {
                        ui.label(RichText::new(key).small().strong());
                        ui.label(RichText::new(format_attr_value(val)).small());
                        ui.end_row();
                    }
                });
        });
}

fn format_attr_value(val: &AttrValue) -> String {
    match val {
        AttrValue::Text(s) => s.clone(),
        AttrValue::Int(i) => i.to_string(),
        AttrValue::Float(f) => format!("{f:.4}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned(),
        AttrValue::Bool(b) => if *b { "Sim" } else { "Não" }.to_owned(),
        AttrValue::Null => "—".to_owned(),
    }
}

/// Busca imagem embutida no KMZ por chave exata, normalizada (`/`) ou basename case-insensitive.
pub fn find_embedded_icon<'a>(
    embedded_icons: &'a BTreeMap<String, Vec<u8>>,
    src: &str,
) -> Option<&'a [u8]> {
    let clean_src = src.split(['?', '#']).next().unwrap_or(src).trim();
    if clean_src.is_empty() {
        return None;
    }

    if let Some(bytes) = embedded_icons.get(clean_src) {
        return Some(bytes.as_slice());
    }

    let norm_target = normalize_kmz_path(clean_src);
    for (k, bytes) in embedded_icons {
        let norm_key = normalize_kmz_path(k);
        if norm_key == norm_target || norm_key.eq_ignore_ascii_case(&norm_target) {
            return Some(bytes.as_slice());
        }
    }

    let target_base = kmz_basename(&norm_target);
    if !target_base.is_empty() {
        for (k, bytes) in embedded_icons {
            let norm_key = normalize_kmz_path(k);
            let key_base = kmz_basename(&norm_key);
            if key_base.eq_ignore_ascii_case(target_base) {
                return Some(bytes.as_slice());
            }
        }
    }

    None
}

fn normalize_kmz_path(path: &str) -> String {
    let replaced = path.replace('\\', "/");
    let mut s = replaced.trim();
    while let Some(rest) = s.strip_prefix("./").or_else(|| s.strip_prefix('/')) {
        s = rest;
    }
    s.to_owned()
}

fn kmz_basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

// ---------------------------------------------------------------------------
// Parser HTML próprio para descrições KML/KMZ
// ---------------------------------------------------------------------------

/// Analisa HTML de descrição KML e converte em blocos estruturados para exibição segura.
pub fn parse_kml_html(html: &str) -> Vec<BalloonBlock> {
    let trimmed = html.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    // Texto puro sem marcação HTML preserva quebras de linha originais.
    if !contains_probable_html_tag(trimmed) {
        return parse_plain_text_blocks(trimmed);
    }

    let mut parser = HtmlParser::new();
    parser.parse(trimmed);
    parser.finish()
}

fn contains_probable_html_tag(s: &str) -> bool {
    let bytes = s.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        if b == b'<'
            && let Some(&next) = bytes.get(idx + 1)
            && (next.is_ascii_alphabetic() || next == b'/' || next == b'!')
        {
            return true;
        }
    }
    false
}

fn parse_plain_text_blocks(text: &str) -> Vec<BalloonBlock> {
    let normalized = text.replace("\r\n", "\n");
    let mut blocks = Vec::new();
    for para in normalized.split("\n\n") {
        let decoded = decode_html_entities(para.trim());
        if !decoded.is_empty() {
            blocks.push(BalloonBlock::Paragraph(vec![BalloonSpan {
                text: decoded,
                ..Default::default()
            }]));
        }
    }
    blocks
}

#[derive(Default)]
struct ListState {
    ordered: bool,
    next_index: usize,
}

#[derive(Default)]
struct TableState {
    rows: Vec<Vec<(bool, Vec<BalloonSpan>)>>,
    current_row: Vec<(bool, Vec<BalloonSpan>)>,
    current_cell: Option<(bool, Vec<BalloonSpan>)>,
}

enum ActiveBlock {
    None,
    Heading(u8),
    ListItem { ordered: bool, index: usize },
}

struct HtmlParser {
    blocks: Vec<BalloonBlock>,
    active_block: ActiveBlock,
    spans: Vec<BalloonSpan>,
    bold_depth: usize,
    italic_depth: usize,
    underline_depth: usize,
    link_stack: Vec<String>,
    list_stack: Vec<ListState>,
    table_stack: Vec<TableState>,
}

impl HtmlParser {
    fn new() -> Self {
        Self {
            blocks: Vec::new(),
            active_block: ActiveBlock::None,
            spans: Vec::new(),
            bold_depth: 0,
            italic_depth: 0,
            underline_depth: 0,
            link_stack: Vec::new(),
            list_stack: Vec::new(),
            table_stack: Vec::new(),
        }
    }

    fn parse(&mut self, input: &str) {
        let mut rest = input;
        while !rest.is_empty() {
            let Some(lt_idx) = rest.find('<') else {
                self.push_html_text(rest);
                break;
            };

            if lt_idx > 0 {
                self.push_html_text(&rest[..lt_idx]);
            }
            rest = &rest[lt_idx..];

            if rest.starts_with("<!--") {
                if let Some(end) = rest.find("-->") {
                    rest = &rest[end + 3..];
                } else {
                    break;
                }
                continue;
            }

            let after_lt = &rest[1..];
            let starts_tag = after_lt
                .bytes()
                .next()
                .is_some_and(|b| b.is_ascii_alphabetic() || b == b'/' || b == b'!' || b == b'?');
            if !starts_tag {
                self.push_html_text("<");
                rest = after_lt;
                continue;
            }

            let Some(gt_idx) = find_tag_close(rest) else {
                self.push_html_text(rest);
                break;
            };

            let raw_tag = &rest[1..gt_idx];
            rest = &rest[gt_idx + 1..];

            if let Some(skip_until) = check_ignored_container_open(raw_tag) {
                rest = skip_until_closing_tag(rest, skip_until);
                continue;
            }

            self.handle_tag(raw_tag);
        }
    }

    fn finish(mut self) -> Vec<BalloonBlock> {
        while !self.table_stack.is_empty() {
            self.close_table();
        }
        self.flush_active_block();
        self.blocks
    }

    fn handle_tag(&mut self, raw_tag: &str) {
        let trimmed = raw_tag.trim();
        if trimmed.is_empty() || trimmed.starts_with('!') || trimmed.starts_with('?') {
            return;
        }

        let is_closing = trimmed.starts_with('/');
        let body = trimmed.strip_prefix('/').unwrap_or(trimmed).trim();
        let body = body.strip_suffix('/').unwrap_or(body).trim();
        let (name_raw, attrs_raw) = split_tag_name_and_attrs(body);
        let tag = name_raw.to_ascii_lowercase();

        if is_closing {
            self.handle_close_tag(&tag);
        } else {
            self.handle_open_tag(&tag, attrs_raw);
        }
    }

    fn handle_open_tag(&mut self, tag: &str, attrs_raw: &str) {
        match tag {
            "b" | "strong" => self.bold_depth += 1,
            "i" | "em" => self.italic_depth += 1,
            "u" => self.underline_depth += 1,
            "a" => {
                let attrs = parse_tag_attrs(attrs_raw);
                let href = attrs.get("href").filter(|u| is_safe_href(u)).cloned();
                self.link_stack.push(href.unwrap_or_default());
            }
            "br" => self.push_line_break(),
            "hr" => {
                self.flush_active_block();
                self.blocks.push(BalloonBlock::Separator);
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.flush_active_block();
                let level = tag.as_bytes()[1] - b'0';
                self.active_block = ActiveBlock::Heading(level);
            }
            "p" | "div" => {
                if self.table_stack.is_empty() {
                    self.flush_active_block();
                } else {
                    self.push_line_break();
                }
            }
            "ul" | "ol" => {
                self.flush_active_block();
                self.list_stack.push(ListState {
                    ordered: tag == "ol",
                    next_index: 1,
                });
            }
            "li" => {
                self.flush_active_block();
                let (ordered, index) = if let Some(top) = self.list_stack.last_mut() {
                    let idx = top.next_index;
                    top.next_index += 1;
                    (top.ordered, idx)
                } else {
                    (false, 1)
                };
                self.active_block = ActiveBlock::ListItem { ordered, index };
            }
            "table" => {
                self.flush_active_block();
                self.table_stack.push(TableState::default());
            }
            "tr" => {
                if let Some(tbl) = self.table_stack.last_mut() {
                    Self::close_cell_in_table(tbl);
                    Self::close_row_in_table(tbl);
                }
            }
            "th" | "td" => {
                if let Some(tbl) = self.table_stack.last_mut() {
                    Self::close_cell_in_table(tbl);
                    tbl.current_cell = Some((tag == "th", Vec::new()));
                }
            }
            "img" => {
                let attrs = parse_tag_attrs(attrs_raw);
                if let Some(src) = attrs.get("src")
                    && !src.trim().is_empty()
                {
                    let alt = attrs.get("alt").cloned().unwrap_or_default();
                    self.flush_active_block();
                    self.blocks.push(BalloonBlock::Image {
                        src: src.trim().to_owned(),
                        alt,
                    });
                }
            }
            _ => {}
        }
    }

    fn handle_close_tag(&mut self, tag: &str) {
        match tag {
            "b" | "strong" => self.bold_depth = self.bold_depth.saturating_sub(1),
            "i" | "em" => self.italic_depth = self.italic_depth.saturating_sub(1),
            "u" => self.underline_depth = self.underline_depth.saturating_sub(1),
            "a" => {
                let _ = self.link_stack.pop();
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "p" | "div" | "li" => {
                if self.table_stack.is_empty() {
                    self.flush_active_block();
                }
            }
            "ul" | "ol" => {
                self.flush_active_block();
                let _ = self.list_stack.pop();
            }
            "th" | "td" => {
                if let Some(tbl) = self.table_stack.last_mut() {
                    Self::close_cell_in_table(tbl);
                }
            }
            "tr" => {
                if let Some(tbl) = self.table_stack.last_mut() {
                    Self::close_cell_in_table(tbl);
                    Self::close_row_in_table(tbl);
                }
            }
            "table" => self.close_table(),
            _ => {}
        }
    }

    fn close_cell_in_table(tbl: &mut TableState) {
        if let Some((is_header, mut cell_spans)) = tbl.current_cell.take() {
            trim_spans(&mut cell_spans);
            tbl.current_row.push((is_header, cell_spans));
        }
    }

    fn close_row_in_table(tbl: &mut TableState) {
        if !tbl.current_row.is_empty() {
            tbl.rows.push(std::mem::take(&mut tbl.current_row));
        }
    }

    fn close_table(&mut self) {
        if let Some(mut tbl) = self.table_stack.pop() {
            Self::close_cell_in_table(&mut tbl);
            Self::close_row_in_table(&mut tbl);
            if !tbl.rows.is_empty() {
                self.blocks.push(BalloonBlock::Table(tbl.rows));
            }
        }
    }

    fn current_target_spans(&mut self) -> &mut Vec<BalloonSpan> {
        if let Some(tbl) = self.table_stack.last_mut()
            && let Some((_, cell_spans)) = tbl.current_cell.as_mut()
        {
            return cell_spans;
        }
        &mut self.spans
    }

    fn push_html_text(&mut self, raw: &str) {
        // Dentro de `<table>` fora de `<td>`/`<th>`, ignora whitespace solto.
        if let Some(tbl) = self.table_stack.last()
            && tbl.current_cell.is_none()
            && raw.trim().is_empty()
        {
            return;
        }

        let collapsed = collapse_html_whitespace(raw);
        if collapsed.is_empty() {
            return;
        }
        let decoded = decode_html_entities(&collapsed);
        if decoded.is_empty() {
            return;
        }

        let span = BalloonSpan {
            text: decoded,
            bold: self.bold_depth > 0,
            italic: self.italic_depth > 0,
            underline: self.underline_depth > 0,
            link: self.link_stack.last().filter(|u| !u.is_empty()).cloned(),
        };
        push_merged_span(self.current_target_spans(), span);
    }

    fn push_line_break(&mut self) {
        let target = self.current_target_spans();
        if target.is_empty() {
            return;
        }
        if target.last().is_some_and(|s| s.text.ends_with('\n')) {
            return;
        }
        push_merged_span(
            target,
            BalloonSpan {
                text: "\n".to_owned(),
                ..Default::default()
            },
        );
    }

    fn flush_active_block(&mut self) {
        let mut spans = std::mem::take(&mut self.spans);
        trim_spans(&mut spans);
        let active = std::mem::replace(&mut self.active_block, ActiveBlock::None);

        if spans.is_empty() {
            return;
        }

        match active {
            ActiveBlock::Heading(level) => {
                self.blocks.push(BalloonBlock::Heading { level, spans });
            }
            ActiveBlock::ListItem { ordered, index } => {
                self.blocks.push(BalloonBlock::ListItem {
                    ordered,
                    index,
                    spans,
                });
            }
            ActiveBlock::None => {
                self.blocks.push(BalloonBlock::Paragraph(spans));
            }
        }
    }
}

fn push_merged_span(target: &mut Vec<BalloonSpan>, span: BalloonSpan) {
    if span.text.is_empty() {
        return;
    }
    if let Some(last) = target.last_mut()
        && last.bold == span.bold
        && last.italic == span.italic
        && last.underline == span.underline
        && last.link == span.link
    {
        // Evita espaços duplos na fronteira entre nós HTML.
        if last.text.ends_with(' ') && span.text.starts_with(' ') {
            last.text.push_str(span.text.trim_start_matches(' '));
        } else {
            last.text.push_str(&span.text);
        }
        return;
    }
    target.push(span);
}

fn trim_spans(spans: &mut Vec<BalloonSpan>) {
    while let Some(first) = spans.first_mut() {
        let trimmed = first.text.trim_start_matches([' ', '\n']).to_owned();
        if trimmed.is_empty() {
            spans.remove(0);
        } else {
            first.text = trimmed;
            break;
        }
    }
    while let Some(last) = spans.last_mut() {
        let trimmed = last.text.trim_end_matches([' ', '\n']).to_owned();
        if trimmed.is_empty() {
            spans.pop();
        } else {
            last.text = trimmed;
            break;
        }
    }
}

fn collapse_html_whitespace(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_ws = false;
    for ch in raw.chars() {
        if matches!(ch, ' ' | '\t' | '\n' | '\r') {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            out.push(ch);
            prev_ws = false;
        }
    }
    out
}

fn find_tag_close(s: &str) -> Option<usize> {
    let mut quote: Option<u8> = None;
    for (idx, b) in s.bytes().enumerate() {
        match quote {
            Some(q) if b == q => quote = None,
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return Some(idx),
            Some(_) | None => {}
        }
    }
    None
}

fn check_ignored_container_open(raw_tag: &str) -> Option<&'static str> {
    let trimmed = raw_tag.trim();
    if trimmed.starts_with('/') {
        return None;
    }
    let (name, _) = split_tag_name_and_attrs(trimmed);
    if name.eq_ignore_ascii_case("script") {
        Some("</script")
    } else if name.eq_ignore_ascii_case("style") {
        Some("</style")
    } else {
        None
    }
}

fn skip_until_closing_tag<'a>(rest: &'a str, close_prefix: &str) -> &'a str {
    let lower = rest.to_ascii_lowercase();
    if let Some(start) = lower.find(close_prefix)
        && let Some(gt) = rest[start..].find('>')
    {
        return &rest[start + gt + 1..];
    }
    ""
}

fn split_tag_name_and_attrs(body: &str) -> (&str, &str) {
    match body.find(char::is_whitespace) {
        Some(idx) => (&body[..idx], body[idx..].trim()),
        None => (body, ""),
    }
}

fn parse_tag_attrs(raw: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut s = raw.trim();

    while !s.is_empty() {
        s = s.trim_start();
        let Some(eq_idx) = s.find(['=', ' ', '\t', '\n', '\r']) else {
            break;
        };
        let sep = s.as_bytes()[eq_idx];
        let key = s[..eq_idx].trim().to_ascii_lowercase();
        if sep != b'=' {
            s = &s[eq_idx + 1..];
            continue;
        }
        s = s[eq_idx + 1..].trim_start();
        let (val, rest) = if let Some(q) = s.bytes().next().filter(|&b| b == b'"' || b == b'\'') {
            let after_q = &s[1..];
            if let Some(end_q) = after_q.find(q as char) {
                (&after_q[..end_q], &after_q[end_q + 1..])
            } else {
                (after_q, "")
            }
        } else {
            let end = s.find(char::is_whitespace).unwrap_or(s.len());
            (&s[..end], &s[end..])
        };
        if !key.is_empty() {
            map.insert(key, decode_html_entities(val));
        }
        s = rest;
    }

    map
}

fn is_safe_href(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    !lower.starts_with("javascript:")
        && !lower.starts_with("vbscript:")
        && !lower.starts_with("data:")
}

/// Decodifica entidades HTML nomeadas e numéricas (`&#dec;`, `&#xhex;`).
pub fn decode_html_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }

    let mut out = String::with_capacity(input.len());
    let mut rest = input;

    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];

        if let Some(semi) = rest[..rest.len().min(16)].find(';') {
            let entity = &rest[1..semi];
            if let Some(ch) = resolve_entity(entity) {
                out.push(ch);
                rest = &rest[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = &rest[1..];
    }

    out.push_str(rest);
    out
}

fn resolve_entity(entity: &str) -> Option<char> {
    match entity {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some(' '),
        "deg" => Some('°'),
        "aacute" => Some('á'),
        "Aacute" => Some('Á'),
        "agrave" => Some('à'),
        "acirc" => Some('â'),
        "atilde" => Some('ã'),
        "Atilde" => Some('Ã'),
        "eacute" => Some('é'),
        "Eacute" => Some('É'),
        "ecirc" => Some('ê'),
        "iacute" => Some('í'),
        "oacute" => Some('ó'),
        "ocirc" => Some('ô'),
        "otilde" => Some('õ'),
        "uacute" => Some('ú'),
        "ccedil" => Some('ç'),
        "Ccedil" => Some('Ç'),
        _ => {
            if let Some(hex) = entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X"))
            {
                u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
            } else if let Some(dec) = entity.strip_prefix('#') {
                dec.parse::<u32>().ok().and_then(char::from_u32)
            } else {
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analisa_titulos_formatacao_e_links() {
        let html = r#"
            <h2>Fazenda Boa Esperança</h2>
            <p>Área <b>total</b> com <i>mata nativa</i> e <a href="https://exemplo.org/docs">relatório</a>.</p>
        "#;
        let blocks = parse_kml_html(html);
        assert_eq!(blocks.len(), 2);

        assert_eq!(
            blocks[0],
            BalloonBlock::Heading {
                level: 2,
                spans: vec![BalloonSpan {
                    text: "Fazenda Boa Esperança".to_owned(),
                    ..Default::default()
                }],
            }
        );

        let BalloonBlock::Paragraph(spans) = &blocks[1] else {
            panic!("esperava parágrafo");
        };
        assert!(spans.iter().any(|s| s.text.contains("total") && s.bold));
        assert!(
            spans
                .iter()
                .any(|s| s.text.contains("mata nativa") && s.italic)
        );
        assert!(spans.iter().any(|s| {
            s.text == "relatório" && s.link.as_deref() == Some("https://exemplo.org/docs")
        }));
    }

    #[test]
    fn analisa_listas_ordenadas_e_nao_ordenadas() {
        let html =
            "<ul><li>Ponto A</li><li>Ponto B</li></ul><ol><li>Etapa 1</li><li>Etapa 2</li></ol>";
        let blocks = parse_kml_html(html);
        assert_eq!(blocks.len(), 4);
        assert!(matches!(
            &blocks[0],
            BalloonBlock::ListItem { ordered: false, index: 1, spans } if spans[0].text == "Ponto A"
        ));
        assert!(matches!(
            &blocks[1],
            BalloonBlock::ListItem { ordered: false, index: 2, spans } if spans[0].text == "Ponto B"
        ));
        assert!(matches!(
            &blocks[2],
            BalloonBlock::ListItem { ordered: true, index: 1, spans } if spans[0].text == "Etapa 1"
        ));
        assert!(matches!(
            &blocks[3],
            BalloonBlock::ListItem { ordered: true, index: 2, spans } if spans[0].text == "Etapa 2"
        ));
    }

    #[test]
    fn analisa_tabela_simples_e_imagem() {
        let html = r#"
            <table>
                <tr><th>Campo</th><th>Valor</th></tr>
                <tr><td>Município</td><td><b>Campinas</b></td></tr>
            </table>
            <img src="files/foto_sede.jpg" alt="Vista aérea" />
        "#;
        let blocks = parse_kml_html(html);
        assert_eq!(blocks.len(), 2);

        let BalloonBlock::Table(rows) = &blocks[0] else {
            panic!("esperava tabela");
        };
        assert_eq!(rows.len(), 2);
        assert!(rows[0][0].0 && rows[0][0].1[0].text == "Campo");
        assert!(rows[0][1].0 && rows[0][1].1[0].text == "Valor");
        assert!(!rows[1][0].0 && rows[1][0].1[0].text == "Município");
        assert!(!rows[1][1].0 && rows[1][1].1[0].bold && rows[1][1].1[0].text == "Campinas");

        assert_eq!(
            blocks[1],
            BalloonBlock::Image {
                src: "files/foto_sede.jpg".to_owned(),
                alt: "Vista aérea".to_owned(),
            }
        );
    }

    #[test]
    fn decodifica_entidades_e_ignora_script_e_style() {
        let html = r#"
            <style>.x { color: red; }</style>
            <script>alert('xss')</script>
            <p>A&nbsp;&amp;&nbsp;B &lt;ok&gt; &quot;cit&quot; &apos;s&apos; &#65; &#x42;</p>
            <a href="javascript:alert(1)">clique</a>
        "#;
        let blocks = parse_kml_html(html);
        assert_eq!(blocks.len(), 2);

        let BalloonBlock::Paragraph(p1) = &blocks[0] else {
            panic!("esperava parágrafo");
        };
        assert_eq!(p1[0].text, "A & B <ok> \"cit\" 's' A B");

        let BalloonBlock::Paragraph(p2) = &blocks[1] else {
            panic!("esperava parágrafo do link");
        };
        assert_eq!(p2[0].text, "clique");
        assert_eq!(p2[0].link, None);
    }

    #[test]
    fn encontra_icone_kmz_por_chave_normalizada_ou_basename() {
        let mut icons = BTreeMap::new();
        icons.insert("files/Foto_01.PNG".to_owned(), vec![1, 2, 3]);

        assert_eq!(
            find_embedded_icon(&icons, "files/Foto_01.PNG"),
            Some(&[1, 2, 3][..])
        );
        assert_eq!(
            find_embedded_icon(&icons, "./files\\foto_01.png"),
            Some(&[1, 2, 3][..])
        );
        assert_eq!(
            find_embedded_icon(&icons, "imagens/FOTO_01.PNG"),
            Some(&[1, 2, 3][..])
        );
        assert_eq!(find_embedded_icon(&icons, "ausente.png"), None);
    }
}
