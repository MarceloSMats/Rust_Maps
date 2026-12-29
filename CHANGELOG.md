# Registro de Alterações — RustMaps

Todas as mudanças notáveis deste projeto são documentadas neste arquivo, seguindo o padrão [Keep a Changelog](https://keepachangelog.com/pt-BR/1.1.0/) e [Semantic Versioning](https://semver.org/lang/pt-BR/).

## [0.11.0-rc.1] — 2026-12-29 (Pré-release)

### Adicionado
- **Altitude do cursor na barra de status:**
  - Novo serviço assíncrono `ElevationService` (`rm_app`) que consulta a altitude do terreno sob o cursor (ou centro do mapa) priorizando `GeoTIFF`s locais marcados como DEM ativos em *Meus Lugares*, com fallback para **AWS Terrarium DEM** em cache `SQLite`/LRU e busca online com *debounce* (~150 ms) respeitando o modo Offline.
  - Exibição compacta em PT-BR ao lado das coordenadas (`Alt: 760 m`, `Alt: …` durante carregamento e `Alt: —` quando indisponível), com tooltip informando a fonte altimétrica utilizada.
- **Coordenadas e altitude automáticas na tabela de atributos de novos marcadores:**
  - Preenchimento automático das colunas `latitude` (`Float`, WGS 84), `longitude` (`Float`, WGS 84), `utm` (`Text`, zona + E + N) e `altitude_m` (`Float` com 1 casa decimal ou `Null` quando indisponível) em todos os fluxos de criação de marcador (ferramenta **Marcador**, clique direito *"Criar marcador aqui"*, **Conversor de Coordenadas** e **Pesquisar**).
  - Enriquecimento assíncrono de `altitude_m` com proteção contra respostas obsoletas, persistência automática em `meus_lugares.gpkg` e preservação do `Ctrl+Z` em passo único.
  - Sincronização automática de coordenadas e altitude ao mover marcadores em **Editar Vértices** (com restauração completa de geometria e atributos no `Ctrl+Z`) e ampliação da exibição de decimais na Tabela de Atributos para até 6 casas significativas.

## [0.10.0-rc.1] — 2026-12-16 (Pré-release)

### Adicionado
- **Provedor EOX Sentinel-2 Cloudless nas Imagens Históricas:**
  - Seletor integrado na barra flutuante de **Imagens Históricas** permitindo alternar entre **Esri Wayback** e **EOX Sentinel-2** (mosaicos anuais sem nuvens com resolução de `10 m`).
  - Lista embutida imediata (**2016–2017** a **2025**) para uso instantâneo e offline, combinada com descoberta dinâmica de novos anos via `WMTSCapabilities.xml` em cache `SQLite` (`eox_s2_history_v1`) e metadados compostos na barra de status.
  - Botão rápido **Usar EOX Sentinel-2** nos banners de erro/bloqueio `HTTP 403` do Esri Wayback para alternância em 1 clique em redes corporativas.
- **Diagnóstico detalhado e fallback de `HTTP 403`:**
  - Sessão `WinHTTP` dedicada criada com `User-Agent` compatível com navegador (`BrowserCompat`) durante o retry automático de `HTTP 403` no Windows (cobrindo também o túnel `CONNECT` do proxy), acompanhada de `Accept-Language` e `Referer` (`https://livingatlas.arcgis.com/` para domínios `*.arcgis.com`).
  - Captura do cabeçalho `Server` (`reqwest` e `WinHTTP`) e resumo sanitizado do corpo `HTTP 403` no **Diagnóstico de Rede** e nos eventos `SourceAccessBlocked`, além de sugestão indicando o provedor alternativo **EOX Sentinel-2**.

## [0.9.2-rc.1] — 2026-12-15 (Pré-release)

### Corrigido
- **Imagens Históricas (Esri Wayback) em redes corporativas (`HTTP 403`):**
  - Isolamento de respostas `HTTP 403` por fonte no `TileManager`, impedindo que bloqueios de proxy/firewall em `wayback.maptiles.arcgis.com` derrubem todo o aplicativo para o modo `Offline (sem rede)`.
  - Fallback automático de sessão para `User-Agent` compatível com navegador (`BrowserCompat`) em caso de `HTTP 403` no `HttpClient` (`reqwest` e `WinHTTP`), sem loops de repetição.
  - Normalização automática de URLs `http://` legadas do catálogo Wayback para `https://`.
  - Aviso dedicado na barra flutuante do Wayback para bloqueio `HTTP 403` e falhas de catálogo, com botões rápidos **Tentar novamente**, **Configurar rede** e retorno à **Imagem atual**.
  - Inclusão do endpoint **Esri Wayback (Imagens Históricas)** no diagnóstico de rede com orientação específica para bloqueio parcial `HTTP 403`.
  - Filtro **Somente alterações locais** ativo por padrão nas Imagens Históricas, com caminhada cronológica no `tilemap`, recuo automático de zoom pai quando necessário, deduplicação por conteúdo real do tile (descartando datas sem mudança visual e placeholders), debounce ao mover/dar zoom e contador de datas distintas.

## [0.9.1-rc.1] — 2026-12-09 (Pré-release)

### Adicionado
- **Suporte abrangente a redes corporativas (`WinHTTP` + `reqwest`)**:
  - Cliente HTTP dual unificado (`rm_tiles::http`) para mapas base (`Esri`, `Sentinel-2`, `OSM`), metadados, `Wayback`, `WMS`/`WMTS`/`WFS`, `KML <NetworkLink>`, elevação `Terrarium` e geocodificação.
  - Suporte nativo no Windows via `WinHTTP` (`rm_tiles::winhttp`) a proxy automático por script `.pac` / `WPAD` (`AutoConfigURL`), autenticação corporativa `Active Directory` (`Negotiate`/`Kerberos`/`NTLM`), e certificados confiáveis do Windows (`Schannel`) com fallback automático.
  - Seção **Rede e Proxy Corporativo** nas Configurações com detecção de proxy do sistema, seleção de motor HTTP (`Automático`, `WinHTTP`, `Rustls`), modo de proxy (`Automático`, `Manual` com usuário/senha e `No Proxy`, `Direto`), importação de certificado CA corporativo (`.pem`/`.crt`/`.cer`/`.der`), opções avançadas (`timeout`, `User-Agent`, `HTTP/1.1`, ignorar erros TLS) e botão **Testar conexão** com diagnóstico e sugestões em PT-BR.

### Corrigido
- Erros de rede corporativa (HTTP `407`, falha de certificado TLS, timeout, DNS, HTTP `403`) deixam de falhar silenciosamente e passam a ser registrados e exibidos na barra de status e nas configurações.

## [0.9.0-rc.1] — 2026-12-07 (Pré-release)

### Adicionado
- **Aderência (snap) de vértices na Régua Geodésica**: captura automática de vértices de polígonos visíveis dentro de ~14 px nos modos Linha, Polígono e Círculo (via índice espacial R-Tree), com indicador visual destacado e suporte à tecla `Alt` para ignorar temporariamente.
- **Toggle de visibilidade por legenda na Simbologia**: checkboxes individuais em cada categoria (**Categorizada**) ou faixa (**Graduada**) para ligar/desligar a visualização no mapa, rótulos, seleção (picking), snap da régua e exportação cartográfica, com Desfazer/Refazer e persistência retrocompatível no `.gpkg`.
- **Barra de progresso simples na importação**: exibição contínua de `"Importando polígonos…"` com barra de progresso lock-free (`SHP`, `ZIP`, `GPKG`, `CSV` e `KML/KMZ`) na barra de status inferior, consolidando múltiplas importações simultâneas.
- **Formato de coordenadas UTM (`WGS 84 / SIRGAS 2000`)**: exibição no formato `ZONA[N/S]  ESTE.xxE  NORTE.xxN` compatível com colagem direta na busca, popup e exportação, além de alternância rápida `GD → GMS → UTM → GD` ao clicar na coordenada da barra de status.
- **Base completa offline-first do visualizador/editor geoespacial**: navegação 2D Web Mercator com overzoom bilinear até nível 23, cache `SQLite` LRU offline, Meus Lugares em `GeoPackage`, importação/exportação `SHP`/`ZIP`/`KML`/`KMZ`/`GPKG`/`CSV`, `GeoTIFF`/`DEM` com perfil topográfico, clientes `WMS`/`WMTS`/`WFS`/`NetworkLink`/`Wayback`, 10 operações de análise espacial e exportação cartográfica `PNG`/`JPEG`/`PDF`.

### Corrigido
- **Área de transferência nativa do sistema operacional**: habilitada a integração nativa do clipboard em `eframe` para copiar e colar entre o RustMaps e aplicativos externos.
- **Gestão em "Meus Lugares"**: corrigida a exclusão por menu e ícone de lixeira, persistência da renomeação (`F2`, `Enter`, clique fora) e fluidez ao arrastar/soltar camadas e pastas (incluindo agrupamento ao soltar uma camada sobre outra).
