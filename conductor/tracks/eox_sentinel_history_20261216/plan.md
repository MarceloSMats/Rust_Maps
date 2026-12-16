# Plano de Implementação — Imagens Históricas EOX Sentinel-2 Cloudless e Aprimoramento de Diagnóstico/WinHTTP para HTTP 403

## Fase 1: Catálogo Histórico `EOX Sentinel-2 Cloudless`, Metadados e `TileManager` (`rm_tiles`) [checkpoint: 2feda3a]

- [x] Task: Criar catálogo histórico EOX Sentinel-2 (`eox_history.rs`) e ampliar metadados estáticos (`metadata.rs`) (7cfef8a)
  - [x] Escrever testes unitários (Red) em `crates/rm_tiles/src/eox_history.rs` validando: (a) lista embutida `embedded_eox_sentinel_releases()` ordenada cronologicamente de `2016–2017` (`s2cloudless_3857`) até `2025` (`s2cloudless-2025_3857`), com `TileSource` válidos (`max_zoom = 15`, `TileScheme::Xyz` e atribuição CC BY-NC-SA 4.0); (b) parsing de `WMTSCapabilities.xml` extraindo `s2cloudless_3857`, `s2cloudless-YYYY_3857` e incorporando anos futuros (ex.: `2026`) sem duplicar anos embutidos.
  - [x] Escrever testes unitários (Red) em `crates/rm_tiles/src/metadata.rs` validando `static_metadata_for_source` para `s2cloudless_3857` (`"2016–2017"`), `s2cloudless-2025_3857` (`"2025"`) e `id` com prefixo `eox-s2-`.
  - [x] Implementar `crates/rm_tiles/src/eox_history.rs` (`EOX_WMTS_CAPABILITIES_URL`, `EOX_HISTORY_KV_CACHE_KEY`, `EoxSentinelRelease`, `embedded_eox_sentinel_releases`, `parse_eox_wmts_capabilities`, `merge_eox_releases`), reexportar em `crates/rm_tiles/src/lib.rs` e atualizar `static_metadata_for_source` em `crates/rm_tiles/src/metadata.rs`.
  - [x] Refatorar e confirmar `. .\activate.ps1; cargo test -p rm_tiles eox_history` e `cargo test -p rm_tiles metadata`.

- [x] Task: Integrar carregamento assíncrono e cache `SQLite` do catálogo EOX no `TileManager` (`rm_tiles/src/manager.rs`) (2feda3a)
  - [x] Escrever testes unitários (Red) em `crates/rm_tiles/src/manager.rs` usando servidor HTTP local servindo `WMTSCapabilities.xml` (com ano extra `2026`), cobrindo: (a) busca online, merge com lista embutida, emissão de `TileEvent::EoxHistoryCatalogReady { from_cache: false, .. }` e persistência no `SQLite` (`eox_s2_history_v1`); (b) recarga subsequente a partir do cache (`from_cache: true`); (c) comportamento seguro em modo offline/erro sem perder a lista embutida.
  - [x] Adicionar `TileEvent::EoxHistoryCatalogReady`, `ManagerCmd::LoadEoxHistoryCatalog`, `TileManager::load_eox_history_catalog(force_refresh: bool)` e `handle_eox_history_catalog` em `crates/rm_tiles/src/manager.rs`.
  - [x] Refatorar e confirmar `. .\activate.ps1; cargo test -p rm_tiles` e `cargo clippy -p rm_tiles --all-targets -- -D warnings`.

- [x] Task: Phase Verification & Checkpoint (Refer to workflow.md)

## Fase 2: Aprimoramento de `WinHTTP`/`HttpClient` e Diagnóstico Detalhado de `HTTP 403` (`rm_tiles`) [checkpoint: 502ca12]

- [x] Task: Sessão `WinHTTP` dedicada com `BrowserCompat` no retry 403 e cabeçalhos compatíveis (`Accept-Language` / `Referer`) (4f1f62f)
  - [x] Escrever testes unitários (Red) em `crates/rm_tiles/src/http.rs` (com servidor TCP local) validando em `reqwest` e `WinHTTP`: (a) retry automático de `HTTP 403` usa sessão `WinHttpOpen` com `User-Agent` compatível com navegador e envia `Accept-Language`; (b) helper de cabeçalhos extras inclui `Referer: https://livingatlas.arcgis.com/` para hosts `*.arcgis.com` quando em perfil compatível com navegador (e não envia `Referer` indevido para outros domínios); (c) ausência de loop em `HTTP 403` persistente.
  - [x] Evoluir `HttpClient` (`crates/rm_tiles/src/http.rs`) e `WinHttpSession` (`crates/rm_tiles/src/winhttp.rs`) com criação/uso sob demanda da sessão `WinHTTP` `BrowserCompat` (com justificativas `// SAFETY:` preservadas) e envio consistente de `Accept-Language` e `Referer` em ambos os backends.
  - [x] Refatorar e confirmar `. .\activate.ps1; cargo test -p rm_tiles http` e `cargo test -p rm_tiles winhttp`.

- [x] Task: Capturar `Server` e resumo do corpo em `HTTP 403` e enriquecer `run_connectivity_diagnostics` (502ca12)
  - [x] Escrever testes unitários (Red) em `crates/rm_tiles/src/http.rs` cobrindo: (a) extração de `server` e sanitização de `<title>` / texto curto do corpo em respostas `HTTP 403` (truncado em ~120 chars e sem tags HTML) em `reqwest` e `WinHTTP`; (b) formatação do detalhe no `ConnectivityCheckItem` e sugestão atualizada de `build_diagnostic_suggestion` indicando também a opção **EOX Sentinel-2** nas Imagens Históricas quando o Wayback retorna `403`.
  - [x] Adicionar campo `server_header: Option<String>` em `HttpResponse` (consultando `WINHTTP_QUERY_SERVER` no `WinHTTP` e `SERVER` no `reqwest`), implementar helper `summarize_forbidden_detail` e atualizar `run_connectivity_diagnostics` e `build_diagnostic_suggestion`.
  - [x] Refatorar e confirmar `. .\activate.ps1; cargo test -p rm_tiles` e `cargo clippy -p rm_tiles --all-targets -- -D warnings`.

- [x] Task: Phase Verification & Checkpoint (Refer to workflow.md)

## Fase 3: Seletor de Provedor e Linha do Tempo EOX Sentinel-2 na UI (`rm_app`), Versionamento e Verificação Final [checkpoint: 2862c50]

- [x] Task: Integrar `HistoricalProvider` (`EsriWayback` / `EoxSentinel2`), atalho no aviso 403 e integração completa no `App` (`rm_app`) (f9f3b14)
  - [x] Escrever testes headless (`egui::Context`, chamando `out.textures_delta.clear()`) em `crates/rm_app/src/app.rs` (e/ou `wayback_ui.rs`) validando: (a) lista embutida EOX disponível imediatamente ao selecionar **EOX Sentinel-2**, seleção de ano via `active_tile_source()` com `id` `eox-s2-<ano>` e `max_zoom = 15`, e retorno a **Imagem atual**; (b) botão rápido **Usar EOX Sentinel-2** exibido nos cenários de bloqueio `HTTP 403` do Wayback e alternando imediatamente para `EoxSentinel2` com limpeza do erro; (c) aplicação do evento `TileEvent::EoxHistoryCatalogReady` incorporando anos adicionais; (d) `resolve_active_source`, `active_imagery_target` (metadados estáticos na barra de status) e badge ativo na aba Camadas funcionando para ambos os provedores.
  - [x] Centralizar todas as novas strings PT-BR em `crates/rm_app/src/strings.rs`; evoluir `crates/rm_app/src/wayback_ui.rs` com `HistoricalProvider`, seletor de provedor na barra flutuante, controles anuais EOX (`10 m • anual`), e botão rápido **Usar EOX Sentinel-2** nos banners de erro 403 do Wayback; conectar `TileEvent::EoxHistoryCatalogReady`, `load_eox_history_catalog`, `resolve_active_source`, `active_imagery_target` e rodapé de Camadas em `crates/rm_app/src/app.rs`.
  - [x] Refatorar e confirmar `. .\activate.ps1; cargo test -p rm_app` e `cargo clippy --workspace --all-targets -- -D warnings`.

- [x] Task: Incrementar versão MINOR (`0.10.0-rc.1`) e validar todos os portões de qualidade e orçamento de release (2862c50)
  - [x] Atualizar versão para `0.10.0-rc.1` em `Cargo.toml` e no fallback de `.github/workflows/release.yml`, sincronizar `wix/main.wxs` para `0.10.0`, registrar a entrega em `CHANGELOG.md` e executar `. .\activate.ps1; cargo update --workspace --offline`.
  - [x] Executar a suíte completa de verificação: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo build --release --locked` e `.\scripts\verify-release-budget.ps1 -SkipBuild`.
  - [x] Validar aderência completa a todos os critérios de aceite da `spec.md`.

- [x] Task: Phase Verification & Checkpoint (Refer to workflow.md)
