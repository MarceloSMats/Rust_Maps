//! Modelo de dados, árvore de camadas/pastas, histórico de comandos e picking do `RustMaps`.

pub mod command;
pub mod ids;
pub mod model;
pub mod picking;
pub mod search;
pub mod style;
pub mod symbology;

pub use command::{CommandHistory, SubtreeSnapshot, WorkspaceCommand};
pub use ids::{FeatureId, LayerId, NodeId};
pub use model::{
    AttrValue, Feature, FeatureLabelOverride, Folder, GeometryKind, GroundOverlay, LayerSource,
    TreeNode, TreeNodeKind, VectorLayer, WorkspaceState,
};
pub use picking::{PickHit, SpatialIndexCache, pick_feature, snap_polygon_vertex};
pub use search::{LocalSearchHit, search_workspace};
pub use style::{ColorRgba, LayerStyle};
pub use symbology::{
    CategoryRule, ClassificationMethod, ColorRamp, GraduatedClass, LABEL_FIELD_NAME, LabelConfig,
    Symbology, classify_categorized, classify_graduated,
};

#[cfg(test)]
mod tests {
    use super::*;
    use rm_crs::LonLat;

    #[test]
    fn arvore_move_protege_ciclo_e_desfaz_exclusao() {
        let mut state = WorkspaceState::default();
        let mut history = CommandHistory::default();

        let folder_a = NodeId::new();
        let folder_b = NodeId::new();
        let layer_node = NodeId::new();
        let sample = WorkspaceState::create_sample_layer("Amostra", 0);
        let sample_id = sample.id;

        assert!(history.execute(
            WorkspaceCommand::CreateFolder {
                node_id: folder_a,
                parent: None,
                index: 0,
                name: "Pasta A".to_owned(),
            },
            &mut state,
        ));
        assert!(history.execute(
            WorkspaceCommand::CreateFolder {
                node_id: folder_b,
                parent: Some(folder_a),
                index: 0,
                name: "Pasta B".to_owned(),
            },
            &mut state,
        ));
        assert!(history.execute(
            WorkspaceCommand::CreateLayer {
                node_id: layer_node,
                parent: Some(folder_b),
                index: 0,
                layer: sample,
            },
            &mut state,
        ));

        // Tentar mover Pasta A para dentro da Pasta B (sua própria filha) deve ser rejeitado.
        assert!(!history.execute(
            WorkspaceCommand::MoveNode {
                node_id: folder_a,
                old_parent: None,
                old_index: 0,
                new_parent: Some(folder_b),
                new_index: 0,
            },
            &mut state,
        ));

        // Excluir Pasta A remove também Pasta B e a camada.
        let snap = WorkspaceCommand::snapshot_subtree(&state, folder_a).expect("snapshot");
        assert!(history.execute(WorkspaceCommand::DeleteNode { snapshot: snap }, &mut state));
        assert!(state.nodes.is_empty());
        assert!(state.layers.is_empty());

        // Desfazer restaura toda a subárvore.
        assert!(history.undo(&mut state));
        assert!(state.nodes.contains_key(&folder_a));
        assert!(state.nodes.contains_key(&folder_b));
        assert!(state.layers.contains_key(&sample_id));
        assert_eq!(state.ordered_visible_layers().len(), 1);
    }

    #[test]
    fn picking_encontra_feicoes_e_respeita_visibilidade() {
        let mut state = WorkspaceState::default();
        let mut history = CommandHistory::default();
        let mut cache = SpatialIndexCache::default();

        let layer_node = NodeId::new();
        let layer = WorkspaceState::create_sample_layer("Brasília", 0);
        let layer_id = layer.id;

        history.execute(
            WorkspaceCommand::CreateLayer {
                node_id: layer_node,
                parent: None,
                index: 0,
                layer,
            },
            &mut state,
        );

        // Clique exatamente sobre o Marco Central (-47.8825, -15.7942).
        let hit_pt = pick_feature(&state, &mut cache, LonLat::new(-47.8825, -15.7942), 13.0)
            .expect("deve acertar o ponto");
        assert_eq!(hit_pt.layer_id, layer_id);

        // Clique dentro do Parque da Cidade (-47.915, -15.803).
        let hit_poly = pick_feature(&state, &mut cache, LonLat::new(-47.915, -15.803), 13.0)
            .expect("deve acertar o polígono");
        assert_eq!(hit_poly.distance_px, 0.0);

        // Ocultando a camada, o picking não retorna nada.
        history.execute(
            WorkspaceCommand::SetNodeVisible {
                node_id: layer_node,
                old_visible: true,
                new_visible: false,
            },
            &mut state,
        );
        assert!(pick_feature(&state, &mut cache, LonLat::new(-47.8825, -15.7942), 13.0).is_none());
    }

    #[test]
    fn import_subtree_aplica_desfaz_refaz_e_calcula_bounds() {
        let mut state = WorkspaceState::default();
        let mut history = CommandHistory::default();

        let folder_id = NodeId::new();
        let layer_node = NodeId::new();
        let layer = WorkspaceState::create_sample_layer("Brasília", 0);
        let layer_id = layer.id;

        let snapshot = SubtreeSnapshot {
            root_id: folder_id,
            parent: None,
            index: 0,
            nodes: vec![
                TreeNode {
                    id: folder_id,
                    parent: None,
                    kind: TreeNodeKind::Folder(Folder {
                        id: folder_id,
                        name: "Importados".to_owned(),
                        visible: true,
                        expanded: true,
                        children: vec![layer_node],
                    }),
                },
                TreeNode {
                    id: layer_node,
                    parent: Some(folder_id),
                    kind: TreeNodeKind::Layer(layer_id),
                },
            ],
            layers: vec![layer],
        };

        assert!(history.execute(WorkspaceCommand::ImportSubtree { snapshot }, &mut state));
        assert_eq!(state.root_children, vec![folder_id]);
        assert!(state.layers.contains_key(&layer_id));
        let bounds = state.subtree_bounds_wgs84(folder_id).expect("bounds");
        assert!(bounds[0] < -47.90 && bounds[2] > -47.87);

        assert!(history.undo(&mut state));
        assert_eq!(state.root_children, [] as [NodeId; 0]);
        assert!(state.layers.is_empty());

        assert!(history.redo(&mut state));
        assert_eq!(state.root_children, vec![folder_id]);
        assert!(state.layers.contains_key(&layer_id));
    }

    #[test]
    fn comandos_edicao_feicao_e_campos_atributo_undo_redo() {
        let mut state = WorkspaceState::default();
        let mut history = CommandHistory::default();

        let layer_node = NodeId::new();
        let layer = WorkspaceState::create_sample_layer("Talhões", 0);
        let layer_id = layer.id;
        assert!(history.execute(
            WorkspaceCommand::CreateLayer {
                node_id: layer_node,
                parent: None,
                index: 0,
                layer,
            },
            &mut state,
        ));

        let initial_rev = state.layers[&layer_id].revision;
        let orig = state.layers[&layer_id].features[0].clone();
        let fid = orig.id;

        // 1. UpdateFeature
        let mut edited = orig.clone();
        edited.name = "Talhão Norte".to_owned();
        edited
            .attributes
            .insert("cultura".to_owned(), AttrValue::Text("Soja".to_owned()));
        assert!(history.execute(
            WorkspaceCommand::UpdateFeature {
                layer_id,
                feature_id: fid,
                before: Box::new(orig.clone()),
                after: Box::new(edited.clone()),
            },
            &mut state,
        ));
        assert_eq!(state.layers[&layer_id].features[0].name, "Talhão Norte");
        assert!(state.layers[&layer_id].revision > initial_rev);
        assert!(history.undo(&mut state));
        assert_eq!(state.layers[&layer_id].features[0].name, orig.name);
        assert!(history.redo(&mut state));
        assert_eq!(state.layers[&layer_id].features[0].name, "Talhão Norte");

        // 2. AddAttributeField e RemoveAttributeField
        let add_cmd = WorkspaceCommand::add_attribute_field(
            &state,
            layer_id,
            "safra",
            AttrValue::Text("2025/2026".to_owned()),
        )
        .expect("add_attribute_field");
        assert!(history.execute(add_cmd, &mut state));
        assert!(
            state.layers[&layer_id]
                .features
                .iter()
                .all(|f| f.attributes.contains_key("safra"))
        );
        assert!(history.undo(&mut state));
        assert!(
            state.layers[&layer_id]
                .features
                .iter()
                .all(|f| !f.attributes.contains_key("safra"))
        );
        assert!(history.redo(&mut state));
        assert!(
            state.layers[&layer_id].features[0]
                .attributes
                .contains_key("safra")
        );

        let rm_cmd =
            WorkspaceCommand::remove_attribute_field(&state, layer_id, "cultura").expect("rm");
        assert!(history.execute(rm_cmd, &mut state));
        assert!(
            !state.layers[&layer_id].features[0]
                .attributes
                .contains_key("cultura")
        );
        assert!(history.undo(&mut state));
        assert_eq!(
            state.layers[&layer_id].features[0]
                .attributes
                .get("cultura"),
            Some(&AttrValue::Text("Soja".to_owned()))
        );

        // 3. DeleteFeature
        let count_before = state.layers[&layer_id].features.len();
        let del_cmd =
            WorkspaceCommand::delete_feature(&state, layer_id, fid).expect("delete_feature");
        assert!(history.execute(del_cmd, &mut state));
        assert_eq!(state.layers[&layer_id].features.len(), count_before - 1);
        assert!(history.undo(&mut state));
        assert_eq!(state.layers[&layer_id].features.len(), count_before);
        assert_eq!(state.layers[&layer_id].features[0].id, fid);
    }

    #[test]
    fn simbologia_categorizada_e_graduada_jenks_quantis_iguais() {
        use geo_types::{Point, Polygon, coord};

        let mut layer = VectorLayer::new_empty("Fazendas", LayerStyle::preset_for_index(0));
        let valores = [1.0, 2.0, 3.0, 20.0, 21.0, 22.0, 100.0, 102.0, 104.0];
        let tipos = [
            "Soja", "Milho", "Soja", "Café", "Milho", "Soja", "Café", "Pasto", "Soja",
        ];
        for (i, (&v, &t)) in valores.iter().zip(tipos.iter()).enumerate() {
            let mut feat = Feature::new(
                format!("Talhão {i}"),
                geo_types::Geometry::Point(Point::new(
                    -47.0 - f64::from(u32::try_from(i).unwrap_or(0)) * 0.01,
                    -15.0,
                )),
            );
            feat.attributes
                .insert("area".to_owned(), AttrValue::Float(v));
            feat.attributes
                .insert("cultura".to_owned(), AttrValue::Text(t.to_owned()));
            layer.features.push(feat);
        }

        assert_eq!(layer.attribute_keys(), vec!["area", "cultura"]);

        // Categorizada
        let rules = classify_categorized(&layer, "cultura");
        assert_eq!(rules.len(), 4);
        assert_eq!(rules[0].value, "Café");
        assert_eq!(rules[1].value, "Milho");
        assert_eq!(rules[2].value, "Pasto");
        assert_eq!(rules[3].value, "Soja");
        layer.symbology = Symbology::Categorized {
            field: "cultura".to_owned(),
            categories: rules.clone(),
            default_style: layer.style,
        };
        assert_eq!(
            layer.resolve_feature_style(&layer.features[0]),
            rules[3].style
        );
        // style_override prevalece
        let mut overridden = layer.features[0].clone();
        let custom = LayerStyle::preset_for_index(5);
        overridden.style_override = Some(custom);
        assert_eq!(layer.resolve_feature_style(&overridden), custom);

        // Jenks (3 grupos naturais bem separados: [1..3], [20..22], [100..104])
        let jenks = classify_graduated(
            &layer,
            "area",
            ClassificationMethod::Jenks,
            3,
            ColorRamp::Viridis,
            layer.style,
        );
        assert_eq!(jenks.len(), 3);
        assert!((jenks[0].min - 1.0).abs() < 1e-9 && (jenks[0].max - 3.0).abs() < 1e-9);
        assert!((jenks[1].min - 20.0).abs() < 1e-9 && (jenks[1].max - 22.0).abs() < 1e-9);
        assert!((jenks[2].min - 100.0).abs() < 1e-9 && (jenks[2].max - 104.0).abs() < 1e-9);
        assert_ne!(jenks[0].style.fill_color, jenks[2].style.fill_color);

        // Quantis (3 classes com 3 elementos cada)
        let quant = classify_graduated(
            &layer,
            "area",
            ClassificationMethod::Quantile,
            3,
            ColorRamp::YlOrRd,
            layer.style,
        );
        assert_eq!(quant.len(), 3);
        assert!((quant[0].min - 1.0).abs() < 1e-9 && (quant[0].max - 20.0).abs() < 1e-9);

        // Intervalos Iguais
        let eq = classify_graduated(
            &layer,
            "area",
            ClassificationMethod::EqualInterval,
            3,
            ColorRamp::Blues,
            layer.style,
        );
        assert_eq!(eq.len(), 3);
        assert!((eq[0].min - 1.0).abs() < 1e-9);
        assert!((eq[2].max - 104.0).abs() < 1e-9);

        // Ancoragem de rótulo em polígono (L-shape não convexo usa ponto interior)
        let poly = Feature::new(
            "L",
            geo_types::Geometry::Polygon(Polygon::new(
                geo_types::LineString::from(vec![
                    coord! { x: 0.0, y: 0.0 },
                    coord! { x: 4.0, y: 0.0 },
                    coord! { x: 4.0, y: 1.0 },
                    coord! { x: 1.0, y: 1.0 },
                    coord! { x: 1.0, y: 4.0 },
                    coord! { x: 0.0, y: 4.0 },
                    coord! { x: 0.0, y: 0.0 },
                ]),
                vec![],
            )),
        );
        let anchor = poly.label_anchor_wgs84().expect("ancora");
        assert!(anchor[0] >= 0.0 && anchor[0] <= 4.0);
        assert!(anchor[1] >= 0.0 && anchor[1] <= 4.0);
    }

    #[test]
    fn busca_local_dobra_acentos_ptbr_e_undo_redo_simbologia_rotulos() {
        let mut state = WorkspaceState::default();
        let mut history = CommandHistory::default();

        let node_id = NodeId::new();
        let mut layer = WorkspaceState::create_sample_layer("Região Sul", 0);
        layer.features[0].name = "Coração de São Paulo".to_owned();
        layer.features[0].attributes.insert(
            "municipio".to_owned(),
            AttrValue::Text("Águas Claras do Iguaçu".to_owned()),
        );
        let layer_id = layer.id;

        assert!(history.execute(
            WorkspaceCommand::CreateLayer {
                node_id,
                parent: None,
                index: 0,
                layer,
            },
            &mut state,
        ));

        let hits_name = search_workspace(&state, "coracao sao paulo", 10);
        assert_eq!(hits_name.len(), 1);
        assert_eq!(hits_name[0].feature_name, "Coração de São Paulo");

        let hits_attr = search_workspace(&state, "aguas claras iguacu", 10);
        assert_eq!(hits_attr.len(), 1);
        assert!(hits_attr[0].snippet.contains("municipio"));

        // Undo/Redo SetLayerSymbology
        let old_sym = state.layers[&layer_id].symbology.clone();
        let rules = classify_categorized(&state.layers[&layer_id], "tipo");
        let new_sym = Symbology::Categorized {
            field: "tipo".to_owned(),
            categories: rules,
            default_style: state.layers[&layer_id].style,
        };
        let rev_before = state.layers[&layer_id].revision;
        assert!(history.execute(
            WorkspaceCommand::SetLayerSymbology {
                layer_id,
                old: old_sym.clone(),
                new: new_sym.clone(),
            },
            &mut state,
        ));
        assert_eq!(state.layers[&layer_id].symbology, new_sym);
        assert!(state.layers[&layer_id].revision > rev_before);
        assert!(history.undo(&mut state));
        assert_eq!(state.layers[&layer_id].symbology, old_sym);
        assert!(history.redo(&mut state));
        assert_eq!(state.layers[&layer_id].symbology, new_sym);

        // Undo/Redo SetLayerLabeling
        let old_lbl = state.layers[&layer_id].labeling.clone();
        let new_lbl = LabelConfig {
            enabled: true,
            field: LABEL_FIELD_NAME.to_owned(),
            font_size_px: 14.0,
            ..LabelConfig::default()
        };
        assert!(history.execute(
            WorkspaceCommand::SetLayerLabeling {
                layer_id,
                old: old_lbl.clone(),
                new: new_lbl.clone(),
            },
            &mut state,
        ));
        assert!(state.layers[&layer_id].labeling.enabled);
        assert!(history.undo(&mut state));
        assert_eq!(state.layers[&layer_id].labeling, old_lbl);
        assert!(history.redo(&mut state));
        assert_eq!(state.layers[&layer_id].labeling, new_lbl);
    }

    #[test]
    fn estimativa_memoria_e_poda_rtree() {
        use geo_types::Point;
        use rm_crs::LonLat;

        let mut state = WorkspaceState::default();
        let mut layer = VectorLayer::new_empty("MemTeste", LayerStyle::preset_for_index(0));
        layer.features.push(Feature::new(
            "Ponto Central",
            geo_types::Geometry::Point(Point::new(-47.8825, -15.7942)),
        ));
        let layer_id = layer.id;
        let node_id = NodeId::new();
        state.layers.insert(layer_id, layer);
        state.nodes.insert(
            node_id,
            TreeNode {
                id: node_id,
                parent: None,
                kind: TreeNodeKind::Layer(layer_id),
            },
        );
        state.root_children.push(node_id);

        assert!(state.estimated_memory_bytes() > 0);
        let mut cache = SpatialIndexCache::default();
        let hit = pick_feature(&state, &mut cache, LonLat::new(-47.8825, -15.7942), 12.0);
        assert!(hit.is_some());
        assert_eq!(cache.cached_layer_count(), 1);
        assert!(cache.estimated_memory_bytes() > 0);

        state.layers.remove(&layer_id);
        state.nodes.remove(&node_id);
        state.root_children.clear();
        let hit_after = pick_feature(&state, &mut cache, LonLat::new(-47.8825, -15.7942), 12.0);
        assert!(hit_after.is_none());
        assert_eq!(cache.cached_layer_count(), 0);
    }

    fn make_test_layer_node(
        state: &mut WorkspaceState,
        history: &mut CommandHistory,
        parent: Option<NodeId>,
        index: usize,
        name: &str,
    ) -> NodeId {
        let nid = NodeId::new();
        let layer = VectorLayer::new_empty(name, LayerStyle::preset_for_index(0));
        assert!(history.execute(
            WorkspaceCommand::CreateLayer {
                node_id: nid,
                parent,
                index,
                layer,
            },
            state,
        ));
        nid
    }

    #[test]
    fn group_nodes_in_folder_na_raiz_preserva_ordem_e_undo_redo() {
        let mut state = WorkspaceState::default();
        let mut history = CommandHistory::default();

        let a = make_test_layer_node(&mut state, &mut history, None, 0, "A");
        let b = make_test_layer_node(&mut state, &mut history, None, 1, "B");
        let c = make_test_layer_node(&mut state, &mut history, None, 2, "C");
        let d = make_test_layer_node(&mut state, &mut history, None, 3, "D");

        let folder_id = NodeId::new();
        let cmd = WorkspaceCommand::group_nodes_in_folder(&state, a, c, folder_id, "Nova pasta")
            .expect("comando valido");
        assert!(history.execute(cmd, &mut state));

        assert_eq!(state.root_children, vec![b, folder_id, d]);
        let folder_node = state.nodes.get(&folder_id).expect("pasta criada");
        assert_eq!(folder_node.parent, None);
        match &folder_node.kind {
            TreeNodeKind::Folder(folder) => {
                assert!(folder.expanded);
                assert_eq!(folder.name, "Nova pasta");
                assert_eq!(folder.children, vec![c, a]);
            }
            TreeNodeKind::Layer(_) => panic!("esperava pasta"),
        }
        assert_eq!(state.nodes[&c].parent, Some(folder_id));
        assert_eq!(state.nodes[&a].parent, Some(folder_id));

        assert!(history.undo(&mut state));
        assert_eq!(state.root_children, vec![a, b, c, d]);
        assert!(!state.nodes.contains_key(&folder_id));
        assert_eq!(state.nodes[&a].parent, None);
        assert_eq!(state.nodes[&c].parent, None);

        assert!(history.redo(&mut state));
        assert_eq!(state.root_children, vec![b, folder_id, d]);
        match &state.nodes[&folder_id].kind {
            TreeNodeKind::Folder(folder) => assert_eq!(folder.children, vec![c, a]),
            TreeNodeKind::Layer(_) => panic!("esperava pasta"),
        }
    }

    #[test]
    fn group_nodes_in_folder_mesmo_pai_arrastando_para_cima() {
        let mut state = WorkspaceState::default();
        let mut history = CommandHistory::default();

        let a = make_test_layer_node(&mut state, &mut history, None, 0, "A");
        let b = make_test_layer_node(&mut state, &mut history, None, 1, "B");
        let c = make_test_layer_node(&mut state, &mut history, None, 2, "C");
        let d = make_test_layer_node(&mut state, &mut history, None, 3, "D");

        let folder_id = NodeId::new();
        let cmd = WorkspaceCommand::group_nodes_in_folder(&state, d, b, folder_id, "Pasta Cima")
            .expect("comando valido");
        assert!(history.execute(cmd, &mut state));

        assert_eq!(state.root_children, vec![a, folder_id, c]);
        match &state.nodes[&folder_id].kind {
            TreeNodeKind::Folder(folder) => assert_eq!(folder.children, vec![b, d]),
            TreeNodeKind::Layer(_) => panic!("esperava pasta"),
        }

        assert!(history.undo(&mut state));
        assert_eq!(state.root_children, vec![a, b, c, d]);
    }

    #[test]
    fn group_nodes_in_folder_de_pais_diferentes_e_undo_redo() {
        let mut state = WorkspaceState::default();
        let mut history = CommandHistory::default();

        let folder_x = NodeId::new();
        assert!(history.execute(
            WorkspaceCommand::CreateFolder {
                node_id: folder_x,
                parent: None,
                index: 0,
                name: "Pasta X".to_owned(),
            },
            &mut state,
        ));
        let x1 = make_test_layer_node(&mut state, &mut history, Some(folder_x), 0, "X1");
        let d = make_test_layer_node(&mut state, &mut history, Some(folder_x), 1, "D");
        let x2 = make_test_layer_node(&mut state, &mut history, Some(folder_x), 2, "X2");
        let a = make_test_layer_node(&mut state, &mut history, None, 1, "A");
        let b = make_test_layer_node(&mut state, &mut history, None, 2, "B");

        let new_folder = NodeId::new();
        let cmd = WorkspaceCommand::group_nodes_in_folder(&state, d, a, new_folder, "Grupo")
            .expect("comando valido");
        assert!(history.execute(cmd, &mut state));

        assert_eq!(state.children_of(Some(folder_x)), &[x1, x2]);
        assert_eq!(state.root_children, vec![folder_x, new_folder, b]);
        assert_eq!(state.children_of(Some(new_folder)), &[a, d]);

        assert!(history.undo(&mut state));
        assert_eq!(state.children_of(Some(folder_x)), &[x1, d, x2]);
        assert_eq!(state.nodes[&d].parent, Some(folder_x));
        assert_eq!(state.root_children, vec![folder_x, a, b]);
        assert_eq!(state.nodes[&a].parent, None);

        assert!(history.redo(&mut state));
        assert_eq!(state.children_of(Some(folder_x)), &[x1, x2]);
        assert_eq!(state.root_children, vec![folder_x, new_folder, b]);
        assert_eq!(state.children_of(Some(new_folder)), &[a, d]);
    }

    #[test]
    fn group_nodes_in_folder_rejeita_autoagrupamento_e_ciclos() {
        let mut state = WorkspaceState::default();
        let mut history = CommandHistory::default();

        let folder_a = NodeId::new();
        assert!(history.execute(
            WorkspaceCommand::CreateFolder {
                node_id: folder_a,
                parent: None,
                index: 0,
                name: "Pasta A".to_owned(),
            },
            &mut state,
        ));
        let layer_in_a =
            make_test_layer_node(&mut state, &mut history, Some(folder_a), 0, "Camada A");

        assert!(
            WorkspaceCommand::group_nodes_in_folder(
                &state,
                layer_in_a,
                layer_in_a,
                NodeId::new(),
                "Invalida"
            )
            .is_none()
        );
        assert!(
            WorkspaceCommand::group_nodes_in_folder(
                &state,
                folder_a,
                layer_in_a,
                NodeId::new(),
                "Ciclo 1"
            )
            .is_none()
        );
        assert!(
            WorkspaceCommand::group_nodes_in_folder(
                &state,
                layer_in_a,
                folder_a,
                NodeId::new(),
                "Ciclo 2"
            )
            .is_none()
        );

        let invalid_cmd = WorkspaceCommand::GroupNodesInFolder {
            folder_id: NodeId::new(),
            folder_name: "Ciclo".to_owned(),
            target_id: layer_in_a,
            target_parent: Some(folder_a),
            target_index: 0,
            dragged_id: folder_a,
            dragged_parent: None,
            dragged_index: 0,
        };
        assert!(!invalid_cmd.apply(&mut state));
        assert_eq!(state.root_children, vec![folder_a]);
        assert_eq!(state.children_of(Some(folder_a)), &[layer_in_a]);

        let other = make_test_layer_node(&mut state, &mut history, None, 1, "Outra");
        let stale_parent_cmd = WorkspaceCommand::GroupNodesInFolder {
            folder_id: NodeId::new(),
            folder_name: "Desatualizado".to_owned(),
            target_id: layer_in_a,
            target_parent: None,
            target_index: 0,
            dragged_id: other,
            dragged_parent: None,
            dragged_index: 1,
        };
        assert!(!stale_parent_cmd.apply(&mut state));
        assert_eq!(state.root_children, vec![folder_a, other]);
        assert_eq!(state.children_of(Some(folder_a)), &[layer_in_a]);
    }

    #[test]
    fn move_node_to_slot_ajusta_indice_para_baixo_e_para_cima_no_mesmo_pai() {
        let mut state = WorkspaceState::default();
        let mut history = CommandHistory::default();

        let a = make_test_layer_node(&mut state, &mut history, None, 0, "A");
        let b = make_test_layer_node(&mut state, &mut history, None, 1, "B");
        let c = make_test_layer_node(&mut state, &mut history, None, 2, "C");

        // No-ops: mover A (indice 0) para slot 0 ou slot 1 nao altera a ordem.
        assert!(WorkspaceCommand::move_node_to_slot(&state, a, None, 0).is_none());
        assert!(WorkspaceCommand::move_node_to_slot(&state, a, None, 1).is_none());

        // Mover A para baixo (slot 2 = entre B e C) -> [B, A, C].
        let cmd_mid =
            WorkspaceCommand::move_node_to_slot(&state, a, None, 2).expect("mover A entre B e C");
        assert!(history.execute(cmd_mid, &mut state));
        assert_eq!(state.root_children, vec![b, a, c]);
        assert!(history.undo(&mut state));
        assert_eq!(state.root_children, vec![a, b, c]);
        assert!(history.redo(&mut state));
        assert_eq!(state.root_children, vec![b, a, c]);
        assert!(history.undo(&mut state));

        // De [A, B, C], mover A para o fim (slot 3 = depois de C) -> [B, C, A].
        let cmd_end =
            WorkspaceCommand::move_node_to_slot(&state, a, None, 3).expect("mover A para o fim");
        assert!(history.execute(cmd_end, &mut state));
        assert_eq!(state.root_children, vec![b, c, a]);
        assert!(history.undo(&mut state));
        assert_eq!(state.root_children, vec![a, b, c]);

        // De [A, B, C], mover C para antes de B (slot 1) -> [A, C, B].
        let cmd_up =
            WorkspaceCommand::move_node_to_slot(&state, c, None, 1).expect("mover C antes de B");
        assert!(history.execute(cmd_up, &mut state));
        assert_eq!(state.root_children, vec![a, c, b]);

        // Prevencao de ciclo com pasta e descendente.
        let folder_id = NodeId::new();
        assert!(history.execute(
            WorkspaceCommand::CreateFolder {
                node_id: folder_id,
                parent: None,
                index: 3,
                name: "Pasta".to_owned(),
            },
            &mut state,
        ));
        let child_folder = NodeId::new();
        assert!(history.execute(
            WorkspaceCommand::CreateFolder {
                node_id: child_folder,
                parent: Some(folder_id),
                index: 0,
                name: "Subpasta".to_owned(),
            },
            &mut state,
        ));
        assert!(
            WorkspaceCommand::move_node_to_slot(&state, folder_id, Some(folder_id), 0).is_none()
        );
        assert!(
            WorkspaceCommand::move_node_to_slot(&state, folder_id, Some(child_folder), 0).is_none()
        );
    }

    #[test]
    fn move_node_para_dentro_de_pasta_recolhida_expande_pasta() {
        let mut state = WorkspaceState::default();
        let mut history = CommandHistory::default();

        let folder_id = NodeId::new();
        assert!(history.execute(
            WorkspaceCommand::CreateFolder {
                node_id: folder_id,
                parent: None,
                index: 0,
                name: "Recolhida".to_owned(),
            },
            &mut state,
        ));
        if let Some(TreeNode {
            kind: TreeNodeKind::Folder(folder),
            ..
        }) = state.nodes.get_mut(&folder_id)
        {
            folder.expanded = false;
        }
        let layer_id = make_test_layer_node(&mut state, &mut history, None, 1, "Camada");

        let cmd = WorkspaceCommand::move_node_to_slot(&state, layer_id, Some(folder_id), 0)
            .expect("mover para pasta recolhida");
        assert!(history.execute(cmd, &mut state));

        match &state.nodes[&folder_id].kind {
            TreeNodeKind::Folder(folder) => {
                assert!(folder.expanded);
                assert_eq!(folder.children, vec![layer_id]);
            }
            TreeNodeKind::Layer(_) => panic!("esperava pasta"),
        }
    }
}
