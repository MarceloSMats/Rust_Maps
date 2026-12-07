# Stack Tecnológica — RustMaps

## Linguagem, Toolchain e Regras de Compilação
- **Linguagem:** Rust (`edition = "2024"`, Cargo `resolver = "3"`, `version = "1.0.0"`, licença `MIT OR Apache-2.0`).
- **Toolchain:** `stable` com `rustfmt` (`max_width = 100`) e `clippy` (`rust-toolchain.toml`).
- **Segurança e Qualidade:** `unsafe_code = "deny"` em todo o workspace; `clippy::all` e `clippy::pedantic` com `-D warnings`.
- **Perfis de Build:** `dev` otimiza dependências externas (`opt-level = 2`); `release` e `dist` usam `opt-level = 3`, `lto = "fat"`, `codegen-units = 1`, `panic = "abort"`, `strip = true`.
- **Ambiente isolado:** `.venv\cargo` ativado via `. .\activate.ps1` no PowerShell (configura `CARGO_HOME`, MSVC Build Tools e Windows SDK).

## Arquitetura do Workspace (10 Crates)
- **Fronteira estrita de UI:** apenas `crates/rm_app` pode depender de `egui`, `eframe` ou `egui-wgpu`.
- `rm_core`: modelo de dados (`Feature`, `VectorLayer`, `Folder`, `GroundOverlay`), simbologia, rótulos, busca PT-BR, histórico de comandos (`WorkspaceCommand`), picking `R-tree` e estimadores de memória.
- `rm_crs`: reprojeção cartográfica (`proj4rs`, `crs-definitions`), `WebMercator`, grade de tiles e formatação `DD`/`GMS`/`UTM`.
- `rm_geom`: cálculos geodésicos `WGS 84` (`geographiclib-rs`), áreas agrárias (Alqueire Paulista/Mineiro), projeção `LocalAeqd`, `MakeValid` e 10 operações de análise espacial.
- `rm_io`: leitura/escrita vetorial (`SHP`/`.zip`, `KML`/`KMZ`, `GPKG`, `CSV`/`WKT`), detecção de codificação e `<NetworkLink>`.
- `rm_store`: persistência incremental transacional de "Meus Lugares" em `GeoPackage` interno (`meus_lugares.gpkg`).
- `rm_tiles`: catálogo de basemaps, clientes `XYZ`/`TMS`/`WMS`/`WMTS`/`WFS`, fila HTTP com `ETag`, Wayback, AWS Terrarium DEM, geocodificação (`Nominatim`/`Photon`) e cache `SQLite` LRU.
- `rm_render`: `trait Camera` + `Camera2D` (zoom contínuo até 23), `TileRenderer` e `VectorRenderer` (`wgpu`, RTC em `f32` a partir de `f64`, tesselação paralela `lyon` + `rayon`) e composição offscreen.
- `rm_export`: composição cartográfica e exportação `PNG`, `JPEG` e `PDF` híbrido.
- `rm_raster`: leitura sob demanda `GeoTIFF`/`COG`, pirâmide assíncrona em cache e perfil topográfico.
- `rm_app`: binário desktop `rustmaps.exe` (`eframe` + `egui`), strings PT-BR centralizadas em `strings.rs`, modos `--self-test`, `--check-budget`, `--profile` e feature opcional `tracy`.

## Dependências Pinadas e Restrições Críticas
- **UI:** `eframe 0.38` (com feature `"clipboard"` / `egui-winit/clipboard` + `arboard` para área de transferência nativa do SO), `egui 0.38`, `egui_extras 0.38`, `egui-phosphor 0.15`, `rfd 0.17` (usar `Panel::top/bottom/left`, `show_collapsible`, `ui.close()`, `ctx.egui_wants_keyboard_input()`, `ui.make_persistent_id(...)` e `out.textures_delta.clear()` em testes headless).
- **GPU & Tesselação:** `wgpu 30` (`immediate_size: 0`, `buffers: &[Some(...)]`, `multiview_mask: None`, `cache: None`, tratar `Result` de `get_mapped_range()`), `bytemuck 1.25`, `lyon_tessellation 1.0`, `rayon 1.12`.
- **Geometria & SRC:** `geo 0.34`, `geo-types 0.7` (`Triangle::v1/v2/v3`), `geographiclib-rs 0.2`, `rstar 0.14` (`locate_in_envelope_intersecting` por valor), `proj4rs 0.3`, `crs-definitions 0.6`.
- **I/O & Raster:** `shapefile 0.9`, `encoding_rs 0.8`, `quick-xml 0.42`, `zip 9`, `csv 1.4`, `wkt 0.15`, `tiff 0.11`, `image 0.25`.
- **Armazenamento & Rede:** `rusqlite 0.43` (`bundled`), `reqwest 0.13` + `rustls 0.23` com `rustls-no-provider` e provedor `ring` (**nunca** habilitar `aws-lc-rs`, pois exige CMake/NASM no Windows), `tokio 1`, `crossbeam-channel 0.5`, `directories 6`.
- **Observabilidade, Benchmarks & Distribuição:** `tracing 0.1`, `tracing-subscriber 0.3`, `tracing-tracy 0.11` (opcional, `--features tracy`), `criterion 0.5` (dev-only), `cargo-dist` (`dist-workspace.toml`), WiX (`wix/main.wxs`), `cargo-about` (`about.toml`, `about.hbs`), GitHub Actions (`ci.yml`, `release.yml`).
