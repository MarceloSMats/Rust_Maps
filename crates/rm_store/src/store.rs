//! Persistência automática de "Meus Lugares" em `%APPDATA%\RustMaps\meus_lugares.gpkg`.

use crate::gpkg_binary::{
    GpkgBinaryError, decode_gpkg_geometry, encode_gpkg_geometry, geometry_bbox,
};
use directories::BaseDirs;
use rm_core::{
    AttrValue, Feature, FeatureId, FeatureLabelOverride, Folder, GeometryKind, GroundOverlay,
    LabelConfig, LayerId, LayerSource, LayerStyle, NodeId, Symbology, TreeNode, TreeNodeKind,
    VectorLayer, WorkspaceState,
};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use thiserror::Error;

const GPKG_APP_ID: u32 = 0x4750_4B47; // "GPKG"
const GPKG_USER_VERSION: u32 = 10301;
const SCHEMA_VERSION: &str = "1";

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("Erro de E/S ao acessar Meus Lugares: {0}")]
    Io(#[from] std::io::Error),
    #[error("Erro SQLite em Meus Lugares: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("Erro de serialização JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Geometria GeoPackage inválida: {0}")]
    Geometry(#[from] GpkgBinaryError),
}

/// Caminho padrão do banco interno (`%APPDATA%\RustMaps\meus_lugares.gpkg`).
#[must_use]
pub fn default_places_db_path() -> PathBuf {
    BaseDirs::new().map_or_else(
        || {
            PathBuf::from(".")
                .join("RustMaps")
                .join("meus_lugares.gpkg")
        },
        |dirs| dirs.config_dir().join("RustMaps").join("meus_lugares.gpkg"),
    )
}

/// Armazenamento transacional de "Meus Lugares" em formato `GeoPackage` válido.
pub struct PlacesStore {
    conn: Connection,
    saved_revisions: HashMap<LayerId, u64>,
}

impl PlacesStore {
    /// Abre ou cria o arquivo `GeoPackage` em `path`.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    /// Abre um armazenamento em memória (para testes unitários e execução isolada).
    pub fn open_in_memory() -> Result<Self, StoreError> {
        let conn = Connection::open_in_memory()?;
        Self::init(conn)
    }

    #[allow(clippy::too_many_lines)]
    fn init(conn: Connection) -> Result<Self, StoreError> {
        conn.execute_batch(&format!(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA application_id = {GPKG_APP_ID};
             PRAGMA user_version = {GPKG_USER_VERSION};

             CREATE TABLE IF NOT EXISTS gpkg_spatial_ref_sys (
                 srs_name TEXT NOT NULL,
                 srs_id INTEGER NOT NULL PRIMARY KEY,
                 organization TEXT NOT NULL,
                 organization_coordsys_id INTEGER NOT NULL,
                 definition TEXT NOT NULL,
                 description TEXT
             );

             CREATE TABLE IF NOT EXISTS gpkg_contents (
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

             CREATE TABLE IF NOT EXISTS gpkg_geometry_columns (
                 table_name TEXT NOT NULL,
                 column_name TEXT NOT NULL,
                 geometry_type_name TEXT NOT NULL,
                 srs_id INTEGER NOT NULL,
                 z TINYINT NOT NULL,
                 m TINYINT NOT NULL,
                 CONSTRAINT pk_geom_cols PRIMARY KEY (table_name, column_name)
             );

             CREATE TABLE IF NOT EXISTS rm_meta (
                 key TEXT PRIMARY KEY,
                 value TEXT NOT NULL
             );

             CREATE TABLE IF NOT EXISTS rm_tree (
                 node_id TEXT PRIMARY KEY,
                 parent_id TEXT,
                 sort_order INTEGER NOT NULL,
                 kind TEXT NOT NULL,
                 name TEXT NOT NULL,
                 visible INTEGER NOT NULL,
                 expanded INTEGER NOT NULL,
                 layer_id TEXT
             );

             CREATE TABLE IF NOT EXISTS rm_style (
                 layer_id TEXT PRIMARY KEY,
                 opacity REAL NOT NULL,
                 style_json TEXT NOT NULL,
                 revision INTEGER NOT NULL
             );

             CREATE TABLE IF NOT EXISTS rm_links (
                 layer_id TEXT PRIMARY KEY,
                 source_json TEXT NOT NULL
             );

             CREATE TABLE IF NOT EXISTS rm_layer_visuals (
                 layer_id TEXT PRIMARY KEY,
                 symbology_json TEXT NOT NULL,
                 labeling_json TEXT NOT NULL
             );

             CREATE TABLE IF NOT EXISTS rm_assets (
                 layer_id TEXT NOT NULL,
                 kind TEXT NOT NULL,
                 asset_key TEXT NOT NULL,
                 meta_json TEXT NOT NULL,
                 data BLOB,
                 PRIMARY KEY (layer_id, kind, asset_key)
             );"
        ))?;

        seed_spatial_ref_sys(&conn)?;
        conn.execute(
            "INSERT OR IGNORE INTO rm_meta (key, value) VALUES ('schema_version', ?1)",
            params![SCHEMA_VERSION],
        )?;

        // Migração: adiciona coluna label_override_json em tabelas layer_% existentes.
        let tables: Vec<String> = conn
            .prepare("SELECT table_name FROM gpkg_contents WHERE table_name LIKE 'layer_%'")?
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        for table in tables {
            let has_col: Option<String> = conn
                .query_row(
                    &format!(
                        "SELECT name FROM pragma_table_info('{table}') WHERE name='label_override_json'"
                    ),
                    [],
                    |row| row.get(0),
                )
                .optional()
                .unwrap_or(None);
            if has_col.is_none() {
                let _ = conn.execute(
                    &format!("ALTER TABLE \"{table}\" ADD COLUMN label_override_json TEXT"),
                    [],
                );
            }
        }

        let saved_revisions = load_saved_revisions(&conn)?;
        Ok(Self {
            conn,
            saved_revisions,
        })
    }

    /// Salva todo o estado atual de "Meus Lugares" atomicamente em uma única transação,
    /// regravando apenas tabelas de feições cuja `revision` tenha mudado.
    pub fn save(&mut self, state: &WorkspaceState) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;

        // Garante que a coluna label_override_json existe em tabelas layer_% antigas.
        let tables: Vec<String> = tx
            .prepare("SELECT table_name FROM gpkg_contents WHERE table_name LIKE 'layer_%'")?
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        for table in &tables {
            let has_col: Option<String> = tx
                .query_row(
                    &format!(
                        "SELECT name FROM pragma_table_info('{table}') WHERE name='label_override_json'"
                    ),
                    [],
                    |row| row.get(0),
                )
                .optional()
                .unwrap_or(None);
            if has_col.is_none() {
                let _ = tx.execute(
                    &format!("ALTER TABLE \"{table}\" ADD COLUMN label_override_json TEXT"),
                    [],
                );
            }
        }

        let existing_tables: HashSet<String> = tables.into_iter().collect();
        let mut active_tables = HashSet::new();
        let mut new_revisions = HashMap::with_capacity(state.layers.len());

        tx.execute("DELETE FROM rm_tree", [])?;
        tx.execute("DELETE FROM rm_style", [])?;
        tx.execute("DELETE FROM rm_links", [])?;
        tx.execute("DELETE FROM rm_layer_visuals", [])?;

        for (&layer_id, layer) in &state.layers {
            let table = layer_table_name(layer_id);
            active_tables.insert(table.clone());
            save_layer_metadata(&tx, layer)?;
            new_revisions.insert(layer_id, layer.revision);

            let needs_feature_write = !existing_tables.contains(&table)
                || self.saved_revisions.get(&layer_id) != Some(&layer.revision);
            if needs_feature_write {
                save_layer_features(&tx, &table, layer)?;
                save_layer_assets(&tx, layer)?;
            }
        }

        for old_table in existing_tables {
            if !active_tables.contains(&old_table) {
                drop_layer_table(&tx, &old_table)?;
            }
        }
        for old_id in self.saved_revisions.keys() {
            if !state.layers.contains_key(old_id) {
                tx.execute(
                    "DELETE FROM rm_assets WHERE layer_id = ?1",
                    params![old_id.to_string()],
                )?;
            }
        }

        save_tree_children(&tx, state, None, &state.root_children)?;
        tx.commit()?;
        self.saved_revisions = new_revisions;
        Ok(())
    }

    /// Carrega "Meus Lugares" do banco `GeoPackage`.
    pub fn load(&self) -> Result<WorkspaceState, StoreError> {
        let mut layers = HashMap::new();

        let style_map = load_styles(&self.conn)?;
        let source_map = load_links(&self.conn)?;
        let visuals_map = load_layer_visuals(&self.conn)?;

        let mut tree_stmt = self.conn.prepare(
            "SELECT node_id, parent_id, kind, name, visible, expanded, layer_id
             FROM rm_tree
             ORDER BY COALESCE(parent_id, ''), sort_order ASC",
        )?;

        let rows = tree_stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)? != 0,
                row.get::<_, i64>(5)? != 0,
                row.get::<_, Option<String>>(6)?,
            ))
        })?;

        let mut state = WorkspaceState::default();
        let mut pending_links: Vec<(Option<NodeId>, NodeId)> = Vec::new();

        for row in rows {
            let (nid_s, pid_s, kind, name, visible, expanded, lid_s) = row?;
            let Some(node_id) = NodeId::parse_str(&nid_s) else {
                continue;
            };
            let parent = pid_s.as_deref().and_then(NodeId::parse_str);

            if kind == "folder" {
                state.nodes.insert(
                    node_id,
                    TreeNode {
                        id: node_id,
                        parent,
                        kind: TreeNodeKind::Folder(Folder {
                            id: node_id,
                            name,
                            visible,
                            expanded,
                            children: Vec::new(),
                        }),
                    },
                );
                pending_links.push((parent, node_id));
            } else if kind == "layer"
                && let Some(layer_id) = lid_s.as_deref().and_then(LayerId::parse_str)
            {
                let layer = build_loaded_layer(
                    &self.conn,
                    layer_id,
                    name,
                    visible,
                    &style_map,
                    &source_map,
                    &visuals_map,
                )?;
                layers.insert(layer_id, layer);
                state.nodes.insert(
                    node_id,
                    TreeNode {
                        id: node_id,
                        parent,
                        kind: TreeNodeKind::Layer(layer_id),
                    },
                );
                pending_links.push((parent, node_id));
            }
        }

        state.layers = layers;
        for (parent, child) in pending_links {
            match parent {
                None => state.root_children.push(child),
                Some(pid) => {
                    if let Some(TreeNode {
                        kind: TreeNodeKind::Folder(folder),
                        ..
                    }) = state.nodes.get_mut(&pid)
                    {
                        folder.children.push(child);
                    }
                }
            }
        }

        Ok(state)
    }
}

fn build_loaded_layer(
    conn: &Connection,
    layer_id: LayerId,
    name: String,
    visible: bool,
    style_map: &HashMap<LayerId, (f32, LayerStyle, u64)>,
    source_map: &HashMap<LayerId, LayerSource>,
    visuals_map: &HashMap<LayerId, (Symbology, LabelConfig)>,
) -> Result<VectorLayer, StoreError> {
    let (opacity, style, revision) =
        style_map
            .get(&layer_id)
            .copied()
            .unwrap_or((1.0, LayerStyle::default(), 1));
    let source = source_map.get(&layer_id).cloned().unwrap_or_default();
    let (symbology, labeling) = visuals_map.get(&layer_id).cloned().unwrap_or_default();
    let mut features = load_layer_features(conn, layer_id)?;
    let assets = load_layer_assets(conn, layer_id)?;
    for feat in &mut features {
        if let Some(href) = assets.feature_icons.get(&feat.id) {
            feat.icon_href = Some(href.clone());
        }
    }

    Ok(VectorLayer {
        id: layer_id,
        name,
        visible,
        opacity,
        style,
        symbology,
        labeling,
        source,
        features,
        embedded_icons: assets.embedded_icons,
        ground_overlays: assets.ground_overlays,
        revision: revision.max(1),
    })
}

fn seed_spatial_ref_sys(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        "INSERT OR IGNORE INTO gpkg_spatial_ref_sys
         (srs_name, srs_id, organization, organization_coordsys_id, definition, description) VALUES
         ('WGS 84 geodetic', 4326, 'EPSG', 4326,
          'GEOGCS[\"WGS 84\",DATUM[\"WGS_1984\",SPHEROID[\"WGS 84\",6378137,298.257223563]],PRIMEM[\"Greenwich\",0],UNIT[\"degree\",0.0174532925199433]]',
          'longitude/latitude coordinates in decimal degrees on the WGS 84 spheroid'),
         ('WGS 84 / Pseudo-Mercator', 3857, 'EPSG', 3857, 'PROJCS[\"WGS 84 / Pseudo-Mercator\"]', 'Web Mercator'),
         ('Undefined geographic SRS', 0, 'NONE', 0, 'undefined', 'undefined geographic'),
         ('Undefined cartesian SRS', -1, 'NONE', -1, 'undefined', 'undefined cartesian');",
    )
}

fn layer_table_name(layer_id: LayerId) -> String {
    format!("layer_{}", layer_id.simple_hex())
}

#[allow(dead_code)]
fn existing_layer_tables(tx: &Transaction<'_>) -> Result<Vec<String>, rusqlite::Error> {
    let mut stmt =
        tx.prepare("SELECT table_name FROM gpkg_contents WHERE table_name LIKE 'layer_%'")?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
    rows.collect()
}

fn drop_layer_table(tx: &Transaction<'_>, table: &str) -> Result<(), rusqlite::Error> {
    let rtree = format!("rtree_{table}_geom");
    tx.execute_batch(&format!(
        "DROP TABLE IF EXISTS \"{rtree}\";
         DROP TABLE IF EXISTS \"{table}\";"
    ))?;
    tx.execute(
        "DELETE FROM gpkg_geometry_columns WHERE table_name = ?1",
        params![table],
    )?;
    tx.execute(
        "DELETE FROM gpkg_contents WHERE table_name = ?1",
        params![table],
    )?;
    Ok(())
}

#[allow(clippy::cast_possible_wrap)]
fn save_layer_metadata(tx: &Transaction<'_>, layer: &VectorLayer) -> Result<(), StoreError> {
    let style_json = serde_json::to_string(&layer.style)?;
    tx.execute(
        "INSERT INTO rm_style (layer_id, opacity, style_json, revision) VALUES (?1, ?2, ?3, ?4)",
        params![
            layer.id.to_string(),
            f64::from(layer.opacity),
            style_json,
            layer.revision as i64
        ],
    )?;

    let source_json = serde_json::to_string(&layer.source)?;
    tx.execute(
        "INSERT INTO rm_links (layer_id, source_json) VALUES (?1, ?2)",
        params![layer.id.to_string(), source_json],
    )?;

    let symbology_json = serde_json::to_string(&layer.symbology)?;
    let labeling_json = serde_json::to_string(&layer.labeling)?;
    tx.execute(
        "INSERT INTO rm_layer_visuals (layer_id, symbology_json, labeling_json) VALUES (?1, ?2, ?3)",
        params![layer.id.to_string(), symbology_json, labeling_json],
    )?;
    Ok(())
}

fn save_layer_features(
    tx: &Transaction<'_>,
    table: &str,
    layer: &VectorLayer,
) -> Result<(), StoreError> {
    let rtree = format!("rtree_{table}_geom");
    tx.execute_batch(&format!(
        "DROP TABLE IF EXISTS \"{rtree}\";
         DROP TABLE IF EXISTS \"{table}\";
         CREATE TABLE \"{table}\" (
             fid INTEGER PRIMARY KEY AUTOINCREMENT,
             feature_id TEXT UNIQUE NOT NULL,
             name TEXT NOT NULL,
             description TEXT NOT NULL,
             geom BLOB NOT NULL,
             attributes_json TEXT NOT NULL,
             style_override_json TEXT,
             label_override_json TEXT
         );"
    ))?;

    let has_rtree = tx
        .execute_batch(&format!(
            "CREATE VIRTUAL TABLE \"{rtree}\" USING rtree(id, minx, maxx, miny, maxy);"
        ))
        .is_ok();

    let mut ins_feat = tx.prepare(&format!(
        "INSERT INTO \"{table}\" (feature_id, name, description, geom, attributes_json, style_override_json, label_override_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)"
    ))?;

    let mut ins_rtree = if has_rtree {
        Some(tx.prepare(&format!(
            "INSERT INTO \"{rtree}\" (id, minx, maxx, miny, maxy) VALUES (?1, ?2, ?3, ?4, ?5)"
        ))?)
    } else {
        None
    };

    for feat in &layer.features {
        let gpb = encode_gpkg_geometry(&feat.geometry);
        let attrs_json = serde_json::to_string(&feat.attributes)?;
        let style_json = feat
            .style_override
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let label_json = feat
            .label_override
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        ins_feat.execute(params![
            feat.id.to_string(),
            feat.name,
            feat.description,
            gpb,
            attrs_json,
            style_json,
            label_json
        ])?;
        let fid = tx.last_insert_rowid();
        if let (Some(rt), Some([min_x, max_x, min_y, max_y])) =
            (&mut ins_rtree, geometry_bbox(&feat.geometry))
        {
            rt.execute(params![fid, min_x, max_x, min_y, max_y])?;
        }
    }

    let bounds = layer.bounds_wgs84();
    let geom_type_name = match layer.geometry_kind() {
        GeometryKind::Point => "POINT",
        GeometryKind::Line => "LINESTRING",
        GeometryKind::Polygon => "POLYGON",
        GeometryKind::Mixed => "GEOMETRY",
    };

    tx.execute(
        "INSERT OR REPLACE INTO gpkg_contents
         (table_name, data_type, identifier, description, min_x, min_y, max_x, max_y, srs_id)
         VALUES (?1, 'features', ?2, '', ?3, ?4, ?5, ?6, 4326)",
        params![
            table,
            layer.id.to_string(),
            bounds.map(|b| b[0]),
            bounds.map(|b| b[1]),
            bounds.map(|b| b[2]),
            bounds.map(|b| b[3]),
        ],
    )?;

    tx.execute(
        "INSERT OR REPLACE INTO gpkg_geometry_columns
         (table_name, column_name, geometry_type_name, srs_id, z, m)
         VALUES (?1, 'geom', ?2, 4326, 0, 0)",
        params![table, geom_type_name],
    )?;

    Ok(())
}

#[allow(clippy::cast_possible_wrap)]
fn save_tree_children(
    tx: &Transaction<'_>,
    state: &WorkspaceState,
    parent: Option<NodeId>,
    children: &[NodeId],
) -> Result<(), StoreError> {
    let parent_str = parent.map(|p| p.to_string());
    for (order, &node_id) in children.iter().enumerate() {
        let Some(node) = state.nodes.get(&node_id) else {
            continue;
        };
        match &node.kind {
            TreeNodeKind::Folder(folder) => {
                tx.execute(
                    "INSERT INTO rm_tree (node_id, parent_id, sort_order, kind, name, visible, expanded, layer_id)
                     VALUES (?1, ?2, ?3, 'folder', ?4, ?5, ?6, NULL)",
                    params![
                        node_id.to_string(),
                        parent_str,
                        order as i64,
                        folder.name,
                        i64::from(folder.visible),
                        i64::from(folder.expanded),
                    ],
                )?;
                save_tree_children(tx, state, Some(node_id), &folder.children)?;
            }
            TreeNodeKind::Layer(layer_id) => {
                let Some(layer) = state.layers.get(layer_id) else {
                    continue;
                };
                tx.execute(
                    "INSERT INTO rm_tree (node_id, parent_id, sort_order, kind, name, visible, expanded, layer_id)
                     VALUES (?1, ?2, ?3, 'layer', ?4, ?5, 0, ?6)",
                    params![
                        node_id.to_string(),
                        parent_str,
                        order as i64,
                        layer.name,
                        i64::from(layer.visible),
                        layer_id.to_string(),
                    ],
                )?;
            }
        }
    }
    Ok(())
}

#[allow(clippy::cast_possible_truncation)]
fn load_styles(conn: &Connection) -> Result<HashMap<LayerId, (f32, LayerStyle, u64)>, StoreError> {
    let mut stmt = conn.prepare("SELECT layer_id, opacity, style_json, revision FROM rm_style")?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, f64>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, i64>(3)?,
        ))
    })?;

    let mut out = HashMap::new();
    for row in rows {
        let (lid_s, opacity, style_json, rev) = row?;
        if let Some(lid) = LayerId::parse_str(&lid_s) {
            let style: LayerStyle = serde_json::from_str(&style_json)?;
            out.insert(lid, (opacity as f32, style, rev.max(1).cast_unsigned()));
        }
    }
    Ok(out)
}

#[derive(serde::Serialize, serde::Deserialize)]
struct OverlayMeta {
    name: String,
    description: String,
    north: f64,
    south: f64,
    east: f64,
    west: f64,
    rotation_deg: f64,
    href: String,
    opacity: f32,
}

#[derive(Default)]
struct LoadedAssets {
    embedded_icons: BTreeMap<String, Vec<u8>>,
    ground_overlays: Vec<GroundOverlay>,
    feature_icons: HashMap<FeatureId, String>,
}

fn load_saved_revisions(conn: &Connection) -> Result<HashMap<LayerId, u64>, StoreError> {
    let mut stmt = conn.prepare("SELECT layer_id, revision FROM rm_style")?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
    })?;
    let mut out = HashMap::new();
    for row in rows {
        let (lid_s, rev) = row?;
        if let Some(lid) = LayerId::parse_str(&lid_s) {
            out.insert(lid, rev.max(1).cast_unsigned());
        }
    }
    Ok(out)
}

fn save_layer_assets(tx: &Transaction<'_>, layer: &VectorLayer) -> Result<(), StoreError> {
    let lid_str = layer.id.to_string();
    tx.execute(
        "DELETE FROM rm_assets WHERE layer_id = ?1",
        params![lid_str],
    )?;

    if layer.embedded_icons.is_empty()
        && layer.ground_overlays.is_empty()
        && layer.features.iter().all(|f| f.icon_href.is_none())
    {
        return Ok(());
    }

    let mut stmt = tx.prepare(
        "INSERT INTO rm_assets (layer_id, kind, asset_key, meta_json, data) VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;

    for (href, bytes) in &layer.embedded_icons {
        stmt.execute(params![lid_str, "icon", href, "{}", bytes])?;
    }

    for (idx, ov) in layer.ground_overlays.iter().enumerate() {
        let meta = OverlayMeta {
            name: ov.name.clone(),
            description: ov.description.clone(),
            north: ov.north,
            south: ov.south,
            east: ov.east,
            west: ov.west,
            rotation_deg: ov.rotation_deg,
            href: ov.href.clone(),
            opacity: ov.opacity,
        };
        let meta_json = serde_json::to_string(&meta)?;
        stmt.execute(params![
            lid_str,
            "overlay",
            format!("{idx:06}"),
            meta_json,
            ov.image_bytes.as_deref(),
        ])?;
    }

    for feat in &layer.features {
        if let Some(href) = &feat.icon_href {
            stmt.execute(params![
                lid_str,
                "feature_icon",
                feat.id.to_string(),
                href,
                Option::<&[u8]>::None,
            ])?;
        }
    }
    Ok(())
}

fn load_layer_assets(conn: &Connection, layer_id: LayerId) -> Result<LoadedAssets, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT kind, asset_key, meta_json, data
         FROM rm_assets
         WHERE layer_id = ?1
         ORDER BY kind ASC, asset_key ASC",
    )?;
    let rows = stmt.query_map(params![layer_id.to_string()], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, Option<Vec<u8>>>(3)?,
        ))
    })?;

    let mut out = LoadedAssets::default();
    for row in rows {
        let (kind, key, meta_json, data) = row?;
        match kind.as_str() {
            "icon" => {
                if let Some(bytes) = data {
                    out.embedded_icons.insert(key, bytes);
                }
            }
            "overlay" => {
                let meta: OverlayMeta = serde_json::from_str(&meta_json)?;
                out.ground_overlays.push(GroundOverlay {
                    name: meta.name,
                    description: meta.description,
                    north: meta.north,
                    south: meta.south,
                    east: meta.east,
                    west: meta.west,
                    rotation_deg: meta.rotation_deg,
                    href: meta.href,
                    opacity: meta.opacity,
                    image_bytes: data,
                });
            }
            "feature_icon" => {
                if let Some(fid) = FeatureId::parse_str(&key) {
                    out.feature_icons.insert(fid, meta_json);
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

fn load_links(conn: &Connection) -> Result<HashMap<LayerId, LayerSource>, StoreError> {
    let mut stmt = conn.prepare("SELECT layer_id, source_json FROM rm_links")?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut out = HashMap::new();
    for row in rows {
        let (lid_s, src_json) = row?;
        if let Some(lid) = LayerId::parse_str(&lid_s) {
            let src: LayerSource = serde_json::from_str(&src_json)?;
            out.insert(lid, src);
        }
    }
    Ok(out)
}

fn load_layer_visuals(
    conn: &Connection,
) -> Result<HashMap<LayerId, (Symbology, LabelConfig)>, StoreError> {
    let exists: Option<String> = conn
        .query_row(
            "SELECT name FROM sqlite_master WHERE type='table' AND name='rm_layer_visuals'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    if exists.is_none() {
        return Ok(HashMap::new());
    }

    let mut stmt =
        conn.prepare("SELECT layer_id, symbology_json, labeling_json FROM rm_layer_visuals")?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
        ))
    })?;
    let mut out = HashMap::new();
    for row in rows {
        let (lid_s, sym_json, lbl_json) = row?;
        if let Some(lid) = LayerId::parse_str(&lid_s) {
            let sym: Symbology = serde_json::from_str(&sym_json)?;
            let lbl: LabelConfig = serde_json::from_str(&lbl_json)?;
            out.insert(lid, (sym, lbl));
        }
    }
    Ok(out)
}

fn load_layer_features(conn: &Connection, layer_id: LayerId) -> Result<Vec<Feature>, StoreError> {
    let table = layer_table_name(layer_id);
    let exists: Option<String> = conn
        .query_row(
            "SELECT name FROM sqlite_master WHERE type='table' AND name=?1",
            params![table],
            |row| row.get(0),
        )
        .optional()?;
    if exists.is_none() {
        return Ok(Vec::new());
    }

    let mut stmt = conn.prepare(&format!(
        "SELECT feature_id, name, description, geom, attributes_json, style_override_json, label_override_json
         FROM \"{table}\" ORDER BY fid ASC"
    ))?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, Vec<u8>>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, Option<String>>(5)?,
            row.get::<_, Option<String>>(6)?,
        ))
    })?;

    let mut features = Vec::new();
    for row in rows {
        let (fid_s, name, description, geom_bytes, attrs_json, style_json, label_json) = row?;
        let id = FeatureId::parse_str(&fid_s).unwrap_or_default();
        let geometry = decode_gpkg_geometry(&geom_bytes)?;
        let attributes: BTreeMap<String, AttrValue> = serde_json::from_str(&attrs_json)?;
        let style_override: Option<LayerStyle> = style_json
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?;
        let label_override: Option<FeatureLabelOverride> = label_json
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?;
        features.push(Feature {
            id,
            name,
            description,
            geometry,
            attributes,
            style_override,
            icon_href: None,
            label_override,
        });
    }
    Ok(features)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rm_core::{CommandHistory, WorkspaceCommand};

    #[test]
    fn salva_e_reabre_geopackage_com_pastas_estilos_e_feicoes() {
        let dir = std::env::temp_dir().join("rustmaps_test_store");
        let _ = fs::remove_dir_all(&dir);
        let db_path = dir.join("meus_lugares.gpkg");

        let mut state = WorkspaceState::default();
        let mut history = CommandHistory::default();

        let folder_id = NodeId::new();
        let layer_node = NodeId::new();
        let mut layer = WorkspaceState::create_sample_layer("Brasília", 2);
        layer.opacity = 0.75;
        let layer_id = layer.id;

        history.execute(
            WorkspaceCommand::CreateFolder {
                node_id: folder_id,
                parent: None,
                index: 0,
                name: "Projetos".to_owned(),
            },
            &mut state,
        );
        history.execute(
            WorkspaceCommand::CreateLayer {
                node_id: layer_node,
                parent: Some(folder_id),
                index: 0,
                layer,
            },
            &mut state,
        );

        {
            let mut store = PlacesStore::open(&db_path).expect("abrir gpkg");
            store.save(&state).expect("salvar gpkg");
        }

        // Verifica metadados padrão GeoPackage e recarregamento completo.
        let conn = Connection::open(&db_path).expect("inspecionar");
        let app_id: u32 = conn
            .query_row("PRAGMA application_id", [], |r| r.get(0))
            .expect("app_id");
        assert_eq!(app_id, GPKG_APP_ID);
        let contents_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM gpkg_contents", [], |r| r.get(0))
            .expect("contents");
        assert_eq!(contents_count, 1);

        let reopened = PlacesStore::open(&db_path).expect("reabrir");
        let loaded = reopened.load().expect("carregar");
        assert_eq!(loaded.root_children, state.root_children);
        assert_eq!(loaded.nodes.len(), state.nodes.len());
        let loaded_layer = loaded.layers.get(&layer_id).expect("camada presente");
        assert_eq!(loaded_layer.name, "Brasília");
        assert!((loaded_layer.opacity - 0.75).abs() < 1e-5);
        assert_eq!(loaded_layer.features.len(), 3);

        drop(conn);
        drop(reopened);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn preserva_icones_overlays_e_salvamento_incremental() {
        let dir = std::env::temp_dir().join("rustmaps_test_store_assets");
        let _ = fs::remove_dir_all(&dir);
        let db_path = dir.join("meus_lugares.gpkg");

        let mut state = WorkspaceState::default();
        let mut history = CommandHistory::default();

        let node_id = NodeId::new();
        let mut layer = WorkspaceState::create_sample_layer("KMZ", 0);
        layer.features[0].icon_href = Some("files/pin.png".to_owned());
        layer
            .embedded_icons
            .insert("files/pin.png".to_owned(), vec![137, 80, 78, 71]);
        layer.ground_overlays.push(GroundOverlay {
            name: "Carta".to_owned(),
            description: "Overlay".to_owned(),
            north: -15.0,
            south: -16.0,
            east: -47.0,
            west: -48.0,
            rotation_deg: 0.0,
            href: "files/carta.png".to_owned(),
            opacity: 0.8,
            image_bytes: Some(vec![1, 2, 3, 4]),
        });
        let layer_id = layer.id;

        history.execute(
            WorkspaceCommand::CreateLayer {
                node_id,
                parent: None,
                index: 0,
                layer,
            },
            &mut state,
        );

        let mut store = PlacesStore::open(&db_path).expect("abrir");
        store.save(&state).expect("salvar 1");

        // Renomear sem mudar a revisão das geometrias deve preservar tudo no salvamento incremental.
        history.execute(
            WorkspaceCommand::RenameNode {
                node_id,
                old_name: "KMZ".to_owned(),
                new_name: "KMZ Renomeado".to_owned(),
            },
            &mut state,
        );
        store.save(&state).expect("salvar 2 incremental");
        drop(store);

        let reopened = PlacesStore::open(&db_path).expect("reabrir");
        let loaded = reopened.load().expect("carregar");
        let loaded_layer = loaded.layers.get(&layer_id).expect("camada");
        assert_eq!(loaded_layer.name, "KMZ Renomeado");
        assert_eq!(
            loaded_layer.features[0].icon_href.as_deref(),
            Some("files/pin.png")
        );
        assert_eq!(
            loaded_layer.embedded_icons.get("files/pin.png"),
            Some(&vec![137, 80, 78, 71])
        );
        assert_eq!(loaded_layer.ground_overlays.len(), 1);
        assert_eq!(
            loaded_layer.ground_overlays[0].image_bytes,
            Some(vec![1, 2, 3, 4])
        );

        drop(reopened);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn preserva_simbologia_e_rotulos_e_compatibilidade_legado() {
        use rm_core::{
            ClassificationMethod, ColorRamp, ColorRgba, classify_categorized, classify_graduated,
        };

        let mut store = PlacesStore::open_in_memory().expect("abrir memoria");
        let mut state = WorkspaceState::default();
        let mut history = CommandHistory::default();

        let n1 = NodeId::new();
        let mut layer1 = WorkspaceState::create_sample_layer("Categorizada", 0);
        let rules = classify_categorized(&layer1, "tipo");
        layer1.symbology = Symbology::Categorized {
            field: "tipo".to_owned(),
            categories: rules,
            default_style: layer1.style,
        };
        layer1.labeling = LabelConfig {
            enabled: true,
            field: "tipo".to_owned(),
            font_size_px: 13.5,
            text_color: ColorRgba::from_rgb(10, 20, 30),
            halo_color: ColorRgba::from_rgba(255, 255, 255, 200),
            min_zoom: 8.0,
        };
        let id1 = layer1.id;

        let n2 = NodeId::new();
        let mut layer2 = WorkspaceState::create_sample_layer("Graduada", 1);
        let classes = classify_graduated(
            &layer2,
            "area_ha",
            ClassificationMethod::EqualInterval,
            2,
            ColorRamp::Viridis,
            layer2.style,
        );
        layer2.symbology = Symbology::Graduated {
            field: "area_ha".to_owned(),
            method: ClassificationMethod::EqualInterval,
            ramp: ColorRamp::Viridis,
            classes,
            default_style: layer2.style,
        };
        let id2 = layer2.id;

        history.execute(
            WorkspaceCommand::CreateLayer {
                node_id: n1,
                parent: None,
                index: 0,
                layer: layer1.clone(),
            },
            &mut state,
        );
        history.execute(
            WorkspaceCommand::CreateLayer {
                node_id: n2,
                parent: None,
                index: 1,
                layer: layer2.clone(),
            },
            &mut state,
        );

        store.save(&state).expect("salvar");
        let loaded = store.load().expect("carregar");

        let l1 = loaded.layers.get(&id1).expect("layer1");
        assert_eq!(l1.symbology, layer1.symbology);
        assert_eq!(l1.labeling, layer1.labeling);

        let l2 = loaded.layers.get(&id2).expect("layer2");
        assert_eq!(l2.symbology, layer2.symbology);
        assert_eq!(l2.labeling, LabelConfig::default());

        // Simula banco legado sem a tabela rm_layer_visuals: deve carregar usando Default.
        store
            .conn
            .execute_batch("DROP TABLE rm_layer_visuals;")
            .expect("drop legacy");
        let legacy_loaded = store.load().expect("carregar legado");
        let legacy_l1 = legacy_loaded.layers.get(&id1).expect("legacy layer1");
        assert_eq!(legacy_l1.symbology, Symbology::Single);
        assert_eq!(legacy_l1.labeling, LabelConfig::default());
    }

    #[test]
    fn persiste_renomeacao_exclusao_e_agrupamento_em_pasta() {
        let mut store = PlacesStore::open_in_memory().expect("abrir memoria");
        let mut state = WorkspaceState::default();
        let mut history = CommandHistory::default();

        let n1 = NodeId::new();
        let l1 = WorkspaceState::create_sample_layer("Original 1", 0);
        let id1 = l1.id;
        let n2 = NodeId::new();
        let l2 = WorkspaceState::create_sample_layer("Original 2", 1);
        let id2 = l2.id;
        let n3 = NodeId::new();
        let l3 = WorkspaceState::create_sample_layer("Para Excluir", 2);
        let id3 = l3.id;

        assert!(history.execute(
            WorkspaceCommand::CreateLayer {
                node_id: n1,
                parent: None,
                index: 0,
                layer: l1,
            },
            &mut state,
        ));
        assert!(history.execute(
            WorkspaceCommand::CreateLayer {
                node_id: n2,
                parent: None,
                index: 1,
                layer: l2,
            },
            &mut state,
        ));
        assert!(history.execute(
            WorkspaceCommand::CreateLayer {
                node_id: n3,
                parent: None,
                index: 2,
                layer: l3,
            },
            &mut state,
        ));

        assert!(history.execute(
            WorkspaceCommand::RenameNode {
                node_id: n1,
                old_name: "Original 1".to_owned(),
                new_name: "Fazenda Norte".to_owned(),
            },
            &mut state,
        ));

        let folder_id = NodeId::new();
        let group_cmd =
            WorkspaceCommand::group_nodes_in_folder(&state, n2, n1, folder_id, "Talhões")
                .expect("agrupar em pasta");
        assert!(history.execute(group_cmd, &mut state));

        let snap = WorkspaceCommand::snapshot_subtree(&state, n3).expect("snapshot");
        assert!(history.execute(WorkspaceCommand::DeleteNode { snapshot: snap }, &mut state));
        assert!(history.take_dirty());

        store.save(&state).expect("salvar estado");
        let loaded = store.load().expect("carregar estado");

        assert_eq!(loaded.root_children, vec![folder_id]);
        match &loaded.nodes[&folder_id].kind {
            TreeNodeKind::Folder(folder) => {
                assert_eq!(folder.name, "Talhões");
                assert!(folder.expanded);
                assert_eq!(folder.children, vec![n1, n2]);
            }
            TreeNodeKind::Layer(_) => panic!("esperava pasta na raiz"),
        }
        assert_eq!(loaded.layers[&id1].name, "Fazenda Norte");
        assert!(loaded.layers.contains_key(&id2));
        assert!(!loaded.layers.contains_key(&id3));
        assert!(!loaded.nodes.contains_key(&n3));
    }

    fn setup_visibility_store() -> (PlacesStore, LayerId, LayerId) {
        use rm_core::{CategoryRule, ClassificationMethod, ColorRamp, GraduatedClass};

        let mut store = PlacesStore::open_in_memory().expect("abrir memoria");
        let mut state = WorkspaceState::default();
        let mut history = CommandHistory::default();

        let mut l1 = WorkspaceState::create_sample_layer("CatVis", 0);
        l1.symbology = Symbology::Categorized {
            field: "tipo".to_owned(),
            categories: vec![
                CategoryRule {
                    value: "Parque".to_owned(),
                    label: "Parque".to_owned(),
                    style: l1.style,
                    visible: false,
                },
                CategoryRule {
                    value: "Eixo".to_owned(),
                    label: "Eixo".to_owned(),
                    style: LayerStyle::preset_for_index(1),
                    visible: true,
                },
            ],
            default_style: l1.style,
        };
        let id1 = l1.id;

        let mut l2 = WorkspaceState::create_sample_layer("GradVis", 1);
        l2.symbology = Symbology::Graduated {
            field: "area_ha".to_owned(),
            method: ClassificationMethod::EqualInterval,
            ramp: ColorRamp::Viridis,
            classes: vec![
                GraduatedClass {
                    min: 0.0,
                    max: 100.0,
                    label: "0 – 100".to_owned(),
                    style: l2.style,
                    visible: false,
                },
                GraduatedClass {
                    min: 100.0,
                    max: 500.0,
                    label: "100 – 500".to_owned(),
                    style: LayerStyle::preset_for_index(2),
                    visible: true,
                },
            ],
            default_style: l2.style,
        };
        let id2 = l2.id;

        for (idx, layer) in [l1, l2].into_iter().enumerate() {
            history.execute(
                WorkspaceCommand::CreateLayer {
                    node_id: NodeId::new(),
                    parent: None,
                    index: idx,
                    layer,
                },
                &mut state,
            );
        }
        store.save(&state).expect("salvar");
        (store, id1, id2)
    }

    #[test]
    fn persiste_visible_false_em_simbologia() {
        let (store, id1, id2) = setup_visibility_store();
        let loaded = store.load().expect("carregar");

        match &loaded.layers[&id1].symbology {
            Symbology::Categorized { categories, .. } => {
                assert!(!categories[0].visible);
                assert!(categories[1].visible);
            }
            _ => panic!("esperava Categorized"),
        }
        match &loaded.layers[&id2].symbology {
            Symbology::Graduated { classes, .. } => {
                assert!(!classes[0].visible);
                assert!(classes[1].visible);
            }
            _ => panic!("esperava Graduated"),
        }
    }

    #[test]
    fn le_simbologia_legada_sem_campo_visible_assumindo_true() {
        let (store, id1, id2) = setup_visibility_store();

        let legacy_cat_json = serde_json::json!({
            "Categorized": {
                "field": "tipo",
                "categories": [{
                    "value": "Parque",
                    "label": "Parque",
                    "style": LayerStyle::default()
                }],
                "default_style": LayerStyle::default()
            }
        })
        .to_string();
        let legacy_grad_json = serde_json::json!({
            "Graduated": {
                "field": "area_ha",
                "method": "EqualInterval",
                "ramp": "Viridis",
                "classes": [{
                    "min": 0.0,
                    "max": 500.0,
                    "label": "0 – 500",
                    "style": LayerStyle::default()
                }],
                "default_style": LayerStyle::default()
            }
        })
        .to_string();

        store
            .conn
            .execute(
                "UPDATE rm_layer_visuals SET symbology_json = ?1 WHERE layer_id = ?2",
                params![legacy_cat_json, id1.to_string()],
            )
            .expect("update legacy cat");
        store
            .conn
            .execute(
                "UPDATE rm_layer_visuals SET symbology_json = ?1 WHERE layer_id = ?2",
                params![legacy_grad_json, id2.to_string()],
            )
            .expect("update legacy grad");

        let loaded_legacy = store.load().expect("carregar legado sem visible");
        match &loaded_legacy.layers[&id1].symbology {
            Symbology::Categorized { categories, .. } => assert!(categories[0].visible),
            _ => panic!("esperava Categorized"),
        }
        match &loaded_legacy.layers[&id2].symbology {
            Symbology::Graduated { classes, .. } => assert!(classes[0].visible),
            _ => panic!("esperava Graduated"),
        }
    }
}
