# Registro de Alterações — RustMaps

Todas as mudanças notáveis deste projeto são documentadas neste arquivo, seguindo o padrão [Keep a Changelog](https://keepachangelog.com/pt-BR/1.1.0/) e [Semantic Versioning](https://semver.org/lang/pt-BR/).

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
