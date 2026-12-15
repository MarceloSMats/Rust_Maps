# Especificação — Correção de HTTP 403 e Queda para Modo Offline nas Imagens Históricas (Esri Wayback) em Redes Corporativas

## Visão Geral
Corrigir um defeito de conectividade no **RustMaps** observado em redes corporativas (com motor `WinHTTP` ativo) ao utilizar a função **Imagens Históricas (Esri Wayback)**:
1. O catálogo histórico carrega as datas normalmente, mas ao selecionar uma data histórica os tiles em `wayback.maptiles.arcgis.com` retornam **`HTTP 403`**.
2. Em `crates/rm_tiles/src/manager.rs`, qualquer resposta `HTTP 403` é tratada como `FetchOutcome::NetworkFailure` global. Após 3 tiles (`AUTO_OFFLINE_THRESHOLD = 3`), o `TileManager` derruba **todo o aplicativo** para `ConnectivityMode::AutoOffline` (`Offline (sem rede)`), interrompendo o basemap atual, geocodificação e metadados, além de reincidir em loop ao clicar em "Tentar reconectar" enquanto a data histórica permanecer ativa.
3. O cliente HTTP (`rm_tiles/src/http.rs` e `winhttp.rs`) envia por padrão `User-Agent: RustMaps/...` sem fallback automático para o perfil compatível com navegador em caso de `HTTP 403`, a barra flutuante do Wayback (`wayback_ui.rs`) não exibe aviso de acesso bloqueado nem ação de nova tentativa, e o **Diagnóstico de Rede** não testa o serviço Esri Wayback.

## Requisitos Funcionais

### RF-01 — Isolamento de `HTTP 403` por Fonte (Sem Queda Global para Offline)
- **RF-01.1 (Classificação distinta no `TileManager`):** Separar falhas de conectividade de rede global (`FetchOutcome::NetworkFailure` — erro de DNS, TCP, TLS, timeout, proxy `HTTP 407`) de acesso negado/bloqueado por política em uma fonte específica (`FetchOutcome::HttpForbidden(String)` para `HTTP 403`).
- **RF-01.2 (Preservação do estado `Online`):** Respostas `HTTP 403` de tiles **não** devem incrementar `consecutive_net_failures` nem acionar `ConnectivityMode::AutoOffline` (`Offline (sem rede)`), mantendo os demais provedores (basemap principal, geocodificação, metadados e outras camadas) operando normalmente.
- **RF-01.3 (Evento escopado por `source_id`):** Emitir um evento dedicado `TileEvent::SourceAccessBlocked { source_id: String, status: u16, detail: String }` junto com `TileEvent::TileUnavailable` para o tile afetado, permitindo que a UI sinalize o bloqueio especificamente na fonte correspondente.
- **RF-01.4 (Recuperação automática):** Quando a mesma fonte (`source_id`) voltar a receber resposta `2xx` ou `304`, limpar automaticamente o estado de bloqueio associado a ela na UI.

### RF-02 — Fallback Automático de `User-Agent` em `HTTP 403` e Normalização de URLs Wayback
- **RF-02.1 (Retry automático com `BrowserCompat`):** Em `HttpClient::get` (`crates/rm_tiles/src/http.rs` e `crates/rm_tiles/src/winhttp.rs`), quando `config.user_agent == UserAgentPreset::RustMaps` e uma requisição retornar `HTTP 403`, repetir a requisição **uma única vez** utilizando `UserAgentPreset::BrowserCompat` (Chrome/Windows).
- **RF-02.2 (Preferência de sessão):** Se a tentativa com `BrowserCompat` retornar `2xx` ou `304`, memorizar a preferência em memória para a sessão atual (`prefer_browser_ua: Arc<AtomicBool>`, análogo a `prefer_winhttp`) e registrar em `tracing::info`, evitando duas requisições por tile nos pedidos subsequentes sem sobrescrever a preferência salva em disco.
- **RF-02.3 (Prevenção de loops):** Se o cliente já estiver usando `BrowserCompat` ou se a segunda tentativa também retornar `HTTP 403`, retornar o `HTTP 403` imediatamente sem novas tentativas.
- **RF-02.4 (Normalização HTTPS no Wayback):** Em `normalize_wayback_tile_url` (`crates/rm_tiles/src/wayback.rs`), normalizar eventuais `itemURL` com prefixo `http://` para `https://`, além de `{level}/{row}/{col}` → `{z}/{y}/{x}`.

### RF-03 — Feedback Acionável e Recuperação na Barra de Imagens Históricas (`rm_app`)
- **RF-03.1 (Aviso de bloqueio na barra Wayback):** Quando a release Wayback ativa receber `TileEvent::SourceAccessBlocked`, exibir aviso claro em PT-BR diretamente na barra flutuante do Wayback (ex.: *"Acesso bloqueado pelo proxy/firewall (HTTP 403) para imagens históricas."*), sem alterar o indicador global da barra de status para `Offline (sem rede)`.
- **RF-03.2 (Ações rápidas em caso de bloqueio):** Exibir na barra flutuante, enquanto o aviso estiver ativo, botões rápidos para **Tentar novamente** (limpa tiles indisponíveis e re-solicita a release), **Configurar rede** (abre Preferências → Rede) e **Imagem atual** (retorna imediatamente ao basemap principal).
- **RF-03.3 (Tratamento de erro no catálogo Wayback):** Em `WaybackState`, armazenar erro retornado em `TileEvent::WaybackCatalogReady { releases: Err(msg), .. }`, resetar `catalog_requested` e exibir o motivo legível com botão **Tentar novamente** (`load_wayback_catalog(true)`), em vez de travar indefinidamente em *"Catálogo Wayback indisponível offline."*
- **RF-03.4 (Limpeza de estado):** Ao alternar de data histórica ou retornar para **Imagem atual**, limpar o aviso de bloqueio anterior.

### RF-04 — Verificação do Esri Wayback no Diagnóstico de Rede
- **RF-04.1 (Endpoint Wayback no diagnóstico):** Adicionar um item dedicado **Esri Wayback (Imagens Históricas)** em `run_connectivity_diagnostics` (`crates/rm_tiles/src/http.rs`), testando a conectividade contra o host de tiles `wayback.maptiles.arcgis.com` (tile público de nível 0).
- **RF-04.2 (Sugestão diagnóstica específica):** Atualizar `build_diagnostic_suggestion` para reconhecer quando provedores principais (ex.: Esri Satélite) estão acessíveis mas o **Esri Wayback** retorna `HTTP 403`, orientando o usuário sobre liberação do domínio `wayback.maptiles.arcgis.com` no proxy/firewall corporativo ou uso de `User-Agent` compatível com navegador.
- **RF-04.3 (Strings PT-BR):** Atualizar `SETTINGS_NET_TESTING` e adicionar todas as novas mensagens em `crates/rm_app/src/strings.rs`.

### RF-05 — Filtro Real de Datas com Mudança Visual por Localização e Zoom (`Wayback`)
- **RF-05.1 (Ativo por padrão):** `WaybackState` inicia com `only_local_changes = true` para mostrar apenas as datas em que houve alteração real da imagem no local e zoom aplicados (mantendo o checkbox opcional caso o usuário queira listar todas as releases globais).
- **RF-05.2 (Caminhada cronológica correta no `tilemap`):** `handle_wayback_local_changes` percorre as releases em **ordem cronológica (mais recente → mais antiga)** conforme `date_iso` (sem ordenar por `release_num`), respeitando o campo `select` do `tilemap` para pular releases herdadas e avançar para a release cronologicamente anterior. Se o zoom aplicado não tiver cobertura nativa (`0` candidatos em áreas rurais com zoom 18–19), recuar automaticamente até 3 níveis ancestrais (`coord.parent()`) para localizar a pirâmide efetivamente exibida.
- **RF-05.3 (Deduplicação visual real no tile do zoom aplicado):** Para cada release candidata encontrada pelo `tilemap`, baixar o tile na coordenada `(z, x, y)` resolvida (em paralelo limitado pelo semáforo HTTP), descartar placeholders ArcGIS (`is_esri_placeholder_image`) e respostas inválidas, e percorrer em ordem cronológica (mais antiga → mais recente) mantendo **apenas** as releases cujos bytes (e `ETag`) diferem da release anterior mantida.
- **RF-05.4 (Cache limpo `v2` e sem envenenamento em falha):** Usar chave `wb_local_v2:{z}:{x}:{y}` no SQLite para invalidar caches antigos; nunca substituir resultados vazios ou com falha por todas as releases globais nem gravar falhas no cache.
- **RF-05.5 (UX responsiva ao pan/zoom):** Disparar consulta imediata na abertura (assim que o catálogo carregar) e com debounce de `350 ms` ao mover/alterar zoom, descartando respostas obsoletas (`in_flight_local_tile`), exibindo status de filtragem e contador de datas distintas na barra Wayback.

## Requisitos Não Funcionais
- **RNF-01 (Fronteira de UI e Segurança):** `rm_tiles` permanece 100% independente de `egui`/`eframe`; manter `unsafe_code = "deny"` no workspace (mantendo `unsafe` estritamente confinado a `rm_tiles/src/winhttp.rs` com justificativas `// SAFETY:`), `rustls` apenas com `ring` e `clippy::pedantic` com `-D warnings`.
- **RNF-02 (PT-BR centralizado):** Todos os textos visíveis em `rm_app` centralizados em `crates/rm_app/src/strings.rs`.
- **RNF-03 (Orçamento e Dependências):** Nenhuma nova dependência externa; manter executável release `< 30 MB`, `--self-test < 1 s`, RAM `< 150 MB` e `--check-budget < 3 s`.
- **RNF-04 (Versionamento):** Incrementar versão PATCH em `Cargo.toml`, `wix/main.wxs`, `CHANGELOG.md` e sincronizar `Cargo.lock` ao concluir a implementação.

## Critérios de Aceite
1. Um servidor HTTP local retornando `HTTP 403` para 10+ tiles consecutivos **não** leva o `TileManager` a `ConnectivityMode::AutoOffline`: o modo permanece `Online`, é emitido `TileEvent::SourceAccessBlocked` e outra fonte de tiles na mesma sessão continua baixando normalmente.
2. Quando um servidor HTTP local rejeita `User-Agent: RustMaps/...` com `HTTP 403` mas aceita `BrowserCompat`, o `HttpClient` faz fallback automático em 1 retry, retorna `HTTP 200` e passa a reutilizar `BrowserCompat` nas requisições seguintes da sessão (em `reqwest` e em `WinHTTP` no Windows).
3. Quando o servidor retorna `HTTP 403` mesmo com `BrowserCompat`, não ocorre loop de retries (máximo 1 retry) e o bloqueio é reportado apenas para aquela fonte.
4. `normalize_wayback_tile_url` converte URLs `http://` para `https://` além de normalizar `{level}/{row}/{col}` para `{z}/{y}/{x}`.
5. Em testes headless da UI (`rm_app`), o recebimento de `SourceAccessBlocked` na release Wayback ativa exibe o aviso de bloqueio e os botões **Tentar novamente** e **Configurar rede** na barra Wayback mantendo a barra de status **Online**; falhas no catálogo Wayback exibem erro e botão **Tentar novamente**.
6. `run_connectivity_diagnostics` inclui **Esri Wayback** e `build_diagnostic_suggestion` orienta especificamente sobre `wayback.maptiles.arcgis.com` em bloqueio parcial `HTTP 403`.
7. `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo build --release --locked` e `scripts/verify-release-budget.ps1 -SkipBuild` passam sem erros.
8. `only_local_changes` inicia ativo por padrão (`true`) e `handle_wayback_local_changes` percorre `tilemap` em ordem cronológica (com fallback de zoom pai até 3 níveis) e deduplica por conteúdo real dos bytes do tile no zoom aplicado, descartando duplicatas idênticas, placeholders e falhas sem envenenar o cache SQLite.

## Fora de Escopo
- Mecanismos para burlar regras de firewall/proxy corporativo quando o domínio `wayback.maptiles.arcgis.com` está explicitamente bloqueado pela política de rede da empresa.
- Substituição do serviço Esri World Imagery Wayback por outro provedor pago de imagens históricas.
- Alteração automática persistente das preferências de `User-Agent` salvas em disco pelo usuário.
