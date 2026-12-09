# Regras do Workspace — RustMaps

## Ambiente Virtual e Cargo
- **Sempre** ative o ambiente virtual antes de qualquer comando `cargo` no PowerShell:
  ```powershell
  . .\activate.ps1
  ```
  Isso configura `CARGO_HOME` para `.venv\cargo` (dependências isoladas do sistema) e adiciona MSVC Build Tools + Windows SDK ao `PATH`.
- Execute `cargo fmt`, `cargo clippy`, `cargo test` e `cargo build` normalmente dentro da sandbox. Use rede apenas quando precisar baixar novas dependências (`cargo fetch`).

## Invariantes de Produto e Arquitetura
- **Nome**: `RustMaps` (binário `rustmaps.exe`).
- **Idioma**: toda a interface visível ao usuário deve estar em **PT-BR**, centralizada em `crates/rm_app/src/strings.rs`.
- **Fluxo de importação**: arquivos importados vão **direto para "Meus Lugares"** (não criar seção "Lugares Temporários").
- **Unidade agrária padrão**: **Alqueire Paulista** (`2,42 ha` / `24.200 m²`).
- **Fronteira de UI**: apenas `crates/rm_app` pode depender de `egui`, `eframe` ou `egui-wgpu`. Todos os demais crates (`rm_crs`, `rm_core`, `rm_store`, `rm_tiles`, `rm_render` e futuros crates de I/O, geometria e exportação) devem permanecer independentes de UI.

## Restrições de Dependências e APIs Pinadas
- **TLS / HTTP**: manter `reqwest 0.13` + `rustls 0.23` com `rustls-no-provider` e provedor `ring`. **Não** habilitar `aws-lc-rs` (exige CMake/NASM no Windows).
- **`egui 0.38`**: usar `Panel::top/bottom/left`, `show_collapsible`, `ui.close()`, `ctx.egui_wants_keyboard_input()`, `ui.make_persistent_id(...)` (`Id::new` está depreciado) e chamar `out.textures_delta.clear()` em testes headless.
- **`wgpu 30`**: informar `immediate_size: 0` em `PipelineLayoutDescriptor`, `buffers: &[Some(...)]` em `VertexState`, `multiview_mask: None` e `cache: None` em `RenderPipelineDescriptor`, e tratar o `Result` de `slice.get_mapped_range()`.
- **`rstar 0.14` / `geo-types 0.7`**: `locate_in_envelope_intersecting` recebe `AABB` por valor; `geo_types::Triangle` usa `.v1()`, `.v2()`, `.v3()`.
- **Qualidade de código**: o workspace aplica `clippy::pedantic` com `-D warnings` (atenção a `doc_markdown`, `similar_names`, `too_many_lines`, `assigning_clones`).

## Checklist de Verificação ao Concluir uma Fase

### Versionamento do Aplicativo (Obrigatório)
- Ao concluir uma entrega, correção ou trilha de trabalho, **sempre** incremente a versão SemVer em `[workspace.package] version` no `Cargo.toml`:
  - **PATCH (`X.Y.Z+1`)**: correções de bugs, ajustes internos ou melhorias incrementais.
  - **MINOR (`X.Y+1.0`)**: novas funcionalidades compatíveis com versões anteriores.
  - **MAJOR (`X+1.0.0`)**: somente quando solicitado explicitamente ou em mudanças incompatíveis.
- Para pré-releases, use sufixo `-rc.N` em `Cargo.toml` (`X.Y.Z-rc.N`) e no fallback de `.github/workflows/release.yml` (tags `v*` contendo `-` ativam `prerelease: true` no GitHub Actions).
- Mantenha `wix/main.wxs` (`Version="X.Y.Z"`) sempre numérico de 3 partes sincronizado com `X.Y.Z` (o MSI não aceita sufixo `-rc.N`).
- Registre as mudanças no `CHANGELOG.md`.
- Após atualizar `Cargo.toml`, execute `. .\activate.ps1; cargo update --workspace --offline` para sincronizar o `Cargo.lock` antes de rodar `--locked` ou `cargo build --release`.

### Portões de Qualidade e Release
1. Incrementar e sincronizar a versão do aplicativo (`Cargo.toml`, `wix/main.wxs`, `CHANGELOG.md` e `Cargo.lock` via `cargo update --workspace --offline`).
2. `. .\activate.ps1; cargo fmt --all -- --check` → 0 diferenças.
3. `. .\activate.ps1; cargo clippy --workspace --all-targets -- -D warnings` → 0 avisos/erros.
4. `. .\activate.ps1; cargo test --workspace` → 0 falhas.
5. `. .\activate.ps1; cargo build --release --locked` → `target\release\rustmaps.exe` < 30 MB.
6. `.\scripts\verify-release-budget.ps1 -SkipBuild` → valida `< 30 MB`, `--self-test` aquecido `< 1000 ms`, pico de RAM `< 150 MB` e `--check-budget` `< 3000 ms`.
7. Ao preparar pré-release, release ou empacotamento final, siga a skill `.agents/skills/rustmaps-release/SKILL.md` (licenças, `README.md`, pacote portátil em `dist/` e commit/tag local sem push automático).
