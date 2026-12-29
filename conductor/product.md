# Definição do Produto — RustMaps

## Visão Geral
O **RustMaps** é um visualizador e editor geoespacial desktop offline-first, leve e rápido, estilo Google Earth Pro, construído 100% em Rust (`egui` + `wgpu`) com interface inteiramente em **Português do Brasil (PT-BR)**. O produto prioriza desempenho nativo, simplicidade operacional, precisão geodésica e independência de conectividade para trabalho técnico e agrário em campo ou escritório.

## Público-Alvo
- **Engenheiros agrônomos, agrimensores, topógrafos e consultores ambientais/rurais** que trabalham com bases brasileiras (SIGEF, CAR, IBGE em SIRGAS 2000 / UTM / SAD69) e medições em **Alqueire Paulista (2,42 ha)** ou **Alqueire Mineiro/Goiano (4,84 ha)**.
- **Analistas GIS e usuários técnicos** que buscam uma alternativa nativa, rápida e offline a visualizadores pesados para inspeção, edição rápida, análise espacial e geração de mapas prontos para impressão.

## Pilares e Funcionalidades Entregues (v1.0.0)
- **Navegação 2D de alta fluidez**: mapa Web Mercator com zoom contínuo até nível 23 (overzoom bilinear em GPU), fallback resiliente para tiles ancestrais, rotação, inércia e grade geográfica.
- **Offline-first com cache passivo**: todo tile, metadado, catálogo histórico Wayback, elevação Terrarium, WFS e geocodificação visitados são salvos em `SQLite` LRU sem expiração (limite padrão 5 GB), com revalidação `ETag` quando online.
- **Meus Lugares unificado**: persistência transacional automática em `GeoPackage` (`%APPDATA%\RustMaps\meus_lugares.gpkg`); arquivos importados entram diretamente em "Meus Lugares" (sem "Lugares Temporários").
- **Interoperabilidade vetorial e raster**:
  - Importação e exportação `SHP` (incluindo `.zip`), `KML`/`KMZ` (estilos, pastas, `GroundOverlay`, balões HTML e ícones embutidos), `GPKG`, `CSV`/`WKT` com reprojeção automática (`proj4rs` + `EPSG`).
  - Leitura sob demanda de `GeoTIFF`/`COG` locais (blocos, overviews, pirâmide em cache), **altitude do cursor na barra de status** e **Perfil de Elevação** geodésico (priorizando DEM local com fallback AWS Terrarium).
- **Serviços OGC e imagens históricas**: catálogo editável de basemaps (Esri, OSM, EOX Sentinel-2), clientes `WMS`, `WMTS`, `WFS` em tiles, `KML <NetworkLink>` e linha do tempo de imagens históricas (**Esri World Imagery Wayback** e **EOX Sentinel-2 Cloudless** a partir de 2016).
- **Edição, simbologia e análise geoespacial**: desenho/edição de vértices com Desfazer/Refazer global, tabela de atributos virtualizada (com preenchimento automático de coordenadas e altitude em novos marcadores), régua geodésica `WGS 84`, simbologia simples/categorizada/graduada (Intervalos Iguais, Quantis, Fisher-Jenks), rótulos com anti-colisão AABB, quadro de estilo flutuante e 10 operações espaciais (`Buffer`, `Interseção`, `União`, `Diferença`, `Recorte`, `Dissolver`, `Centroide`, `Envoltória convexa`, `BBox`, `Simplificar`) + Conversor de Coordenadas.
- **Exportação cartográfica**: saída `PNG`, `JPEG` e `PDF` híbrido com título, subtítulo, legenda automática, barra de escala, seta de norte, coordenadas e atribuição.

## Metas de Desempenho e Orçamento (Invariantes)
- Executável release (`rustmaps.exe`, sem features opcionais): **< 30 MB**
- RAM ociosa (basemap aberto): **< 150 MB**
- Inicialização a frio/aquecida (`--self-test`): **< 1 s**
- Navegação: **60 FPS** com camadas de até ~100 mil feições
- Importação SHP de 100 mil polígonos + tesselação: **< 3 s**

## Horizonte Futuro
- **F11 — Globo 3D**: nova implementação da trait `Camera` (órbita e inclinação sobre elipsoide), malha de terreno usando tiles DEM já cacheados e drapeamento de tiles raster e vetores existentes.
