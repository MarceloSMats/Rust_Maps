# RustMaps

<div align="center">

**Visualizador e editor geoespacial desktop offline-first, leve e rápido — estilo Google Earth Pro, 100% em Rust.**

[![Versão](https://img.shields.io/badge/version-0.9.0--rc.1-blue.svg)](https://github.com/MarceloSMats/Rust_Maps/releases)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-green.svg)](LICENSE-MIT)
[![Rust](https://img.shields.io/badge/rust-2024%20edition-orange.svg)](https://www.rust-lang.org)
[![Platform](https://img.shields.io/badge/platform-Windows%20x64-lightgrey.svg)](https://github.com/MarceloSMats/Rust_Maps/releases)
[![Build](https://img.shields.io/github/actions/workflow/status/MarceloSMats/Rust_Maps/release.yml?branch=main)](https://github.com/MarceloSMats/Rust_Maps/actions)
[![Tamanho](https://img.shields.io/badge/binary-26.2%20MB-brightgreen.svg)](https://github.com/MarceloSMats/Rust_Maps/releases)

[📥 **Download Latest Release**](https://github.com/MarceloSMats/Rust_Maps/releases/latest) • [📖 **Documentação**](#-documentação) • [🐛 **Reportar Bug**](https://github.com/MarceloSMats/Rust_Maps/issues) • [💡 **Solicitar Feature**](https://github.com/MarceloSMats/Rust_Maps/issues/new?template=feature_request.md)

</div>

---

## 🎯 Visão Geral

O **RustMaps** é um visualizador e editor geoespacial desktop **offline-first**, construído do zero em **Rust** com **egui** + **wgpu** para máxima performance nativa. A interface é **100% em Português do Brasil (PT-BR)**, projetada para engenheiros agrônomos, agrimensores, topógrafos, consultores ambientais/rurais e analistas GIS que precisam de uma ferramenta rápida, precisa e independente de conexão para trabalho em campo ou escritório.

> **Filosofia:** Desempenho nativo • Simplicidade operacional • Precisão geodésica • Independência de conectividade

---

## ✨ Principais Funcionalidades

### 🗺️ Navegação e Visualização
| Funcionalidade | Descrição |
|----------------|-----------|
| **Mapa Web Mercator fluido** | Zoom contínuo até nível 23 com *overzoom bilinear* na GPU, rotação, inércia e grade geográfica |
| **Basemaps editáveis** | Catálogo com Esri World Imagery, OpenStreetMap, EOX Sentinel-2, Google (via URL customizada) e mais |
| **Imagens históricas** | Linha do tempo **Esri World Imagery Wayback** para visualizar coberturas passadas |
| **Modo offline real** | Cache `SQLite` LRU passivo (padrão 5 GB, sem expiração) com revalidação `ETag` quando online |
| **Indicador de conectividade** | Status **Online / Offline (manual ou automático)** sempre visível na barra de status |

### 📂 Meus Lugares (Persistência Unificada)
- **GeoPackage transacional** (`%APPDATA%\RustMaps\meus_lugares.gpkg`) — salvamento automático atômico
- **Sem "Lugares Temporários"**: todo arquivo importado ou desenho criado vai direto para **Meus Lugares**
- Pastas, camadas, marcadores, rotas, polígonos, círculos e *Ground Overlays* organizados em árvore
- **Desfazer/Refazer universal** (`Ctrl+Z` / `Ctrl+Y`) em **toda** mutação: desenho, edição de vértices, importação, estilo, rótulo, exclusão, análise espacial

### 📥 Importação / Exportação Vetorial
| Formato | Importação | Exportação | Detalhes |
|---------|:----------:|:----------:|----------|
| **Shapefile (.shp / .zip)** | ✅ | ✅ | `.zip` com múltiplos `.shp` → camadas em pasta; detecção/seleção de codificação |
| **KML / KMZ** | ✅ | ✅ | Estilos, pastas, `GroundOverlay`, balões HTML, ícones embutidos, `<NetworkLink>` |
| **GeoPackage (.gpkg)** | ✅ | ✅ | Leitura/escrita nativa com reprojeção automática |
| **CSV / WKT** | ✅ | ✅ | Delimitador configurável, geometria WKT, reprojeção |
| **GeoJSON** | ✅ | ✅ | Via WFS ou arquivo local |

### 🛰️ Serviços OGC e Camadas Online
- **WMS** (1.1.1 / 1.3.0) — GetMap, GetFeatureInfo, reprojeção automática
- **WMTS** (1.0.0) — tiles pré-cacheados, múltiplos *matrix sets*
- **WFS** (1.1.0 / 2.0.0) — GeoJSON por tile, paginação, filtro BBOX
- **KML `<NetworkLink>`** — leitura em memória, atualização periódica, cache offline SQLite
- **Geocodificação** — Nominatim (OSM) e Photon (Komoot) com cache SQLite LRU offline

### 📊 Camadas Raster e DEM (GeoTIFF / COG)
- Leitura **sob demanda** (blocos/strips, overviews, worldfile `.tfw`/`.wld` + `.prj`)
- **Motor de pirâmide assíncrono** em SQLite (`RasterTileEngine`) com reprojeção para Web Mercator
- Estilos DEM: **Hipsométrico**, **Terreno**, **Escala de cinza**
- **Perfil de elevação geodésico** (`V`) — prioriza DEM local, fallback AWS Terrarium DEM, marcador sincronizado no mapa, exportação PNG do gráfico

### ✏️ Edição, Simbologia e Análise
| Área | Funcionalidades |
|------|-----------------|
| **Desenho** | Ponto, Linha, Polígono, Círculo, Retângulo, Texto — com *snapping* a vértices visíveis (~14 px) |
| **Edição de vértices** | Adicionar, remover, mover, *split*, *merge* — tudo com Desfazer/Refazer |
| **Simbologia** | Simples, **Categorizada** (valores únicos), **Graduada** (Intervalos Iguais, Quantis, Fisher-Jenks) |
| **Rótulos** | Expressão de campo, anti-colisão AABB, halo, offset, prioridade, override por feição |
| **Quadro de estilo flutuante** | Janela ancorada à direita, segue seleção, abre via menu de contexto/cabeçalho da camada |
| **Tabela de atributos** | Virtualizada (milhões de linhas), ordenação, filtro, seleção sincronizada com mapa |
| **Análise Geoespacial (10 ops)** | Buffer geodésico, Interseção, União, Diferença, Recorte, Dissolver, Centroide, Envoltória convexa, BBox, Simplificar (Douglas-Peucker / Visvalingam) |
| **Conversor de Coordenadas** (`K`) | DD ↔ GMS ↔ UTM (WGS 84 / SIRGAS 2000) — formato `ZONA[N/S] ESTE.xxE NORTE.xxN` |
| **Régua geodésica** | Distância, azimute, área, perímetro — *snap* a vértices, `Alt` ignora temporariamente |

### 🎨 Exportação Cartográfica Profissional
- **PNG / JPEG / PDF híbrido** (mapa raster embutido + moldura/textos vetoriais)
- Elementos: Título, Subtítulo, **Legenda automática** (respeita visibilidade por categoria/faixa), Barra de escala, Seta de norte, Coordenadas, Atribuição obrigatória
- Temas **Claro / Escuro** aplicados à exportação
- Layout A4/A3/Personalizado, orientação Retrato/Paisagem, DPI configurável

### 🔧 Ferramentas Avançadas
- **Busca unificada**: Coordenadas (DD, GMS, UTM), "Meus Lugares", Geocodificação online
- **Popup de clique direito** (ferramenta Navegar): coordenadas, área/perímetro/comprimento, "Selecionar feição", "Abrir tabela", "Criar marcador aqui"
- **Seleção múltipla**: `Ctrl`+clique adiciona/remove, `Shift`+arrastar retângulo, clique vazio limpa
- **Estilo por seleção**: `style_override` e `label_override` por feição, persistente no GeoPackage
- **Janela Sobre** com abas: *Sobre*, *Atribuições de Dados*, *Licenças de Terceiros* (526 componentes, busca e cópia)

---

## 👥 Público-Alvo

| Perfil | Casos de Uso Típicos |
|--------|---------------------|
| **Eng. Agrônomos / Agrimensores / Topógrafos** | Trabalho com bases brasileiras (SIGEF, CAR, IBGE em **SIRGAS 2000 / UTM / SAD69**), medições em **Alqueire Paulista (2,42 ha)** ou **Alqueire Mineiro/Goiano (4,84 ha)** |
| **Consultores Ambientais / Rurais** | Inspeção de campo offline, análise de APP/RL, geração de mapas para relatórios |
| **Analistas GIS / Usuários Técnicos** | Alternativa nativa e rápida a visualizadores pesados para edição rápida, análise espacial e exportação pronta para impressão |

---

## 📦 Instalação

### Opção 1: Download do Binário (Recomendado)
1. Acesse a [página de Releases](https://github.com/MarceloSMats/Rust_Maps/releases/latest)
2. Baixe `rustmaps-vX.Y.Z-x86_64-pc-windows-msvc.zip`
3. Extraia em uma pasta de sua escolha
4. Execute `rustmaps.exe` — **sem instalação, sem dependências externas**

### Opção 2: Instalador MSI (Windows)
1. Baixe `rustmaps-vX.Y.Z-x86_64.msi` na página de Releases
2. Execute e siga o assistente
3. Atalho no Menu Iniciar e associação de arquivos `.kml`/`.kmz`/`.gpkg` (opcional)

### Opção 3: Compilar do Fonte
```powershell
# Pré-requisitos: Rust 2024 edition (via rustup), Visual Studio Build Tools / MSVC
git clone https://github.com/MarceloSMats/Rust_Maps.git
cd Rust_Maps

# Ativa ambiente virtual isolado (configura CARGO_HOME em .venv/cargo)
. .\activate.ps1

# Build otimizado
cargo build --release --locked

# Executável em target/release/rustmaps.exe (~26 MB)
```

---

## 🚀 Início Rápido

1. **Abra o RustMaps** — mapa base Esri World Imagery carrega automaticamente
2. **Navegue**: Scroll = zoom, Arrastar = pan, `Shift`+Arrastar = rotação, `R` = reset norte
3. **Importe dados**: `Ctrl+I` ou menu *Arquivo → Importar* → selecione `.shp`, `.kml`, `.gpkg`, `.zip`, `.csv`
4. **Desenhe**: Barra de ferramentas superior → escolha ferramenta (Ponto, Linha, Polígono, Círculo) → clique no mapa
5. **Analise**: `A` abre **Análise Geoespacial** → escolha operação → configure parâmetros → *Executar*
6. **Meça**: Ferramenta **Régua** ou clique direito → *Medir distância/área* → `Alt` ignora *snap*
7. **Exporte mapa**: `Ctrl+Shift+S` → configure layout, legenda, escala → *Exportar PNG/JPG/PDF*
8. **Exporte camada**: `Ctrl+E` → escolha formato (SHP, KML, GPKG, CSV) → *Salvar*

---

## ⌨️ Principais Atalhos

| Atalho | Ação |
|--------|------|
| `Ctrl+I` | Importar arquivo/arquivo zip |
| `Ctrl+E` | Exportar camada vetorial |
| `Ctrl+Shift+S` | Exportar mapa cartográfico (PNG/JPG/PDF) |
| `Ctrl+Z` / `Ctrl+Y` | Desfazer / Refazer |
| `A` | Abrir **Análise Geoespacial** |
| `K` | Abrir **Conversor de Coordenadas / Ir para** |
| `V` | Abrir **Perfil de Elevação** |
| `F` | Enquadrar seleção / camada ativa |
| `Espaço` | Ferramenta **Navegar** (temporário) |
| `Delete` | Excluir seleção |
| `F2` / `Enter` | Renomear item em "Meus Lugares" |
| `Ctrl+F` | Focar barra de busca |
| `F11` | Alternar tela cheia |
| `Ctrl+,(vírgula)` | Abrir Configurações |

> **Dica:** Clique na coordenada da barra de status para alternar **DD → GMS → UTM → DD**.

---

## 📁 Locais de Dados e Configuração

| Item | Caminho (Windows) |
|------|-------------------|
| **Meus Lugares** (GeoPackage) | `%APPDATA%\RustMaps\meus_lugares.gpkg` |
| **Catálogo de basemaps** | `%APPDATA%\RustMaps\basemaps.json` |
| **Cache de tiles/geocoding** (SQLite LRU, 5 GB padrão) | `%LOCALAPPDATA%\RustMaps\cache.sqlite` |
| **Logs / Tracy profiles** | `%LOCALAPPDATA%\RustMaps\logs\` |

---

## 🏗️ Arquitetura do Workspace

O projeto segue arquitetura **modular com fronteira de UI estrita**:

```
crates/
├── rm_app       # 🖥️ UI (egui/eframe) — ÚNICO crate que depende de egui/wgpu
├── rm_core      # 🧠 Modelo: Feature, Layer, Folder, Symbology, Labels, R-tree, Undo/Redo, Busca
├── rm_crs       # 🌐 Reprojeção (proj4rs + EPSG/SIRGAS/SAD69), UTM auto, WebMercator, formatação
├── rm_geom      # 📐 Geodésia (geographiclib-rs): distância, área, buffer, 10 ops espaciais, Alqueire
├── rm_io        # 📥 Import/Export: SHP, KML/KMZ, GPKG, CSV/WKT, detecção encoding, NetworkLink
├── rm_store     # 💾 Persistência: Meus Lugares em GeoPackage transacional
├── rm_render    # 🎨 Render wgpu: tiles, vetores (simbologia/rótulos), câmera 2D, offscreen
├── rm_tiles     # 🗺️ Fontes: XYZ/TMS, WMS, WMTS, WFS, Wayback, Terrarium DEM, Geocodificação, Cache HTTP
├── rm_export    # 📄 Export cartográfico: PNG/JPEG/PDF híbrido, legenda, escala, norte, atribuição
└── rm_raster    # 🖼️ GeoTIFF/COG: leitura bloco, pirâmide SQLite, estilos DEM, perfil topográfico
```

> **Regra de ouro:** Apenas `rm_app` pode depender de `egui`, `eframe` ou `egui-wgpu`. Todos os demais crates são **independentes de UI** — testáveis em headless, reutilizáveis em CLI, WebAssembly ou backend.

---

## 🎯 Metas de Desempenho (Invariantes)

| Métrica | Meta | Atual (v0.9.0-rc.1) |
|---------|------|---------------------|
| **Tamanho do binário** | < 30 MB | **26.2 MB** ✅ |
| **RAM ociosa** (basemap aberto) | < 150 MB | **~4.6 MB (headless) / ~80 MB (GUI)** ✅ |
| **Startup** (`--self-test` aquecido) | < 1 s | **98.6 ms** ✅ |
| **Navegação** (100k feições) | 60 FPS | ✅ |
| **Import SHP 100k polígonos + tesselação** | < 3 s | **243 ms** ✅ |

---

## 🛠️ Desenvolvimento

### Comandos Essenciais (com `.venv` ativo)
```powershell
# Verificações de qualidade (CI roda estes)
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# Execução
cargo run -p rm_app

# Build release otimizado
cargo build --release --locked

# Benchmarks (criterion)
cargo bench -p rm_render --bench tessellation
cargo bench -p rm_io --bench import_shp
cargo bench -p rm_core --bench spatial_query

# Profiling
cargo run -p rm_app -- --profile          # tracing spans no console
cargo build -p rm_app --features tracy    # captura no profiler Tracy
```

### Variáveis de Ambiente Úteis
| Variável | Efeito |
|----------|--------|
| `RUSTMAPS_PROFILE=1` | Ativa tracing `debug` + spans de performance |
| `--self-test` | Teste headless de inicialização (exit code 0 = OK) |
| `--check-budget` | Benchmark completo de importação + tesselação 100k polígonos |

---

## 📋 Changelog e Versionamento

- **Changelog**: [CHANGELOG.md](CHANGELOG.md) — padrão [Keep a Changelog](https://keepachangelog.com/pt-BR/1.1.0/) + [SemVer](https://semver.org/lang/pt-BR/)
- **Versão atual**: `0.9.0-rc.1` (pré-release)
- **Política**: PATCH para correções, MINOR para features compatíveis, MAJOR apenas sob solicitação explícita

---

## 📄 Licença

Dual-licenciado sob **MIT** ou **Apache-2.0** — a sua escolha.

```
Copyright (c) 2024-presente Marcelo S. Matsumura

Licenciado sob a Licença MIT (LICENSE-MIT ou http://opensource.org/licenses/MIT)
ou sob a Licença Apache, Versão 2.0 (LICENSE-APACHE ou http://www.apache.org/licenses/LICENSE-2.0)
```

Todas as dependências de terceiros (526 componentes) têm licenças compatíveis — veja [`assets/THIRD_PARTY_LICENSES.txt`](assets/THIRD_PARTY_LICENSES.txt) ou a aba **Licenças de Terceiros** na janela **Sobre** do aplicativo.

---

## 🔗 Links Úteis

- **Repositório**: https://github.com/MarceloSMats/Rust_Maps
- **Releases / Downloads**: https://github.com/MarceloSMats/Rust_Maps/releases
- **Issues / Bug Tracker**: https://github.com/MarceloSMats/Rust_Maps/issues
- **Discussões**: https://github.com/MarceloSMats/Rust_Maps/discussions
- **Documentação técnica (conductor/)**: [conductor/index.md](conductor/index.md)

---

## 🙏 Agradecimentos

Construído com ecossistema Rust incrível: `egui`, `wgpu`, `proj4rs`, `geographiclib-rs`, `geo`/`geo-types`, `rstar`, `lyon_tessellation`, `rusqlite`, `reqwest`/`rustls`, `tokio`, `rayon`, `image`/`tiff`, `shapefile`, `quick-xml`, `csv`, `wkt`, `serde`, `tracing`/`tracy`, `criterion` e muitos outros.

---

<div align="center">

**Feito com ❤️ e Rust no Brasil** 🇧🇷

*RustMaps — Geoespacial nativo, offline-first, em PT-BR.*

</div>
