# Plano de Implementação — Correção de HTTP 403 e Queda para Modo Offline nas Imagens Históricas (Esri Wayback) em Redes Corporativas

## Fase 1: Fallback de `User-Agent` em `HTTP 403`, Normalização HTTPS do Wayback e Diagnóstico de Rede (`rm_tiles`) [checkpoint: cbe2a3c]

- [x] Task: Normalizar URLs `http://` para `https://` nas releases do Wayback (`rm_tiles/src/wayback.rs`) (4451a24)
  - [x] Escrever testes unitários (Red) em `crates/rm_tiles/src/wayback.rs` verificando que `normalize_wayback_tile_url` converte URLs com prefixo `http://` (case-insensitive) para `https://`, mantendo a substituição de `{level}/{row}/{col}` para `{z}/{y}/{x}`.
  - [x] Implementar a normalização `http://` → `https://` em `normalize_wayback_tile_url` (`crates/rm_tiles/src/wayback.rs`).
  - [x] Confirmar passagem com `. .\activate.ps1; cargo test -p rm_tiles wayback`.

- [x] Task: Implementar fallback automático de `User-Agent` (`BrowserCompat`) em `HTTP 403` no `HttpClient` (`reqwest` e `WinHTTP`) (f3186a3)
  - [x] Escrever testes unitários (Red) em `crates/rm_tiles/src/http.rs` usando servidor TCP local cobrindo: (a) servidor que rejeita `RustMaps/...` com `HTTP 403` e aceita `BrowserCompat` retorna `HTTP 200` em 1 retry e memoriza a preferência de sessão (sem retry extra nas requisições seguintes); (b) servidor que retorna `HTTP 403` para ambos `User-Agent` encerra após no máximo 1 retry sem loop; (c) cliente já configurado com `UserAgentPreset::BrowserCompat` não executa retry duplicado; (d) no Windows, validar o override de `User-Agent` também via `HttpBackend::WinHttp`.
  - [x] Adicionar `prefer_browser_ua: Arc<AtomicBool>` em `HttpClient` (`crates/rm_tiles/src/http.rs`), suporte a override de `User-Agent` por requisição em `run_reqwest` e em `WinHttpRequestOpts` (`crates/rm_tiles/src/winhttp.rs`), e retry único automático ao receber `HTTP 403` com `UserAgentPreset::RustMaps`.
  - [x] Refatorar e confirmar `. .\activate.ps1; cargo test -p rm_tiles http` e `cargo clippy -p rm_tiles --all-targets -- -D warnings`.

- [x] Task: Incluir verificação do **Esri Wayback** e diagnóstico de bloqueio parcial em `run_connectivity_diagnostics` (`rm_tiles/src/http.rs`) (45e385f)
  - [x] Escrever testes unitários (Red) em `crates/rm_tiles/src/http.rs` para `build_diagnostic_suggestion` validando: (a) cenário de bloqueio parcial (`Esri Satélite` OK e `Esri Wayback` com `HTTP 403`) sugerindo liberação de `wayback.maptiles.arcgis.com` ou `User-Agent` compatível; (b) cenário onde todos os endpoints retornam `HTTP 403`.
  - [x] Adicionar o endpoint **Esri Wayback (Imagens Históricas)** (`https://wayback.maptiles.arcgis.com/arcgis/rest/services/World_Imagery/WMTS/1.0.0/default028mm/MapServer/tile/10/0/0/0`) em `run_connectivity_diagnostics` e refinar `build_diagnostic_suggestion`.
  - [x] Confirmar passagem com `. .\activate.ps1; cargo test -p rm_tiles`.

- [x] Task: Phase Verification & Checkpoint (Refer to workflow.md)

## Fase 2: Isolamento de `HTTP 403` por Fonte no `TileManager` (`rm_tiles`) [checkpoint: 1fc63e3]

- [x] Task: Separar `HTTP 403` de `NetworkFailure` global e emitir `TileEvent::SourceAccessBlocked` (`rm_tiles/src/manager.rs`) (1fc63e3)
  - [x] Escrever testes unitários (Red) em `crates/rm_tiles/src/manager.rs` com servidores TCP locais cobrindo: (a) 6+ tiles consecutivos com `HTTP 403` em uma fonte (`esri-wayback-10`) **não** colocam o `TileManager` em `ConnectivityMode::AutoOffline` (permanece `Online`), emitem `TileEvent::SourceAccessBlocked { source_id, status: 403, detail }` e `TileEvent::TileUnavailable`; (b) outra fonte saudável solicitada na mesma sessão continua retornando `TileEvent::TileReady` normalmente; (c) falhas reais de transporte/conexão continuam ativando `AutoOffline` após `AUTO_OFFLINE_THRESHOLD`.
  - [x] Introduzir `FetchOutcome::HttpForbidden(String)` em `fetch_once` e `TileEvent::SourceAccessBlocked { source_id: String, status: u16, detail: String }` em `TileEvent` (`crates/rm_tiles/src/manager.rs`, reexportado via `rm_tiles/src/lib.rs`); atualizar `handle_fetch_result` para não incrementar `consecutive_net_failures` em `HttpForbidden`.
  - [x] Refatorar e confirmar `. .\activate.ps1; cargo test -p rm_tiles` e `cargo clippy -p rm_tiles --all-targets -- -D warnings`.

- [x] Task: Phase Verification & Checkpoint (Refer to workflow.md)

## Fase 3: Feedback na Barra Wayback (`rm_app`), Versionamento e Verificação Final [checkpoint: 8eaad4f]

- [x] Task: Integrar aviso de bloqueio `HTTP 403`, tratamento de erro de catálogo e ações rápidas na barra Wayback (`rm_app`) (7cd7ed8)
  - [x] Escrever testes headless (`egui::Context`, limpando `out.textures_delta.clear()`) em `crates/rm_app/src/app.rs` (e `wayback_ui.rs`) validando: (a) recebimento de `TileEvent::SourceAccessBlocked` para a release Wayback ativa exibe o aviso de bloqueio na barra Wayback mantendo `connectivity == ConnectivityMode::Online`, e o aviso é limpo ao receber `TileReady` ou voltar à **Imagem atual**; (b) recebimento de `TileEvent::WaybackCatalogReady { releases: Err(_), .. }` armazena a mensagem de erro, libera nova tentativa (`catalog_requested == false`) e exibe o botão **Tentar novamente**; (c) renderização headless da barra flutuante com erro de bloqueio e botões **Tentar novamente** e **Configurar rede**.
  - [x] Centralizar todas as novas strings PT-BR (e atualizar `SETTINGS_NET_TESTING`) em `crates/rm_app/src/strings.rs`; evoluir `WaybackState` em `crates/rm_app/src/wayback_ui.rs` (`catalog_error`, `blocked_error`, ações de retorno `WaybackBarAction`) e conectar os eventos `SourceAccessBlocked`, `TileReady` e `WaybackCatalogReady` em `crates/rm_app/src/app.rs`.
  - [x] Refatorar e confirmar `. .\activate.ps1; cargo test -p rm_app` e `cargo clippy --workspace --all-targets -- -D warnings`.

- [x] Task: Incrementar versão PATCH e validar todos os portões de qualidade e orçamento de release (8eaad4f)
  - [x] Incrementar a versão PATCH em `Cargo.toml`, sincronizar `wix/main.wxs`, registrar as mudanças em `CHANGELOG.md` e executar `. .\activate.ps1; cargo update --workspace --offline`.
  - [x] Executar suíte completa de verificação: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo build --release --locked` e `.\scripts\verify-release-budget.ps1 -SkipBuild`.
  - [x] Validar aderência completa a todos os critérios de aceite da `spec.md`.

- [x] Task: Phase Verification & Checkpoint (Refer to workflow.md)

## Fase 4: Filtro Real de Datas com Mudança Visual por Localização e Zoom (`Wayback`) [checkpoint: a72640e]

- [x] Task: Implementar caminhada cronológica no `tilemap`, fallback de zoom pai, deduplicação por conteúdo real do tile e cache `v2` (`rm_tiles/src/manager.rs`) (5b527e7)
  - [x] Escrever testes unitários (Red) em `crates/rm_tiles/src/manager.rs` validando: (a) ordem cronológica correta (não numérica por `release_num`), salto via `select` e deduplicação por bytes reais do tile mantendo apenas datas com mudança visual; (b) recuo automático até 3 níveis ancestrais quando zoom alto não tem cobertura, descarte de placeholder ArcGIS e retorno de erro em `HTTP 403` sem fallback global nem gravação em cache.
  - [x] Atualizar `TileEvent::WaybackLocalChangesReady`, `ManagerCmd::QueryWaybackLocalChanges`, `handle_wayback_local_changes` (`wb_local_v2`) e implementar `compute_wayback_local_changes` / `walk_wayback_tilemap` / `deduplicate_wayback_candidates`.
  - [x] Confirmar passagem com `. .\activate.ps1; cargo test -p rm_tiles` e `cargo clippy --workspace --all-targets -- -D warnings`.

- [x] Task: Ativar filtro local por padrão, debounce por zoom/pan, guarda de resposta obsoleta e contador de datas (`rm_app`) (a72640e)
  - [x] Escrever teste headless (Red) em `crates/rm_app/src/app.rs` validando: `only_local_changes == true` por padrão, filtragem exibindo contador de datas distintas, descarte de resposta para coordenada obsoleta e exibição de aviso/ações em erro de filtro local mantendo status `Online`.
  - [x] Adicionar strings em `crates/rm_app/src/strings.rs`, atualizar `WaybackState` em `crates/rm_app/src/wayback_ui.rs` (`Default` com `only_local_changes: true`, debounce 350 ms, `trigger_local_changes_query`, `apply_local_changes`, contador e banner de erro local) e conectar em `crates/rm_app/src/app.rs`.
  - [x] Confirmar passagem com `. .\activate.ps1; cargo test -p rm_app` e `cargo clippy --workspace --all-targets -- -D warnings`.

- [x] Task: Atualizar `CHANGELOG.md`, revalidar todos os portões de qualidade/orçamento (`0.9.2-rc.1`) e Checkpoint Final (5fbddfc)
  - [x] Registrar o filtro real de datas Wayback em `CHANGELOG.md` sob `[0.9.2-rc.1]`.
  - [x] Executar suíte completa: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo build --release --locked` e `.\scripts\verify-release-budget.ps1 -SkipBuild`.
  - [x] Realizar verificação e checkpoint final com o usuário e concluir o track (`workflow.md`).
