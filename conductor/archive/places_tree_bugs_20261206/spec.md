# Especificação — Correção de Exclusão, Renomeação e Drag-and-Drop em "Meus Lugares"

## Visão Geral
Corrigir três bugs críticos de usabilidade no gerenciamento da árvore de camadas e pastas do painel **Meus Lugares** (`crates/rm_app/src/places_panel.rs`, `crates/rm_app/src/app.rs` e `crates/rm_core/src/command.rs`):
1. Exclusão de camadas e pastas não efetiva pelo menu de contexto nem pelo ícone de lixeira.
2. Renomeação de camadas e pastas permite digitar, mas não persiste a alteração.
3. Movimentação (drag-and-drop) rígida e incompleta — não permite arrastar pela linha toda, carece de indicadores visuais claros, tem erro de índice ao mover para baixo no mesmo nível e não permite soltar uma camada sobre outra para criar uma pasta automaticamente.

Todas as operações devem preservar os invariantes do RustMaps: interface 100% em PT-BR (`strings.rs`), fronteira de UI isolada em `rm_app`, histórico global `WorkspaceCommand` (`Ctrl+Z` / `Ctrl+Y`) e salvamento transacional automático em `meus_lugares.gpkg`.

## Requisitos Funcionais

### RF-01 — Exclusão de Camadas e Pastas
- **RF-01.1 (Persistência do modal de confirmação):** Clicar em **Excluir** no menu de contexto de uma camada/pasta ou no ícone de lixeira (`icons::TRASH`) na barra de ações do nó selecionado deve abrir e **manter visível** o diálogo modal `Confirmar exclusão` para camadas e para pastas com filhos até que o usuário clique explicitamente em **Excluir**, clique em **Cancelar**, ou confirme/cancele via teclado.
- **RF-01.2 (Atalhos de teclado na exclusão):**
  - Pressionar `Delete` com um nó selecionado em **Meus Lugares** (quando `ctx.egui_wants_keyboard_input()` for `false` e não houver renomeação ou edição de feição/vértice interceptando a tecla) deve acionar o mesmo fluxo `delete_node`.
  - Com o modal de confirmação aberto, pressionar `Enter` deve confirmar a exclusão e `Esc` deve cancelar e fechar o modal.
- **RF-01.3 (Exclusão imediata de pasta vazia):** Pastas sem filhos continuam sendo excluídas imediatamente sem modal, registrando `WorkspaceCommand::DeleteNode`.
- **RF-01.4 (Limpeza consistente de estado):** Após confirmar a exclusão:
  - Executar `WorkspaceCommand::DeleteNode` (habilitando `Ctrl+Z` / `Ctrl+Y` e marcando `history` como sujo para autosave em `meus_lugares.gpkg`).
  - Limpar `state.selected_node` se apontar para o nó excluído ou qualquer descendente removido.
  - Limpar `state.renaming_node` e `state.pending_delete` caso refiram-se a nós excluídos.
  - Corrigir a limpeza de `state.selected_features`, mantendo apenas pares `(lid, fid)` que realmente existam no `WorkspaceState` (`l.features.iter().any(|f| f.id == *fid)`).

### RF-02 — Renomeação de Camadas e Pastas
- **RF-02.1 (Controle de foco único):** Ao iniciar a renomeação (via menu de contexto **Renomear**, ícone de lápis, atalho `F2`, duplo-clique em pasta, ou criação automática de nova pasta/camada), o campo `TextEdit` deve solicitar foco **uma única vez** na entrada do modo (com seleção do texto inicial ou cursor no fim), sem sobrescrever `surrender_focus()` nos frames seguintes.
- **RF-02.2 (Confirmação e cancelamento):**
  - Pressionar `Enter` confirma a renomeação.
  - Clicar fora do campo (perda de foco sem `Esc`) também confirma a renomeação.
  - Pressionar `Esc` cancela a renomeação e restaura o nome original sem registrar comando no histórico.
  - Nomes vazios ou compostos apenas por espaços são ignorados (não alteram o nome atual e encerram o modo de edição).
- **RF-02.3 (Persistência e histórico):** Quando o novo nome difere do anterior, executar `WorkspaceCommand::RenameNode { node_id, old_name, new_name }`, garantindo:
  - Atualização imediata na árvore, barra de propriedades e demais painéis.
  - Reversibilidade via `Ctrl+Z` / `Ctrl+Y`.
  - Marcação de `dirty` no `CommandHistory` para persistência automática em `meus_lugares.gpkg`.
- **RF-02.4 (Unificação do atalho `F2`):** Eliminar a duplicidade do tratamento de `F2` entre `app.rs` e `places_panel.rs` para evitar reinicialização indevida de `rename_buffer` durante a digitação.

### RF-03 — Movimentação Fluida (Drag-and-Drop) e Criação de Pasta por Agrupamento
- **RF-03.1 (Arraste pela linha inteira):** Permitir iniciar o arraste (`drag`) a partir de qualquer área da linha do nó (ícone de alça + rótulo), preservando clique simples para seleção, duplo-clique para enquadrar camada / renomear pasta, checkbox de visibilidade e botão de expandir/recolher da pasta.
- **RF-03.2 (Três zonas verticais de soltura por linha):** Durante o arraste sobre uma linha alvo (diferente do nó arrastado e sem formar ciclo):
  - **Zona superior (~25% da altura):** desenhar linha guia horizontal acima da linha alvo; ao soltar, mover o nó imediatamente **antes** do alvo no mesmo pai.
  - **Zona inferior (~25% da altura):** desenhar linha guia horizontal abaixo da linha alvo; ao soltar, mover o nó imediatamente **depois** do alvo no mesmo pai (ou como primeiro filho se o alvo for uma pasta expandida com filhos, evitando saltos visuais).
  - **Zona central (~50% da altura):** destacar toda a linha alvo com borda/fundo de destaque (`palette.accent`):
    - **Alvo é Pasta:** mover o nó arrastado para dentro da pasta alvo e expandir a pasta automaticamente (`expanded = true`).
    - **Alvo é Camada (e nó arrastado é Camada ou Pasta):** criar uma nova pasta (`strings::PLACES_DEFAULT_FOLDER`) na posição da camada alvo, mover a camada alvo e o nó arrastado para dentro dessa nova pasta (preservando a ordem `[alvo, arrastado]`), expandir a nova pasta, selecioná-la e ativar automaticamente o modo de renomeação inline para o usuário nomeá-la imediatamente.
- **RF-03.3 (Atomicidade no Desfazer/Refazer):** O agrupamento em nova pasta deve ser representado por um `WorkspaceCommand` atômico em `rm_core` (ex.: `GroupNodesInFolder`), de forma que um único `Ctrl+Z` desfaça a criação da pasta e restaure ambos os nós em seus pais e índices originais, e `Ctrl+Y` refaça a operação exatamente.
- **RF-03.4 (Correção de índice ao reordenar no mesmo pai):** Corrigir o cálculo de índice em `try_move_node` / `move_node` quando `old_parent == new_parent` e `old_index < new_index`, garantindo que soltar abaixo de um irmão coloque o nó exatamente na posição indicada pela linha guia (sem erro off-by-one).
- **RF-03.5 (Soltura na raiz e prevenção de ciclos):**
  - Manter o cabeçalho **Meus Lugares** como zona de soltura destacada para mover qualquer nó de volta à raiz.
  - Bloquear (sem exibir feedback válido de soltura e sem mutar estado) soltar um nó sobre si mesmo ou soltar uma pasta sobre qualquer um de seus próprios descendentes.

## Requisitos Não Funcionais
- **RNF-01 (Fronteira de UI):** Toda lógica de comando (`GroupNodesInFolder`, ajuste de `MoveNode`) deve residir em `rm_core` sem qualquer dependência de `egui`.
- **RNF-02 (PT-BR e `strings.rs`):** Qualquer novo texto visível ao usuário (ex.: tooltips ou rótulos de dica de soltura, se utilizados) deve ficar centralizado em `crates/rm_app/src/strings.rs`.
- **RNF-03 (Qualidade e Performance):** Zero avisos de `clippy::pedantic` (`-D warnings`), `unsafe_code = "deny"`, sem alocações pesadas por frame na árvore, e manutenção dos orçamentos de release (`< 30 MB`, `--self-test < 1 s`).
- **RNF-04 (Testabilidade):** Cobertura automatizada com testes unitários em `rm_core` e testes headless de `egui::Context` em `rm_app` validando os três cenários (exclusão com modal/teclado, renomeação com Enter/blur/Esc e persistência, drag-and-drop com reordenação e agrupamento em pasta + `Ctrl+Z`/`Ctrl+Y`).

## Critérios de Aceite
1. Clicar em **Excluir** no menu de contexto ou no ícone de lixeira de uma camada ou pasta com filhos mantém o modal aberto; clicar em **Cancelar** (ou `Esc`) preserva o nó; clicar em **Excluir** (ou `Enter`) remove o nó, limpa seleções órfãs e permite restaurar integralmente com `Ctrl+Z`.
2. Pressionar `Delete` com um nó selecionado aciona o mesmo fluxo de exclusão (sem interferir em campos de texto ativos).
3. Renomear uma camada ou pasta via menu de contexto, ícone de lápis, `F2` ou duplo-clique (em pasta) permite digitar livremente e **persiste** o novo nome tanto ao pressionar `Enter` quanto ao clicar fora, atualizando a árvore e salvando em `meus_lugares.gpkg` (sobrevivendo ao recarregamento do `PlacesStore`); pressionar `Esc` cancela sem alterar o nome.
4. Arrastar uma camada pela linha inteira sobre a borda superior/inferior de outro nó exibe a linha guia e move o item exatamente para a posição indicada (inclusive movendo para baixo no mesmo nível).
5. Arrastar uma camada sobre o centro de uma pasta destaca a pasta, move a camada para dentro dela e a expande.
6. Arrastar uma camada sobre o centro de outra camada destaca a camada alvo e cria uma nova pasta contendo ambas, abrindo a renomeação inline da nova pasta; um único `Ctrl+Z` desfaz a pasta e devolve ambas às posições originais.
7. `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` e `scripts/verify-release-budget.ps1` passam sem erros.

## Fora de Escopo
- Seleção múltipla de camadas na árvore (arrastar vários nós simultaneamente).
- Reordenação de camadas WMS/WMTS/WFS ou rasters locais na aba **Camadas** (o escopo é a árvore vetorial em **Meus Lugares**).
- Mudanças no formato de schema SQLite do `GeoPackage` (`meus_lugares.gpkg`).
