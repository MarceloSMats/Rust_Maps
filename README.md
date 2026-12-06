# RustMaps

Visualizador geoespacial desktop offline, leve e rápido, escrito em Rust (`egui` + `wgpu`).

## Estrutura do workspace

- `crates/rm_core`: modelo de dados (`Feature`, `VectorLayer`, `Folder`, `GroundOverlay`), simbologia temática (`Symbology`, `Categorized`, `Graduated` com Intervalos Iguais, Quantis e Fisher-Jenks), rótulos (`LabelConfig`), busca local com dobramento de acentos PT-BR, histórico completo de comandos (com Desfazer/Refazer) e picking espacial (`R-tree`).
- `crates/rm_crs`: reprojeção cartográfica (`proj4rs` + `EPSG`, `SIRGAS 2000`, `SAD69`, `.prj` `WKT`), conversor generalizado (`Reprojector::between` / `from_wgs84`) com detecção automática de zona UTM (`SIRGAS 2000` e `WGS 84`), `WebMercator`, matemática de grade de tiles e formatação de coordenadas.
- `crates/rm_geom`: cálculos geodésicos no elipsoide `WGS 84` (`geographiclib-rs`), distância, azimute, perímetro, área com furos, círculos geodésicos, conversão agrária em Alqueire Paulista (`2,42 ha`) e Mineiro (`4,84 ha`), projeção local `LocalAeqd`, reparo automático `MakeValid` e 10 operações de análise espacial (`Buffer geodésico`, `Interseção`, `União`, `Diferença`, `Recorte`, `Dissolver`, `Centroide`, `Envoltória convexa`, `Caixa envolvente` e `Simplificar`).
- `crates/rm_io`: importadores e exportadores vetoriais (`SHP`, `KML`/`KMZ`, `GPKG`, `CSV`/`WKT`) com detecção/seleção de codificação, assistentes interativos, parser de `KML <NetworkLink>` com leitura em memória e reprojeção entre `WGS 84` e qualquer `SRC` suportado.
- `crates/rm_store`: persistência incremental de "Meus Lugares" em formato `GeoPackage` interno (`meus_lugares.gpkg`).
- `crates/rm_render`: câmera 2D (zoom contínuo até nível 23 com overzoom bilinear na GPU e inércia), renderizadores `wgpu` para tiles e vetores (respeitando simbologia temática e estilos por feição) e composição offscreen (`render_composite_offscreen`).
- `crates/rm_export`: composição cartográfica (título, subtítulo, legenda automática, barra de escala, seta de norte, coordenadas, atribuição e tema claro/escuro) e exportação de mapas em `PNG`, `JPEG` e `PDF` híbrido (mapa raster embutido + moldura/textos vetoriais).
- `crates/rm_tiles`: fontes XYZ/TMS, catálogo editável de basemaps, clientes `OGC WMS` (1.1.1/1.3.0), `WMTS` (1.0.0) e `WFS` (1.1.0/2.0.0 GeoJSON por tile), fila HTTP (`ETag`), detecção de tiles placeholder Esri, consultas de metadados (`SRC_DATE2`), linha do tempo `Esri World Imagery Wayback`, provedor `AWS Terrarium DEM` (`TerrariumProvider`) e geocodificação direta (`Nominatim (OSM)` e `Photon (Komoot)`) com cache `SQLite` LRU offline.
- `crates/rm_raster`: leitura `GeoTIFF` / `COG` sob demanda (blocos/strips, overviews, worldfile `.tfw`/`.wld` + `.prj`, cache LRU em RAM e reprojeção para Web Mercator), motor assíncrono de pirâmide de tiles em `SQLite` (`RasterTileEngine`), estilos RGB e DEM (`Hipsométrico`, `Terreno`, `Escala de cinza`), cálculo geodésico de perfil topográfico priorizando DEMs locais e exportação do gráfico em `PNG`.
- `crates/rm_app`: interface desktop (`eframe` + `egui_extras`), ferramentas de desenho e edição de vértices, simbologia temática + rótulos no mapa com anti-colisão AABB, balões informativos com HTML KML e imagens embutidas KMZ, busca unificada (`DD`, `GMS`, `UTM`, "Meus Lugares" e geocodificação online), diálogo de Análise Geoespacial (`A`), Conversor de Coordenadas / Ir para (`K`), Perfil de elevação interativo (`V`) com marcador sincronizado no mapa e exportação PNG, suporte a camadas `GeoTIFF`/`DEM` locais e serviços online `OGC` (`WMS`, `WMTS`, `WFS` em tiles e `KML <NetworkLink>` com atualização periódica e cache offline `SQLite`) na aba Camadas, exportação vetorial (`Ctrl+E`) e exportação cartográfica `PNG`/`JPG`/`PDF` (`Ctrl+Shift+S`), tabela de atributos virtualizada, régua geodésica e barra histórica Wayback.

## Plano de Correções (entregues)

Todas as 8 seções do `PLANO_CORRECOES.md` foram implementadas e verificadas:

1. **Régua geodésica** — clique direito encerra a plotagem mantendo a medição; `ESC` encerra/limpa; novo clique reinicia; teste headless.
2. **Overzoom em área rural** — fallback para tile pai (`coord.parent()`) quando tile é placeholder; overzoom bilinear até nível 23; testes de regressão em `rm_crs` e `rm_tiles`.
3. **Clique direito em área vazia** (somente ferramenta Navegar) — popup com coordenadas, botão "Copiar coordenadas", "Criar marcador aqui" com mini-diálogo de nomeação (com desfazer/refazer).
4. **Clique direito sobre feição** (ferramenta Navegar) — popup com coordenadas, área/perímetro/comprimento, "Selecionar feição", "Abrir tabela de atributos".
5. **Importação de Shapefile .zip** — `detect_format` reconhece `.zip`, extração e importação de múltiplos `.shp` como camadas em uma pasta.
6. **Seleção múltipla de feições** — `Ctrl`+clique adiciona/remove, `Shift`+arrastar retângulo, clique simples seleciona uma, clique em área vazia limpa, destaque visual no render.
7. **Estilo por seleção** — `style_override` e `label_override` por feição, persistência no GeoPackage com compatibilidade legado, render de rótulos respeitando override.
8. **Quadro de estilo flutuante** — janela `egui::Window` ancorada à direita, abrir pelo menu de contexto e cabeçalho da camada, segue a seleção, cabeçalho mostra contagem de selecionadas.

## Distribuição 1.0 (Fase F10)

- **Otimizações e orçamento de memória**: tesselação paralela em `rm_render` com `rayon` e projeção única por anel, eliminação de alocações por frame em `VectorRenderer` e `labels.rs`, comparação ASCII *zero-alloc* em `pick_feature_name`, poda automática de camadas removidas no `SpatialIndexCache`, limite de cache GPU ajustado para 256 tiles (`64 MB`) e estimadores de memória em `rm_core` / `rm_render`.
- **Instrumentação `tracing` e `Tracy`**: spans em importação, reprojeção, construção de `R-tree`, picking, tesselação e renderização. Execute com `--profile` ou `RUSTMAPS_PROFILE=1` para medir duração dos spans no console, ou compile com `--features tracy` para captura no profiler Tracy.
- **Benchmarks `criterion`**:
  - `cargo bench -p rm_render --bench tessellation` (`1.000`, `10.000` e `100.000` polígonos)
  - `cargo bench -p rm_io --bench import_shp` (`10.000` polígonos em `SIRGAS 2000 / UTM 23S`)
  - `cargo bench -p rm_core --bench spatial_query` (`10.000` e `100.000` feições — índice frio e consulta aquecida)
- **Licenças e atribuições**: `LICENSE-MIT`, `LICENSE-APACHE`, `about.toml`, `about.hbs`, script `scripts/generate-licenses.ps1` e `assets/THIRD_PARTY_LICENSES.txt` (520 componentes de terceiros), exibidos na janela **Sobre o RustMaps** (abas *Sobre*, *Atribuições de Dados* e *Licenças de Terceiros* com busca e cópia).
- **Empacotamento (`cargo-dist`) e verificação de orçamento**:
  - `dist-workspace.toml`, `wix/main.wxs` e `.github/workflows/release.yml` para geração de pacote portátil `.zip` e instalador `.msi`.
  - `.\scripts\verify-release-budget.ps1` valida todas as metas 1.0 (tamanho `< 30 MB`, startup `< 1000 ms`, pico de RAM `< 150 MB`, pipeline 100k polígonos `< 3000 ms`).
  - `.\scripts\package-portable.ps1` gera `dist\rustmaps-v1.0.0-x86_64-pc-windows-msvc.zip` e `dist\SHA256SUMS.txt`.

## Verificações finais

- `cargo fmt --all -- --check` → 0 diferenças
- `cargo clippy --workspace --all-targets -- -D warnings` → 0 avisos/erros
- `cargo test --workspace` → 146 testes passando, 0 falhas (1 ignorado)
- `cargo bench --workspace --no-run` (+ `--test` nos 3 benchmarks) → compilação e execução sem falhas
- `cargo build --release --locked` → `rustmaps.exe` com 26,11 MB (< 30 MB)
- `--self-test` → exit 0, tempo aquecido `107,6 ms` (< 1000 ms), pico de RAM headless `4,63 MB` (< 150 MB)
- `--check-budget` (100.000 polígonos SHP `SIRGAS 2000 / UTM 23S` → `WGS 84` + tesselação) → `389 ms` total (`241 ms` importação + `148 ms` tesselação, < 3000 ms)
- `scripts/package-portable.ps1` → `dist\rustmaps-v1.0.0-x86_64-pc-windows-msvc.zip` (`10,31 MB`) + `dist\SHA256SUMS.txt`

## Armazenamento local

- Meus Lugares (`GeoPackage`): `%APPDATA%\RustMaps\meus_lugares.gpkg`
- Catálogo de mapas base: `%APPDATA%\RustMaps\basemaps.json`
- Cache offline de tiles (padrão 5 GB, LRU sem expiração): `%LOCALAPPDATA%\RustMaps\cache.sqlite`

## Ambiente virtual de dependências (`.venv`)

O repositório inclui um ambiente virtual local para isolar o `CARGO_HOME` (cache de dependências e índices) em `.venv/cargo`, mantendo o diretório global do usuário limpo.

No PowerShell (na raiz do projeto):

```powershell
. .\activate.ps1
```

Para desativar o ambiente virtual na sessão atual:

```powershell
deactivate
```

## Comandos de desenvolvimento

Com o ambiente virtual ativado:

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo run -p rm_app
```

Para gerar o executável otimizado:

```powershell
cargo build --release
```

O binário final fica em `target/release/rustmaps.exe`.
