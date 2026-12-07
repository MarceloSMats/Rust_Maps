# Plano de Implementação — Salvamento em Nova Camada/Pasta, Cor de Quadros Flutuantes e Ícone de Importar

## Fase 1: Comando Atômico de Agrupamento e Fluxo de Salvamento de Desenhos/Régua (`rm_core`, `rm_app`)

- [x] Task: Adicionar comando atômico `WorkspaceCommand::GroupNewLayerInFolder` em `rm_core` (ea9d7b1)
  - [x] Escrever testes unitários em `crates/rm_core/src/command.rs` cobrindo: agrupamento de camada existente na raiz com nova camada em uma nova pasta na mesma posição, agrupamento de camada já aninhada dentro de outra pasta, validação contra alvo inexistente ou pasta (retornando `None`), e ciclo completo `apply` → `revert` (`Ctrl+Z`) → `apply` (`Ctrl+Y`) preservando ordem, pais e camadas.
  - [x] Implementar o variante `WorkspaceCommand::GroupNewLayerInFolder`, construtor `WorkspaceCommand::group_new_layer_in_folder`, `apply` e `revert` em `crates/rm_core/src/command.rs`.
  - [x] Validar com `. .\activate.ps1; cargo test -p rm_core`.

- [x] Task: Atualizar salvamento de desenhos e medições em `crates/rm_app/src/draw_tools.rs` (c05d60d)
  - [x] Escrever testes unitários/headless em `crates/rm_app/src/draw_tools.rs` cobrindo:
    - pasta selecionada → cria nova camada com nome igual ao elemento dentro da pasta selecionada (expandida), mantendo a pasta selecionada para salvamentos subsequentes (testar Régua Linha/Polígono/Círculo e ferramentas Polígono/Caminho/Círculo/Marcador);
    - camada selecionada (na raiz e aninhada) → cria pasta atomicamente contendo `[camada_selecionada, nova_camada]`, seleciona a pasta e ativa renomeação inline (`renaming_node == Some(folder_id)`);
    - nenhum nó selecionado → cria nova camada na raiz de "Meus Lugares";
    - `Ctrl+Z` / `Ctrl+Y` desfaz e refaz em 1 passo tanto o salvamento em pasta/raiz quanto o agrupamento em nova pasta.
  - [x] Atualizar `commit_new_feature` (substituindo `resolve_or_create_target_layer`) para criar nova `VectorLayer` com nome do elemento e rotear conforme `places.selected_node` (`Folder` → `CreateLayer` na pasta; `Layer` → `GroupNewLayerInFolder` + `start_rename`; `None` → `CreateLayer` na raiz), removendo referências obsoletas a `DRAW_DEFAULT_LAYER` (e a constante não usada em `strings.rs`, se aplicável).
  - [x] Validar com `. .\activate.ps1; cargo test -p rm_app`.

- [ ] Task: Phase Verification & Checkpoint (Refer to workflow.md)

## Fase 2: Cor de Quadros Flutuantes/Balões, Ícone de Importar e Portões de Release (`rm_app`)

- [ ] Task: Diferenciar cor de fundo de quadros flutuantes e balões (`egui::Window`) em `crates/rm_app/src/theme.rs`
  - [ ] Escrever testes unitários em `crates/rm_app/src/theme.rs` verificando que:
    - no tema escuro (`ThemeMode::Dark`), `window_bg` e `visuals.window_fill` são estritamente mais claros que `panel` / `visuals.panel_fill`;
    - no tema claro (`ThemeMode::Light`), `window_bg` e `visuals.window_fill` são estritamente mais escuros que `panel` / `visuals.panel_fill`;
    - `Palette::map_overlay_bg` permanece inalterado em ambos os temas.
  - [ ] Adicionar `pub window_bg: Color32` em `Palette` (`#232328` no tema escuro, `#f2f2f5` no tema claro) e atualizar `configure_style` para usar `v.window_fill = p.window_bg` e `v.window_stroke = Stroke::new(1.0, p.border_strong)`.
  - [ ] Validar com `. .\activate.ps1; cargo test -p rm_app`.

- [ ] Task: Atualizar ícone "Importar" para seta apontada para baixo (`DOWNLOAD_SIMPLE`)
  - [ ] Escrever testes headless/unitários verificando que o ícone utilizado nos botões "Importar" da barra superior (`crates/rm_app/src/app.rs`) e do painel "Meus Lugares" (`crates/rm_app/src/places_panel.rs`) é `egui_phosphor::regular::DOWNLOAD_SIMPLE`.
  - [ ] Substituir `icons::UPLOAD_SIMPLE` por `icons::DOWNLOAD_SIMPLE` em `crates/rm_app/src/app.rs` e `crates/rm_app/src/places_panel.rs`.
  - [ ] Validar com `. .\activate.ps1; cargo test -p rm_app`.

- [ ] Task: Versionamento SemVer e verificação final de qualidade e release
  - [ ] Incrementar versão SemVer em `Cargo.toml`, sincronizar `wix/main.wxs` e atualizar `Cargo.lock` com `. .\activate.ps1; cargo update --workspace --offline`.
  - [ ] Executar os portões de qualidade completos:
    - `. .\activate.ps1; cargo fmt --all -- --check`
    - `. .\activate.ps1; cargo clippy --workspace --all-targets -- -D warnings`
    - `. .\activate.ps1; cargo test --workspace`
    - `. .\activate.ps1; cargo build --release --locked`
    - Teste de inicialização (`rustmaps.exe --self-test < 1000 ms`) e tamanho do binário `< 30 MB` (ou `verify-release-budget.ps1 -SkipBuild`).
  - [ ] Conferir atendimento integral de todos os critérios de aceite da `spec.md`.

- [ ] Task: Phase Verification & Checkpoint (Refer to workflow.md)
