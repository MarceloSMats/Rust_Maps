# Plano de Implementação — Altitude do Cursor na Barra de Status e Atributos de Coordenadas/Altitude em Novos Marcadores

## Fase 1: Serviço Assíncrono de Elevação Pontual e Indicador na Barra de Status (`rm_app`) [checkpoint: ec77be2]

- [x] Task: Criar o serviço assíncrono de elevação pontual `ElevationService` (`crates/rm_app/src/elevation_service.rs`) (c3a5416)
  - [x] Escrever testes unitários (Red) em `crates/rm_app/src/elevation_service.rs` cobrindo: (a) prioridade estrita de `GeoTIFF` DEM local sobre `Terrarium`; (b) leitura offline a partir de cache `SQLite`/LRU retornando `Unavailable` quando não cacheado (sem requisições HTTP); (c) busca online em servidor HTTP local com `TerrariumProvider`, respeitando *debounce* e coalescência (*latest-wins*) nas consultas do cursor; (d) fila prioritária de consultas para marcadores (`LayerId`, `FeatureId`, `LonLat`) sem descarte por movimentos simultâneos do cursor; (e) formatação PT-BR compacta (`Alt: 760 m`, `Alt: -12 m`, `Alt: …`, `Alt: —`) e texto descritivo da fonte para tooltip.
  - [x] Implementar `crates/rm_app/src/elevation_service.rs` (e registrar o módulo em `crates/rm_app/src/main.rs`) com `ElevationService`, `CursorElevationState`, `ElevationEvent`, cache de `GeoTiffDataset` abertos por lista de DEMs locais, `TerrariumProvider` persistente (`DEFAULT_TERRARIUM_ZOOM = 12`), debounce de rede para o cursor (~150 ms), canal prioritário para marcadores e callback de wakeup (`ctx.request_repaint()`).
  - [x] Refatorar e confirmar `. .\activate.ps1; cargo test -p rm_app elevation_service`.

- [x] Task: Integrar `ElevationService` ao `App` e exibir a altitude do cursor ao lado das coordenadas na barra de status (`crates/rm_app/src/app.rs`, `crates/rm_app/src/strings.rs`) (e041d02)
  - [x] Escrever testes headless (`egui::Context`, chamando `out.textures_delta.clear()`) em `crates/rm_app/src/app.rs` validando: (a) exibição de `Alt: <N> m`, `Alt: …` e `Alt: —` na barra de status ao lado das coordenadas; (b) atualização da altitude ao mover o cursor sobre um DEM local / tile cacheado e respeito ao modo Offline (`manual_offline` e `ConnectivityMode::AutoOffline`); (c) sincronização automática da lista de DEMs locais quando rasters são adicionados, removidos ou alternados como DEM.
  - [x] Centralizar todas as strings PT-BR em `crates/rm_app/src/strings.rs` (`STATUS_ALT_PREFIX`, `STATUS_ALT_LOADING`, `STATUS_ALT_UNAVAILABLE`, `STATUS_ALT_TOOLTIP_*`), conectar `ElevationService` no ciclo de `update()` de `RustMapsApp` (pollando eventos e consultando `cursor_lonlat.unwrap_or(camera.center)`) e renderizar o indicador de altitude ao lado das coordenadas em `draw_status_bar`.
  - [x] Refatorar e confirmar `. .\activate.ps1; cargo test -p rm_app` e `cargo clippy -p rm_app --all-targets -- -D warnings`.

- [x] Task: Phase Verification & Checkpoint (Refer to workflow.md)

## Fase 2: Atributos Automáticos de Coordenadas e Altitude em Novos Marcadores e Edição de Vértices (`rm_core`, `rm_app`) [checkpoint: 7089059]

- [x] Task: Implementar helpers de atributos de marcador, suporte a `CommandHistory::mark_dirty` e precisão de floats na Tabela de Atributos (`rm_core`, `rm_app`) (53b6103)
  - [x] Escrever testes unitários (Red) em `crates/rm_core/src/command.rs` validando `CommandHistory::mark_dirty()`, em `crates/rm_app/src/draw_tools.rs` validando preenchimento de `latitude` (`Float`), `longitude` (`Float`), `utm` (`Text`) e `altitude_m` (`Float` com 1 casa decimal ou `Null`), e em `crates/rm_app/src/attribute_table.rs` validando formatação de `AttrValue::Float` com até 6 casas decimais sem zeros à direita (`-23.55052`, `760.4`, `760`).
  - [x] Adicionar `pub fn mark_dirty(&mut self)` em `crates/rm_core/src/command.rs`; criar constantes e helpers (`ATTR_LATITUDE`, `ATTR_LONGITUDE`, `ATTR_UTM`, `ATTR_ALTITUDE_M`, `populate_placemark_attributes`, `round_altitude_m`) em `crates/rm_app/src/draw_tools.rs`; atualizar `format_attr_value` em `crates/rm_app/src/attribute_table.rs` para `{f:.6}` com remoção de zeros à direita.
  - [x] Refatorar e confirmar `. .\activate.ps1; cargo test -p rm_core` e `cargo test -p rm_app attribute_table`.

- [x] Task: Integrar preenchimento automático, enriquecimento assíncrono de altitude e sincronização ao mover marcador em todos os fluxos (`crates/rm_app/src/draw_tools.rs`, `crates/rm_app/src/app.rs`) (7089059)
  - [x] Escrever testes headless (Red) em `crates/rm_app/src/app.rs` e `crates/rm_app/src/draw_tools.rs` cobrindo: (a) criação de marcador pela ferramenta `ActiveTool::Placemark`, popup de clique direito (*"Criar marcador aqui"*), Conversor de Coordenadas e Pesquisa — todos populando `latitude`, `longitude`, `utm` e `altitude_m`; (b) chegada assíncrona de `ElevationEvent::MarkerReady` preenchendo `altitude_m`, marcando persistência (`persist_places_if_dirty`) e mantendo `Ctrl+Z` desfazendo a criação em um único passo; (c) descarte seguro de resposta assíncrona obsoleta se o marcador tiver sido movido ou excluído; (d) movimentação de marcador via `ActiveTool::EditVertices` atualizando `latitude`, `longitude`, `utm`, disparando nova consulta de `altitude_m` e restaurando geometria + atributos no `Ctrl+Z`.
  - [x] Conectar a coleta de marcadores recém-criados/movidos em `ToolsState::handle_input` (`ActiveTool::Placemark` e `commit_drag_release`) e em `RustMapsApp::create_placemark_at`, consultando a altitude imediatamente quando já conhecida para a coordenada ou enfileirando no `ElevationService` e aplicando `ElevationEvent::MarkerReady` em `App::poll_elevation_events`.
  - [x] Refatorar e confirmar `. .\activate.ps1; cargo test --workspace` e `cargo clippy --workspace --all-targets -- -D warnings`.

- [x] Task: Phase Verification & Checkpoint (Refer to workflow.md)

## Fase 3: Versionamento (`0.11.0-rc.1`), Portões de Qualidade e Orçamento de Release [checkpoint: b8b3140]

- [x] Task: Incrementar versão MINOR (`0.11.0-rc.1`) e validar todos os portões de qualidade e orçamento de release (b8b3140)
  - [x] Atualizar `[workspace.package] version` para `0.11.0-rc.1` em `Cargo.toml` e no fallback de `.github/workflows/release.yml`, sincronizar `wix/main.wxs` para `0.11.0`, registrar as novidades em `CHANGELOG.md` e executar `. .\activate.ps1; cargo update --workspace --offline`.
  - [x] Executar a suíte completa de portões: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo build --release --locked` e `.\scripts\verify-release-budget.ps1 -SkipBuild`.
  - [x] Confirmar aderência integral a todos os critérios de aceite da `spec.md`.

- [x] Task: Phase Verification & Checkpoint (Refer to workflow.md)
