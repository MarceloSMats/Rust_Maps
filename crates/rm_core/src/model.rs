//! Modelo de dados geoespaciais e árvore hierárquica de "Meus Lugares".

use crate::ids::{FeatureId, LayerId, NodeId};
use crate::style::LayerStyle;
use crate::symbology::{LABEL_FIELD_NAME, LabelConfig, Symbology};
use geo::{BoundingRect, Centroid, InteriorPoint};
use geo_types::{Geometry, LineString, Point, Polygon, coord};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;

/// Valor tipado de um atributo tabular de feição.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum AttrValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
}

/// Substituição de rótulo para uma feição individual.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FeatureLabelOverride {
    pub enabled: bool,
    pub field: String,
    pub font_size_px: f32,
}

impl Default for FeatureLabelOverride {
    fn default() -> Self {
        Self {
            enabled: false,
            field: LABEL_FIELD_NAME.to_owned(),
            font_size_px: 12.0,
        }
    }
}

/// Tipo geométrico predominante de uma camada.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GeometryKind {
    Point,
    Line,
    Polygon,
    Mixed,
}

/// Origem de armazenamento dos dados de uma camada.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum LayerSource {
    /// Dados copiados e gerenciados dentro do banco interno `meus_lugares.gpkg`.
    #[default]
    Embedded,
    /// Arquivo externo grande/vinculado referenciado pelo caminho original.
    Linked {
        path: PathBuf,
        file_hash: Option<String>,
        mtime_secs: Option<i64>,
    },
}

/// Imagem georreferenciada (`KML GroundOverlay`) vinculada a uma camada.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GroundOverlay {
    pub name: String,
    pub description: String,
    pub north: f64,
    pub south: f64,
    pub east: f64,
    pub west: f64,
    pub rotation_deg: f64,
    pub href: String,
    pub opacity: f32,
    #[serde(default)]
    pub image_bytes: Option<Vec<u8>>,
}

/// Feição geográfica individual armazenada em `WGS84` (`EPSG:4326`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Feature {
    pub id: FeatureId,
    pub name: String,
    pub description: String,
    pub geometry: Geometry<f64>,
    pub attributes: BTreeMap<String, AttrValue>,
    pub style_override: Option<LayerStyle>,
    #[serde(default)]
    pub icon_href: Option<String>,
    #[serde(default)]
    pub label_override: Option<FeatureLabelOverride>,
}

impl Feature {
    /// Cria uma nova feição com identificadores únicos e atributos vazios.
    #[must_use]
    pub fn new(name: impl Into<String>, geometry: Geometry<f64>) -> Self {
        Self {
            id: FeatureId::new(),
            name: name.into(),
            description: String::new(),
            geometry,
            attributes: BTreeMap::new(),
            style_override: None,
            label_override: None,
            icon_href: None,
        }
    }

    /// Tipo geométrico predominante desta feição.
    #[must_use]
    pub fn geometry_kind(&self) -> GeometryKind {
        match &self.geometry {
            Geometry::Point(_) | Geometry::MultiPoint(_) => GeometryKind::Point,
            Geometry::Line(_) | Geometry::LineString(_) | Geometry::MultiLineString(_) => {
                GeometryKind::Line
            }
            Geometry::Polygon(_)
            | Geometry::MultiPolygon(_)
            | Geometry::Rect(_)
            | Geometry::Triangle(_) => GeometryKind::Polygon,
            Geometry::GeometryCollection(_) => GeometryKind::Mixed,
        }
    }

    /// Caixa envolvente `[min_lon, min_lat, max_lon, max_lat]` em WGS84.
    #[must_use]
    pub fn bounds_wgs84(&self) -> Option<[f64; 4]> {
        self.geometry
            .bounding_rect()
            .map(|r| [r.min().x, r.min().y, r.max().x, r.max().y])
    }

    /// Ponto de ancoragem `[lon, lat]` em WGS84 para exibição de rótulos (ponto interior ou centroide).
    #[must_use]
    pub fn label_anchor_wgs84(&self) -> Option<[f64; 2]> {
        geom_label_anchor(&self.geometry)
    }
}

fn geom_label_anchor(geom: &Geometry<f64>) -> Option<[f64; 2]> {
    match geom {
        Geometry::Point(p) => Some([p.x(), p.y()]),
        Geometry::MultiPoint(mp) => mp
            .centroid()
            .or_else(|| mp.0.first().copied())
            .map(|p| [p.x(), p.y()]),
        Geometry::Line(l) => Some([
            f64::midpoint(l.start.x, l.end.x),
            f64::midpoint(l.start.y, l.end.y),
        ]),
        Geometry::LineString(ls) => {
            if let Some(mid) = ls.0.get(ls.0.len() / 2)
                && !ls.0.is_empty()
            {
                Some([mid.x, mid.y])
            } else {
                ls.centroid().map(|p| [p.x(), p.y()])
            }
        }
        Geometry::MultiLineString(mls) => mls
            .0
            .first()
            .and_then(|ls| ls.0.get(ls.0.len() / 2).map(|c| [c.x, c.y]))
            .or_else(|| mls.centroid().map(|p| [p.x(), p.y()])),
        Geometry::Polygon(poly) => poly
            .interior_point()
            .or_else(|| poly.centroid())
            .map(|p| [p.x(), p.y()]),
        Geometry::MultiPolygon(mp) => mp
            .interior_point()
            .or_else(|| mp.centroid())
            .map(|p| [p.x(), p.y()]),
        Geometry::Rect(r) => {
            let c = r.center();
            Some([c.x, c.y])
        }
        Geometry::Triangle(t) => {
            let c = t.centroid();
            Some([c.x(), c.y()])
        }
        Geometry::GeometryCollection(gc) => gc.0.iter().find_map(geom_label_anchor),
    }
}

/// Camada vetorial contendo feições em `WGS84`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VectorLayer {
    pub id: LayerId,
    pub name: String,
    pub visible: bool,
    pub opacity: f32,
    pub style: LayerStyle,
    #[serde(default)]
    pub symbology: Symbology,
    #[serde(default)]
    pub labeling: LabelConfig,
    pub source: LayerSource,
    pub features: Vec<Feature>,
    #[serde(default)]
    pub embedded_icons: BTreeMap<String, Vec<u8>>,
    #[serde(default)]
    pub ground_overlays: Vec<GroundOverlay>,
    pub revision: u64,
}

impl VectorLayer {
    /// Cria uma camada vetorial vazia com estilo inicial padrão.
    #[must_use]
    pub fn new_empty(name: impl Into<String>, style: LayerStyle) -> Self {
        Self {
            id: LayerId::new(),
            name: name.into(),
            visible: true,
            opacity: 1.0,
            style,
            symbology: Symbology::default(),
            labeling: LabelConfig::default(),
            source: LayerSource::Embedded,
            features: Vec::new(),
            embedded_icons: BTreeMap::new(),
            ground_overlays: Vec::new(),
            revision: 1,
        }
    }

    /// Resolve o estilo efetivo da feição (`feat.style_override` prevalece sobre a simbologia da camada).
    #[must_use]
    pub fn resolve_feature_style(&self, feat: &Feature) -> LayerStyle {
        feat.style_override
            .unwrap_or_else(|| self.symbology.resolve_style(feat, self.style))
    }

    /// Indica se `feat` deve ser exibida conforme a simbologia ativa da camada.
    #[must_use]
    pub fn is_feature_visible(&self, feat: &Feature) -> bool {
        self.symbology.is_feature_visible(feat)
    }

    /// Lista ordenada de chaves de atributos presentes nas feições desta camada.
    #[must_use]
    pub fn attribute_keys(&self) -> Vec<String> {
        let mut keys = BTreeSet::new();
        for feat in &self.features {
            for k in feat.attributes.keys() {
                keys.insert(k.as_str());
            }
        }
        keys.into_iter().map(str::to_owned).collect()
    }

    /// Incrementa a revisão para invalidar caches espaciais e buffers de GPU.
    pub fn bump_revision(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    /// Tipo geométrico predominante com base nas feições atuais.
    #[must_use]
    pub fn geometry_kind(&self) -> GeometryKind {
        let mut has_point = false;
        let mut has_line = false;
        let mut has_poly = false;

        for feat in &self.features {
            match &feat.geometry {
                Geometry::Point(_) | Geometry::MultiPoint(_) => has_point = true,
                Geometry::Line(_) | Geometry::LineString(_) | Geometry::MultiLineString(_) => {
                    has_line = true;
                }
                Geometry::Polygon(_)
                | Geometry::MultiPolygon(_)
                | Geometry::Rect(_)
                | Geometry::Triangle(_) => {
                    has_poly = true;
                }
                Geometry::GeometryCollection(_) => return GeometryKind::Mixed,
            }
        }

        match (has_point, has_line, has_poly) {
            (true, false, false) => GeometryKind::Point,
            (false, true, false) => GeometryKind::Line,
            (false, false, true) => GeometryKind::Polygon,
            _ => GeometryKind::Mixed,
        }
    }

    /// Caixa envolvente `[min_lon, min_lat, max_lon, max_lat]` em WGS84.
    #[must_use]
    pub fn bounds_wgs84(&self) -> Option<[f64; 4]> {
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        let mut any = false;

        for feat in &self.features {
            if let Some(rect) = feat.geometry.bounding_rect() {
                min_x = min_x.min(rect.min().x);
                min_y = min_y.min(rect.min().y);
                max_x = max_x.max(rect.max().x);
                max_y = max_y.max(rect.max().y);
                any = true;
            }
        }

        any.then_some([min_x, min_y, max_x, max_y])
    }

    /// Estimativa conservadora de memória RAM ocupada por esta camada (bytes).
    #[must_use]
    pub fn estimated_memory_bytes(&self) -> u64 {
        let mut total = (std::mem::size_of::<Self>() + self.name.capacity()) as u64;
        total += (self.features.capacity() * std::mem::size_of::<Feature>()) as u64;
        for feat in &self.features {
            total += (feat.name.capacity() + feat.description.capacity()) as u64;
            if let Some(href) = &feat.icon_href {
                total += href.capacity() as u64;
            }
            if let Some(lbl) = &feat.label_override {
                total += lbl.field.capacity() as u64;
            }
            total += geometry_memory_bytes(&feat.geometry);
            for (k, v) in &feat.attributes {
                total += (k.capacity() + std::mem::size_of::<AttrValue>() + 32) as u64;
                if let AttrValue::Text(s) = v {
                    total += s.capacity() as u64;
                }
            }
        }
        for (k, bytes) in &self.embedded_icons {
            total += (k.capacity() + bytes.capacity()) as u64;
        }
        for ov in &self.ground_overlays {
            total += (std::mem::size_of::<GroundOverlay>()
                + ov.name.capacity()
                + ov.description.capacity()
                + ov.href.capacity()) as u64;
            if let Some(bytes) = &ov.image_bytes {
                total += bytes.capacity() as u64;
            }
        }
        total
    }
}

fn geometry_memory_bytes(geom: &Geometry<f64>) -> u64 {
    let coord_bytes = std::mem::size_of::<geo_types::Coord<f64>>() as u64;
    match geom {
        Geometry::Point(_) | Geometry::Line(_) | Geometry::Rect(_) | Geometry::Triangle(_) => {
            coord_bytes * 2
        }
        Geometry::MultiPoint(mp) => (mp.0.capacity() as u64) * coord_bytes,
        Geometry::LineString(ls) => (ls.0.capacity() as u64) * coord_bytes,
        Geometry::MultiLineString(mls) => mls
            .0
            .iter()
            .map(|ls| (ls.0.capacity() as u64) * coord_bytes + 24)
            .sum(),
        Geometry::Polygon(poly) => polygon_memory_bytes(poly, coord_bytes),
        Geometry::MultiPolygon(mp) => {
            mp.0.iter()
                .map(|p| polygon_memory_bytes(p, coord_bytes) + 48)
                .sum()
        }
        Geometry::GeometryCollection(gc) => gc.0.iter().map(geometry_memory_bytes).sum(),
    }
}

fn polygon_memory_bytes(poly: &Polygon<f64>, coord_bytes: u64) -> u64 {
    let ext = (poly.exterior().0.capacity() as u64) * coord_bytes;
    let ints: u64 = poly
        .interiors()
        .iter()
        .map(|ring| (ring.0.capacity() as u64) * coord_bytes + 24)
        .sum();
    ext + ints
}

/// Pasta organizadora na árvore de "Meus Lugares".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    pub id: NodeId,
    pub name: String,
    pub visible: bool,
    pub expanded: bool,
    pub children: Vec<NodeId>,
}

/// Tipo específico de um nó da árvore.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TreeNodeKind {
    Folder(Folder),
    Layer(LayerId),
}

impl TreeNodeKind {
    /// Retorna o `LayerId` se este nó for uma camada.
    pub fn as_layer(&self) -> Option<LayerId> {
        match self {
            TreeNodeKind::Layer(lid) => Some(*lid),
            TreeNodeKind::Folder(_) => None,
        }
    }
}

/// Nó da árvore de "Meus Lugares".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TreeNode {
    pub id: NodeId,
    pub parent: Option<NodeId>,
    pub kind: TreeNodeKind,
}

/// Estado completo de camadas e pastas do usuário ("Meus Lugares").
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct WorkspaceState {
    pub root_children: Vec<NodeId>,
    pub nodes: HashMap<NodeId, TreeNode>,
    pub layers: HashMap<LayerId, VectorLayer>,
}

impl WorkspaceState {
    /// Retorna o nome exibido de um nó (pasta ou camada).
    #[must_use]
    pub fn node_name(&self, id: NodeId) -> Option<&str> {
        let node = self.nodes.get(&id)?;
        match &node.kind {
            TreeNodeKind::Folder(folder) => Some(&folder.name),
            TreeNodeKind::Layer(layer_id) => self.layers.get(layer_id).map(|l| l.name.as_str()),
        }
    }

    /// Retorna o estado próprio de visibilidade do nó.
    #[must_use]
    pub fn node_visible(&self, id: NodeId) -> bool {
        let Some(node) = self.nodes.get(&id) else {
            return false;
        };
        match &node.kind {
            TreeNodeKind::Folder(folder) => folder.visible,
            TreeNodeKind::Layer(layer_id) => self.layers.get(layer_id).is_some_and(|l| l.visible),
        }
    }

    /// Verifica se o nó está visível considerando todas as pastas ancestrais.
    #[must_use]
    pub fn effective_visibility(&self, id: NodeId) -> bool {
        let mut current = Some(id);
        while let Some(nid) = current {
            if !self.node_visible(nid) {
                return false;
            }
            current = self.nodes.get(&nid).and_then(|n| n.parent);
        }
        true
    }

    /// Verifica se `candidate` é igual a `ancestor` ou descendente dele (evita ciclos).
    #[must_use]
    pub fn is_descendant(&self, candidate: NodeId, ancestor: NodeId) -> bool {
        let mut current = Some(candidate);
        while let Some(nid) = current {
            if nid == ancestor {
                return true;
            }
            current = self.nodes.get(&nid).and_then(|n| n.parent);
        }
        false
    }

    /// Caixa envolvente `[min_lon, min_lat, max_lon, max_lat]` de toda a subárvore iniciada em `root`.
    #[must_use]
    pub fn subtree_bounds_wgs84(&self, root: NodeId) -> Option<[f64; 4]> {
        let node = self.nodes.get(&root)?;
        match &node.kind {
            TreeNodeKind::Layer(layer_id) => self
                .layers
                .get(layer_id)
                .and_then(VectorLayer::bounds_wgs84),
            TreeNodeKind::Folder(folder) => {
                let mut acc: Option<[f64; 4]> = None;
                for &child in &folder.children {
                    if let Some([cmin_x, cmin_y, cmax_x, cmax_y]) = self.subtree_bounds_wgs84(child)
                    {
                        acc = Some(match acc {
                            None => [cmin_x, cmin_y, cmax_x, cmax_y],
                            Some([ax0, ay0, ax1, ay1]) => [
                                ax0.min(cmin_x),
                                ay0.min(cmin_y),
                                ax1.max(cmax_x),
                                ay1.max(cmax_y),
                            ],
                        });
                    }
                }
                acc
            }
        }
    }

    /// Lista de filhos de um nó pai (`None` = raiz de "Meus Lugares").
    #[must_use]
    pub fn children_of(&self, parent: Option<NodeId>) -> &[NodeId] {
        match parent {
            None => &self.root_children,
            Some(pid) => match self.nodes.get(&pid) {
                Some(TreeNode {
                    kind: TreeNodeKind::Folder(folder),
                    ..
                }) => &folder.children,
                _ => &[],
            },
        }
    }

    /// Retorna todas as camadas visíveis em ordem de desenho (**de baixo para cima**):
    /// itens mais no topo da árvore aparecem por cima no mapa.
    #[must_use]
    pub fn ordered_visible_layers(&self) -> Vec<(LayerId, f32)> {
        let mut top_to_bottom = Vec::new();
        self.collect_visible_dfs(&self.root_children, &mut top_to_bottom);
        top_to_bottom.reverse();
        top_to_bottom
    }

    fn collect_visible_dfs(&self, ids: &[NodeId], out: &mut Vec<(LayerId, f32)>) {
        for &id in ids {
            let Some(node) = self.nodes.get(&id) else {
                continue;
            };
            match &node.kind {
                TreeNodeKind::Folder(folder) if folder.visible => {
                    self.collect_visible_dfs(&folder.children, out);
                }
                TreeNodeKind::Layer(layer_id) => {
                    if let Some(layer) = self.layers.get(layer_id)
                        && layer.visible
                        && layer.opacity > 0.0
                    {
                        out.push((*layer_id, layer.opacity));
                    }
                }
                TreeNodeKind::Folder(_) => {}
            }
        }
    }

    /// Cria uma camada de exemplo (Brasília: ponto, trajeto e área) para visualização imediata.
    #[must_use]
    pub fn create_sample_layer(name: impl Into<String>, style_index: usize) -> VectorLayer {
        let mut layer = VectorLayer::new_empty(name, LayerStyle::preset_for_index(style_index));

        let mut poly_attrs = BTreeMap::new();
        poly_attrs.insert("tipo".to_owned(), AttrValue::Text("Parque".to_owned()));
        poly_attrs.insert("area_ha".to_owned(), AttrValue::Float(420.0));
        layer.features.push(Feature {
            id: FeatureId::new(),
            name: "Área Demonstrativa (Parque da Cidade)".to_owned(),
            description: "Polígono de exemplo em Brasília.".to_owned(),
            geometry: Geometry::Polygon(Polygon::new(
                LineString::from(vec![
                    coord! { x: -47.926, y: -15.796 },
                    coord! { x: -47.901, y: -15.796 },
                    coord! { x: -47.901, y: -15.811 },
                    coord! { x: -47.926, y: -15.811 },
                    coord! { x: -47.926, y: -15.796 },
                ]),
                vec![],
            )),
            attributes: poly_attrs,
            style_override: None,
            label_override: None,
            icon_href: None,
        });

        let mut line_attrs = BTreeMap::new();
        line_attrs.insert("tipo".to_owned(), AttrValue::Text("Eixo".to_owned()));
        layer.features.push(Feature {
            id: FeatureId::new(),
            name: "Eixo Monumental".to_owned(),
            description: "Linha de exemplo ligando a Torre de TV ao Congresso.".to_owned(),
            geometry: Geometry::LineString(LineString::from(vec![
                coord! { x: -47.893, y: -15.790 },
                coord! { x: -47.878, y: -15.795 },
                coord! { x: -47.864, y: -15.799 },
            ])),
            attributes: line_attrs,
            style_override: None,
            label_override: None,
            icon_href: None,
        });

        let mut pt_attrs = BTreeMap::new();
        pt_attrs.insert("cidade".to_owned(), AttrValue::Text("Brasília".to_owned()));
        layer.features.push(Feature {
            id: FeatureId::new(),
            name: "Marco Central".to_owned(),
            description: "Ponto de referência inicial.".to_owned(),
            geometry: Geometry::Point(Point::new(-47.8825, -15.7942)),
            attributes: pt_attrs,
            style_override: None,
            label_override: None,
            icon_href: None,
        });

        layer
    }

    /// Estimativa conservadora de memória RAM ocupada por todas as camadas em "Meus Lugares" (bytes).
    #[must_use]
    pub fn estimated_memory_bytes(&self) -> u64 {
        let layers_bytes: u64 = self
            .layers
            .values()
            .map(VectorLayer::estimated_memory_bytes)
            .sum();
        let nodes_bytes = (self.nodes.len() * (std::mem::size_of::<TreeNode>() + 32)) as u64;
        layers_bytes + nodes_bytes
    }
}
