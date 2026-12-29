# Especificação — Altitude do Cursor na Barra de Status e Atributos de Coordenadas/Altitude em Novos Marcadores

## Visão Geral
Adicionar ao **RustMaps** a leitura contínua da **altitude do terreno sob o cursor** diretamente ao lado das coordenadas na barra de status inferior e enriquecer automaticamente a **tabela de atributos de novos marcadores** com suas coordenadas (`latitude`, `longitude`, `utm`) e altitude (`altitude_m`), reutilizando a infraestrutura altimétrica offline-first existente (`GeoTIFF` DEM local com fallback para `AWS Terrarium DEM` em cache `SQLite` e rede assíncrona).

## Requisitos Funcionais

### RF-01 — Serviço Assíncrono de Consulta Pontual de Elevação (`rm_app`)
- **RF-01.1 (Hierarquia de fontes altimétricas):** Criar um serviço dedicado em thread de fundo (`ElevationService` em `crates/rm_app/src/elevation_service.rs`) que resolve a altitude pontual (em metros) seguindo estritamente a mesma prioridade do Perfil de Elevação:
  1. `GeoTIFF`s locais marcados como DEM ativos em `Meus Lugares` (mantendo os `GeoTiffDataset` abertos em cache na thread trabalhadora e recarregando apenas quando a lista de DEMs mudar).
  2. `AWS Terrarium DEM` (`rm_tiles::TerrariumProvider` no `DEFAULT_TERRARIUM_ZOOM = 12`, compartilhando o cache `SQLite` de tiles e mantendo LRU em memória).
- **RF-01.2 (Política offline e debounce no cursor):**
  - Respeitar integralmente o modo offline (`manual_offline` e `ConnectivityMode::AutoOffline`): quando offline, consultar apenas DEMs locais e tiles `Terrarium` já presentes em memória/`SQLite`, nunca disparando requisições HTTP.
  - Coalescer consultas do cursor (*latest-wins*): movimentos rápidos do mouse descartam posições intermediárias obsoletas.
  - Quando o ponto sob o cursor já puder ser resolvido localmente (DEM local ou tile Terrarium em memória/`SQLite`), responder imediatamente. Quando exigir download HTTP de um novo tile `Terrarium` (online), aplicar um *debounce* (~150 ms após a posição estabilizar no novo tile) para evitar rajadas de requisições durante a navegação.
- **RF-01.3 (Canal prioritário para marcadores):** Suportar consultas pontuais dedicadas para marcadores (`LayerId`, `FeatureId`, `LonLat`), enfileiradas separadamente das consultas efêmeras do cursor para que nunca sejam descartadas por coalescência de hover.
- **RF-01.4 (Wakeup da UI):** Notificar `ctx.request_repaint()` sempre que um resultado de cursor ou marcador for entregue, garantindo atualização imediata sem polling ativo.

### RF-02 — Altitude do Cursor na Barra de Status (`rm_app`)
- **RF-02.1 (Posicionamento e ponto de referência):** Exibir a leitura de altitude na barra de status inferior imediatamente ao lado das coordenadas (utilizando o mesmo ponto de referência `cursor_lonlat.unwrap_or(camera.center)`).
- **RF-02.2 (Formatação compacta em PT-BR):**
  - Quando disponível: `Alt: 760 m` (arredondado para metro inteiro; valores negativos exibidos normalmente, ex.: `Alt: -12 m`).
  - Enquanto busca um tile online pela primeira vez: `Alt: …`.
  - Quando indisponível (offline sem cache, falha de rede ou ponto fora da cobertura de DEM): `Alt: —`.
- **RF-02.3 (Tooltip informativo):** Ao passar o cursor sobre o indicador de altitude na barra de status, exibir tooltip em PT-BR informando a origem da cota (`DEM local (<arquivo>)`, `AWS Terrarium (cache offline)`, `AWS Terrarium (online)` ou motivo da indisponibilidade).
- **RF-02.4 (Textos centralizados):** Todas as strings visíveis devem ser definidas em `crates/rm_app/src/strings.rs`.

### RF-03 — Coordenadas e Altitude na Tabela de Atributos de Marcadores (`rm_app`)
- **RF-03.1 (Esquema de atributos automáticos):** Ao criar um novo marcador (`Geometry::Point`), preencher automaticamente os seguintes campos em `Feature.attributes`:
  - `latitude`: `AttrValue::Float(ll.lat)` (WGS 84, precisão `f64`).
  - `longitude`: `AttrValue::Float(ll.lon)` (WGS 84, precisão `f64`).
  - `utm`: `AttrValue::Text(format_lonlat(ll, CoordFormat::Utm))` (ex.: `23S  333288.45E  7394575.12N` ou fallback seguro fora da faixa UTM).
  - `altitude_m`: `AttrValue::Float(elev_m_1dec)` (arredondado para 1 casa decimal, ex.: `760.4`) quando a altitude já estiver disponível no momento da criação, ou `AttrValue::Null` enquanto pendente/indisponível.
- **RF-03.2 (Cobertura de todos os fluxos de criação):** Aplicar o preenchimento automático em **todos** os caminhos de criação de marcador no aplicativo:
  1. Ferramenta **Marcador** (`ActiveTool::Placemark`, clique no mapa).
  2. Popup de clique direito (**"Criar marcador aqui"**).
  3. **Conversor de Coordenadas** (**"Criar marcador"**).
  4. Painel **Pesquisar** (**"Criar marcador"**).
- **RF-03.3 (Resolução assíncrona sem poluir Undo/Redo):** Quando um marcador for criado com `altitude_m: Null` (porque o tile/DEM ainda não foi lido para aquela coordenada), enfileirar a consulta no `ElevationService`. Ao receber a resposta:
  - Verificar se a camada/feição ainda existe e se sua geometria continua no mesmo `LonLat` (tolerância `1e-9°`), ignorando respostas obsoletas.
  - Atualizar `altitude_m` na feição e marcar o workspace como alterado para persistência em `meus_lugares.gpkg`, sem empilhar um passo extra no `CommandHistory` (de modo que um único `Ctrl+Z` continue desfazendo a criação do marcador).
- **RF-03.4 (Sincronização ao mover marcador em Editar Vértices):** Quando um marcador (`Geometry::Point`) for movido pela ferramenta **Editar Vértices** (`ActiveTool::EditVertices`, seja arrastando o ponto ou movendo a feição com `Shift`), recalcular `latitude`, `longitude` e `utm` para a nova posição dentro do próprio `WorkspaceCommand::UpdateFeature` (preservando `Ctrl+Z`/`Ctrl+Y` completo) e atualizar `altitude_m` (imediatamente se já conhecido para o ponto ou via consulta assíncrona ao `ElevationService`).
- **RF-03.5 (Exibição de precisão na Tabela de Atributos):** Ajustar `format_attr_value` em `crates/rm_app/src/attribute_table.rs` para formatar `AttrValue::Float` com até 6 casas decimais significativas (removendo zeros à direita), garantindo que `latitude` e `longitude` exibam precisão compatível com graus decimais (`-23.55052`) enquanto `altitude_m` continua compacto (`760.4` ou `760`).

## Requisitos Não Funcionais
- **RNF-01 (Fronteira de UI e Segurança):** Apenas `rm_app` depende de `egui`/`eframe`; `rm_core`, `rm_crs`, `rm_raster` e `rm_tiles` mantêm independência de UI; `unsafe_code = "deny"` e `clippy::pedantic` com `-D warnings`.
- **RNF-02 (Desempenho e Responsividade):** Nenhuma operação de I/O de disco (`GeoTIFF`/`SQLite`) ou rede HTTP na thread de UI; manter 60 FPS durante pan/zoom/hover e respeitar os orçamentos de release (`< 30 MB`, `--self-test < 1000 ms`, pico de RAM `< 150 MB`, `--check-budget < 3000 ms`).
- **RNF-03 (Dependências):** Nenhuma nova dependência externa no `Cargo.toml`.
- **RNF-04 (Versionamento):** Ao concluir a implementação, incrementar a versão **MINOR** (`0.11.0-rc.1` em `Cargo.toml` e fallback de `.github/workflows/release.yml`, `0.11.0` em `wix/main.wxs`, registro em `CHANGELOG.md` e `cargo update --workspace --offline`).

## Critérios de Aceite
1. Em testes unitários de `ElevationService`, a consulta pontual prioriza `GeoTIFF` DEM local sobre `Terrarium`, usa cache `SQLite`/LRU quando offline (retornando `Unavailable` se não cacheado) e busca de um servidor HTTP local quando online.
2. Em testes headless da barra de status (`rm_app`, limpando `out.textures_delta.clear()`), o indicador exibe `Alt: <N> m` quando há altitude disponível, `Alt: …` durante carregamento e `Alt: —` quando indisponível, posicionado ao lado das coordenadas.
3. Criar um marcador por qualquer um dos 4 fluxos (ferramenta Marcador, clique direito *"Criar marcador aqui"*, Conversor de Coordenadas e Pesquisa) popula `latitude`, `longitude`, `utm` e `altitude_m` em `Feature.attributes`, visíveis imediatamente na Tabela de Atributos e preservados em persistência `GeoPackage`.
4. Quando a altitude de um marcador chega de forma assíncrona após a criação, `altitude_m` é preenchido automaticamente se o marcador não foi movido/excluído, e `Ctrl+Z` continua desfazendo a criação em um único passo.
5. Mover um marcador com **Editar Vértices** atualiza `latitude`, `longitude`, `utm` e dispara atualização de `altitude_m`, e `Ctrl+Z` restaura tanto a geometria quanto os atributos anteriores.
6. `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo build --release --locked` e `.\scripts\verify-release-budget.ps1 -SkipBuild` passam sem falhas.

## Fora de Escopo
- Atributos automáticos de coordenadas/altitude para linhas, polígonos ou círculos (esta trilha abrange apenas marcadores / `Geometry::Point`).
- Alternância de unidade altimétrica (metros vs. pés) ou referência geoidal/elipsoidal configurável.
- Alteração retroativa dos atributos de marcadores já existentes salvos anteriormente em `meus_lugares.gpkg` (exceto se forem movidos em Editar Vértices).
