# Plano de Implementação — Snap na Régua, Toggle por Legenda na Simbologia e Progresso de Importação

## Fase 1: Fundações de Domínio, Renderização, Persistência, Exportação e Progresso de I/O (`rm_core`, `rm_render`, `rm_store`, `rm_export`, `rm_io`) [checkpoint: 334c494]

- [x] Task: Adicionar visibilidade por categoria/faixa em `rm_core` e persistência retrocompatível em `rm_store` (8512aae)
  - [x] Escrever testes unitários em `rm_core` cobrindo `CategoryRule.visible` e `GraduatedClass.visible` (padrão `true`, desserialização legada sem o campo), `Symbology::is_feature_visible` / `VectorLayer::is_feature_visible`, e exclusão de feições de classes ocultas no picking (`picking.rs`).
  - [x] Escrever testes em `rm_store` garantindo persistência de `visible` no `.gpkg` e compatibilidade na leitura de `.gpkg` legados sem o campo `visible`.
  - [x] Implementar `#[serde(default = "default_true")] pub visible: bool` em `CategoryRule` e `GraduatedClass`, `is_feature_visible` em `Symbology` / `VectorLayer`, filtro no picking e validar `cargo test -p rm_core -p rm_store`.

- [x] Task: Propagar visibilidade por categoria/faixa na renderização (`rm_render`) e na exportação cartográfica (`rm_export`) (8512aae)
  - [x] Escrever testes unitários em `rm_render` verificando que feições de categorias/faixas ocultas não geram vértices/instâncias de renderização.
  - [x] Escrever testes em `rm_export` verificando que feições ocultas pela simbologia não são desenhadas no mapa exportado e que `build_legend_entries` omite categorias/faixas desligadas.
  - [x] Atualizar `rm_render/src/vector_renderer.rs` e `rm_export/src/layout.rs` para consultar `layer.is_feature_visible(feat)` e filtrar legendas ocultas; validar `cargo test -p rm_render -p rm_export`.

- [x] Task: Adicionar consulta espacial de vértices de polígonos visíveis via R-Tree em `rm_core` (8512aae)
  - [x] Escrever testes unitários em `rm_core` verificando retorno de vértices (anéis externos e furos de `Polygon`/`MultiPolygon`) dentro de um envelope geográfico, ignorando camadas ocultas, classes ocultas pela simbologia e geometrias de ponto/linha.
  - [x] Implementar consulta espacial em `rm_core` utilizando o índice R-Tree existente (`locate_in_envelope_intersecting`) sem varredura linear do workspace; validar `cargo test -p rm_core`.

- [x] Task: Adicionar reporte de progresso lock-free nos importadores vetoriais em `rm_io` (334c494)
  - [x] Escrever testes de integração em `rm_io` verificando progressão monotônica de `0.0` até `1.0` ao importar Shapefile, Shapefile ZIP, GeoPackage, CSV e KML/KMZ.
  - [x] Criar `ImportProgress` (handle leve baseado em `Arc<AtomicU32>` com fração normalizada `0.0..=1.0` e throttling sem alocações por feição) e variantes/opções compatíveis em `shp.rs`, `gpkg.rs`, `csv_io.rs` e `kml.rs`.
  - [x] Validar `cargo test -p rm_io` garantindo 100% de compatibilidade com a API atual e sem regressão de desempenho.

- [x] Task: Phase Verification & Checkpoint (Refer to workflow.md)

## Fase 2: Interface (`rm_app`), Testes Headless e Orçamento de Release [checkpoint: 6ba950d]

- [x] Task: Incluir toggles por legenda na simbologia (`symbology_ui.rs`) e filtrar rótulos (`labels.rs`) (6ba950d)
  - [x] Escrever testes headless em `rm_app` validando alternância de toggle em simbologia Categorizada e Graduada (com Undo/Redo e marcação de `dirty`) e supressão de rótulos para feições de classes ocultas.
  - [x] Adicionar strings PT-BR em `crates/rm_app/src/strings.rs`, checkbox/toggle por linha de legenda em `crates/rm_app/src/symbology_ui.rs` e filtro `layer.is_feature_visible(feat)` em `crates/rm_app/src/labels.rs`.
  - [x] Validar `cargo test -p rm_app`.

- [x] Task: Implementar aderência (snap) de vértices de polígonos na Régua Geodésica (`draw_tools.rs` e `app.rs`) (6ba950d)
  - [x] Escrever testes unitários e headless em `rm_app` validando: captura de vértice de polígono visível dentro de ~14 px nos modos Linha/Polígono/Círculo, supressão ao segurar `Alt`, ausência de snap em camadas/classes ocultas e gravação da coordenada exata do vértice ao clicar.
  - [x] Integrar busca de vértice candidato via R-Tree (`rm_core`) + projeção em tela no `draw_tools.rs` e `app.rs`, renderizando marcador visual de aderência sobre o vértice capturado.
  - [x] Validar `cargo test -p rm_app`.

- [x] Task: Exibir barra de progresso simples ao lado de `"Importando polígonos…"` na barra de status (`app.rs` e `strings.rs`) (6ba950d)
  - [x] Escrever teste headless em `rm_app` validando exibição do texto `"Importando polígonos…"` com `ProgressBar` durante importação ativa, atualização de fração (incluindo múltiplas importações simultâneas) e remoção imediata ao concluir.
  - [x] Atualizar `strings::STATUS_IMPORTING` para `"Importando polígonos…"`, conectar `ImportProgress` nas threads `spawn_import_request` e `spawn_kml_import` (com `ctx.request_repaint()` controlado) e renderizar `egui::ProgressBar` compacta sem contagem numérica na barra de status.
  - [x] Validar `cargo test -p rm_app`.

- [x] Task: Verificação final do workspace e orçamento de release (6ba950d)
  - [x] Executar `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo build --release --locked` e `powershell -ExecutionPolicy Bypass -File .\scripts\verify-release-budget.ps1 -SkipBuild`.
  - [x] Conferir atendimento integral de todos os critérios de aceite da `spec.md`.

- [x] Task: Phase Verification & Checkpoint (Refer to workflow.md)
