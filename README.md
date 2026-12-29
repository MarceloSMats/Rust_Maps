# RustMaps

<div align="center">

**Visualizador e editor geoespacial desktop offline-first, leve e rápido — estilo Google Earth Pro, 100% em Rust.**

[![Versão](https://img.shields.io/badge/version-0.11.0--rc.1-blue.svg)](https://github.com/MarceloSMats/Rust_Maps/releases)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-green.svg)](LICENSE-MIT)
[![Rust](https://img.shields.io/badge/rust-2024%20edition-orange.svg)](https://www.rust-lang.org)
[![Platform](https://img.shields.io/badge/platform-Windows%20x64-lightgrey.svg)](https://github.com/MarceloSMats/Rust_Maps/releases)
[![Build](https://img.shields.io/github/actions/workflow/status/MarceloSMats/Rust_Maps/release.yml?branch=main)](https://github.com/MarceloSMats/Rust_Maps/actions)
[![Tamanho](https://img.shields.io/badge/binary-26.53%20MB-brightgreen.svg)](https://github.com/MarceloSMats/Rust_Maps/releases)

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
| ---------------- | ----------- |
| **Mapa Web Mercator fluido** | Zoom contínuo até nível 23 com *overzoom bilinear* na GPU, rotação, inércia e grade geográfica |
| **Basemaps editáveis** | Catálogo com Esri World Imagery, OpenStreetMap, EOX Sentinel-2, Google (via URL customizada) e mais |
| **Imagens históricas** | Linha do tempo unificada com **Esri World Imagery Wayback** (filtro por alterações visuais locais) e **EOX Sentinel-2 Cloudless** (`10 m • anual`, 2016–2025+ embutido offline + `WMTSCapabilities.xml`), com atalho rápido **Usar EOX Sentinel-2** em `HTTP 403` |
| **Modo offline real** | Cache `SQLite` LRU passivo (padrão 5 GB, sem expiração) com revalidação `ETag` quando online |
| **Indicador de conectividade** | Status **Online / Offline (manual ou automático)** sempre visível na barra de status |
| **Redes corporativas** | Motor HTTP dual (`reqwest` + `WinHTTP` nativo) com `PAC`/`WPAD`, `AD SSO`, sessão `WinHTTP` dedicada no fallback `HTTP 403` (`Accept-Language`/`Referer`), proxy manual/SOCKS5, certificado CA e diagnóstico detalhado (`Server`/motivo) |

### 📂 Meus Lugares (Persistência Unificada)

- **GeoPackage transacional** (`%APPDATA%\RustMaps\meus_lugares.gpkg`) — salvamento automático atômico
- **Sem "Lugares Temporários"**: todo arquivo importado ou desenho criado vai direto para **Meus Lugares**
- Pastas, camadas, marcadores, rotas, polígonos, círculos e *Ground Overlays* organizados em árvore
- **Desfazer/Refazer universal** (`Ctrl+Z` / `Ctrl+Y`) em **toda** mutação: desenho, edição de vértices, importação, estilo, rótulo, exclusão, análise espacial

### 📥 Importação / Exportação Vetorial

| Formato | Importação | Exportação | Detalhes |
| --------- | :----------: | :----------: | ---------- |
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
- **Altitude do cursor na barra de status** — consulta assíncrona contínua ao lado das coordenadas (`Alt: <N> m`), priorizando DEM local com fallback **AWS Terrarium DEM** em cache `SQLite`/LRU e *debounce* online (~150 ms) respeitando o modo Offline

### ✏️ Edição, Simbologia e Análise

| Área | Funcionalidades |
| ------ | ----------------- |
| **Desenho** | Ponto, Linha, Polígono, Círculo, Retângulo, Texto — com *snapping* a vértices visíveis (~14 px) |
| **Edição de vértices** | Adicionar, remover, mover, *split*, *merge* — tudo com Desfazer/Refazer |
| **Simbologia** | Simples, **Categorizada** (valores únicos), **Graduada** (Intervalos Iguais, Quantis, Fisher-Jenks) |
| **Rótulos** | Expressão de campo, anti-colisão AABB, halo, offset, prioridade, override por feição |
| **Quadro de estilo flutuante** | Janela ancorada à direita, segue seleção, abre via menu de contexto/cabeçalho da camada |
| **Tabela de atributos** | Virtualizada (milhões de linhas), ordenação, filtro, seleção sincronizada com mapa, preenchimento automático de `latitude`, `longitude`, `utm` e `altitude_m` em novos marcadores (com sincronização em **Editar Vértices**) |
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
| -------- | --------------------- |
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
| -------- | ------ |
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
| ------ | ------------------- |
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

| Métrica | Meta | Atual (v0.11.0-rc.1) |
| --------- | ------ | --------------------- |
| **Tamanho do binário** | < 30 MB | **26.53 MB** ✅ |
| **RAM ociosa** (basemap aberto) | < 150 MB | **~5.45 MB (headless) / ~80 MB (GUI)** ✅ |
| **Startup** (`--self-test` aquecido) | < 1 s | **83.2 ms** ✅ |
| **Navegação** (100k feições) | 60 FPS | ✅ |
| **Import SHP 100k polígonos + tesselação** | < 3 s | **141 ms** ✅ |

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
```

Para gerar o executável otimizado:

```powershell
cargo build --release
```

O binário final fica em `target/release/rustmaps.exe`.
