# Plano de Implementação — Correção de Exclusão, Renomeação e Drag-and-Drop em "Meus Lugares"

## Fase 1: Comandos de Árvore e Agrupamento Atômico (`rm_core`) [checkpoint: 9f54b40]

- [x] Task: Implementar comando atômico `GroupNodesInFolder` em `rm_core` (b4728d7)
  - [x] Escrever testes unitários (Red) em `crates/rm_core/src/command.rs` cobrindo: agrupar duas camadas na raiz, agrupar nós de pais diferentes, preservação da ordem `[alvo, arrastado]`, desfazer/refazer (`Ctrl+Z`/`Ctrl+Y`) restaurando pais e índices originais exatos, e rejeição de ciclo (autoagrupamento ou descendente).
  - [x] Implementar `WorkspaceCommand::GroupNodesInFolder` (com construtor auxiliar em `WorkspaceCommand`) em `crates/rm_core/src/command.rs`, criando a nova pasta expandida na posição do alvo e movendo alvo e arrastado para dentro dela.
  - [x] Refatorar e confirmar que todos os testes em `rm_core` passam (`cargo test -p rm_core`).

- [x] Task: Garantir cálculo exato de índices em `MoveNode` e roundtrip de persistência (`rm_core` / `rm_store`) (9f54b40)
  - [x] Escrever testes unitários (Red) cobrindo movimentação para cima e para baixo no mesmo pai (sem erro off-by-one), movimentação para dentro de pasta (expandindo-a quando solicitado) e persistência `save`/`load` em `PlacesStore` após renomeação, exclusão e agrupamento em pasta.
  - [x] Ajustar helpers de cálculo de índice/movimentação e garantir `history.mark_dirty()` / revisão consistente para autosave em `meus_lugares.gpkg`.
  - [x] Verificar passagem completa de `cargo test -p rm_core -p rm_store`.

- [x] Task: Phase Verification & Checkpoint (Refer to workflow.md)

## Fase 2: Correção de Exclusão e Renomeação no Painel "Meus Lugares" (`rm_app`) [checkpoint: 492490b]

- [x] Task: Corrigir exclusão de camadas/pastas (modal de confirmação, limpeza de seleção e atalho `Delete`) (9af132f)
  - [x] Escrever testes headless com `egui::Context` (Red) em `crates/rm_app/src/places_panel.rs` validando: persistência do modal de confirmação entre múltiplos frames após acionar menu de contexto ou ícone de lixeira, cancelamento via botão **Cancelar** e `Esc`, confirmação via botão **Excluir** e `Enter`, preservação de `selected_features` de camadas não excluídas (corrigindo `f.id != *fid`), exclusão imediata de pasta vazia, reversão com `Ctrl+Z` e disparo via tecla `Delete` apenas fora de campos de texto.
  - [x] Corrigir o ciclo de vida de `state.pending_delete` em `crates/rm_app/src/places_panel.rs` (não chamar `.take()` antes da decisão do usuário), corrigir `state.selected_features.retain` (`f.id == *fid`), limpar `selected_node`/`renaming_node` quando afetados, adicionar suporte a `Enter`/`Esc` no modal e conectar o atalho `Delete` em `crates/rm_app/src/app.rs` / `places_panel.rs` respeitando `ctx.egui_wants_keyboard_input()`.
  - [x] Refatorar e confirmar que todos os testes de exclusão passam (`cargo test -p rm_app`).

- [x] Task: Corrigir renomeação inline (foco único, persistência em `Enter`/blur, cancelamento em `Esc` e `F2` unificado) (492490b)
  - [x] Escrever testes headless com `egui::Context` (Red) em `crates/rm_app/src/places_panel.rs` validando: início da renomeação via menu de contexto, botão lápis, `F2` e duplo-clique em pasta; persistência do novo nome ao pressionar `Enter`; persistência ao perder foco (clicar fora); cancelamento ao pressionar `Esc`; descarte de nomes vazios/só espaços; marcação de `dirty` no `CommandHistory`; e `Ctrl+Z`/`Ctrl+Y`.
  - [x] Substituir `edit.request_focus()` por controle de foco único (`rename_focus_pending: bool` em `PlacesPanelState`), ajustar lógica de commit (`Enter` ou `lost_focus()` sem `Esc`) e unificar o tratamento do atalho `F2` entre `crates/rm_app/src/app.rs` e `crates/rm_app/src/places_panel.rs`.
  - [x] Refatorar e confirmar que todos os testes de renomeação passam (`cargo test -p rm_app`).

- [x] Task: Phase Verification & Checkpoint (Refer to workflow.md)

## Fase 3: Drag-and-Drop Fluido e Criação de Pasta por Agrupamento (`rm_app`) [checkpoint: f6fc3c0]

- [x] Task: Implementar arraste pela linha inteira, 3 zonas de soltura com feedback visual e agrupamento em pasta (f6fc3c0)
  - [x] Escrever testes unitários e headless com `egui::Context` (Red) em `crates/rm_app/src/places_panel.rs` cobrindo: classificação das zonas verticais (25% superior = Antes, 50% central = Dentro/Agrupar, 25% inferior = Depois), prevenção de ciclos (próprio nó e descendentes), ajuste de índice ao mover para baixo no mesmo pai, soltura no centro de pasta (move para dentro e expande), soltura no centro de camada (dispara `GroupNodesInFolder`, seleciona a nova pasta e inicia renomeação inline) e soltura no cabeçalho **Meus Lugares** (move para raiz).
  - [x] Refatorar `draw_tree_node` em `crates/rm_app/src/places_panel.rs` para suportar arraste pela linha inteira preservando clique, duplo-clique, checkbox e caret; renderizar linha guia horizontal nas zonas Antes/Depois e destaque de borda/fundo na zona central; integrar `WorkspaceCommand::GroupNodesInFolder` ao soltar no centro de outra camada; adicionar eventuais strings PT-BR em `crates/rm_app/src/strings.rs`.
  - [x] Refatorar funções auxiliares mantendo conformidade com `clippy::pedantic` (`too_many_lines`, `too_many_arguments`) e verificar que todos os testes passam (`cargo test -p rm_app`).

- [x] Task: Verificação final do workspace e orçamento de release (f6fc3c0)
  - [x] Executar suíte completa de portões de qualidade: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo build --release --locked` e `scripts/verify-release-budget.ps1 -SkipBuild`.
  - [x] Conferir atendimento integral de todos os critérios de aceite da `spec.md`.

- [x] Task: Phase Verification & Checkpoint (Refer to workflow.md)

## Phase: Review Fixes

- [x] Task: Apply review suggestions dcfa1f7
