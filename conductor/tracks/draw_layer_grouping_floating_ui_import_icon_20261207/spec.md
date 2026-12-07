# Especificação — Salvamento em Nova Camada/Pasta, Cor de Quadros Flutuantes e Ícone de Importar

## 1. Visão Geral

Esta trilha implementa três melhorias de usabilidade e acabamento visual no **RustMaps**:
1. **Salvamento estruturado de desenhos e medições em "Meus Lugares"**: todo elemento criado pela régua geodésica ou pelas ferramentas de desenho passa a ser salvo como uma nova camada na pasta selecionada ou agrupado automaticamente em uma nova pasta quando uma camada estiver selecionada.
2. **Contraste sutil em quadros flutuantes e balões**: janelas flutuantes, balões informativos e popups (`egui::Window`) recebem fundo levemente diferente do padrão do aplicativo (mais claro no tema escuro, mais escuro no tema claro).
3. **Ajuste do ícone "Importar"**: alteração da seta do botão "Importar" para apontar para baixo (`DOWNLOAD_SIMPLE`), alinhando a metáfora visual de trazer dados para dentro do aplicativo.

## 2. Requisitos Funcionais

### RF-01 — Salvamento de Desenhos e Medições como Nova Camada e Agrupamento em Pasta
- **Abrangência**: aplica-se a todas as ferramentas de criação no mapa e salvamento da régua que passam pelo fluxo de criação de feições (`commit_new_feature` em `crates/rm_app/src/draw_tools.rs`):
  - **Régua geodésica** (`RulerMode::Line`, `RulerMode::Polygon`, `RulerMode::Circle`);
  - **Ferramentas de desenho**: **Polígono**, **Caminho**, **Círculo** e **Marcador** (incluindo criação de marcador pelo popup de coordenadas ou busca).
- **Nova camada por elemento salvo**:
  - Cada salvamento cria uma nova `VectorLayer` contendo a feição recém-gerada, com nome da camada igual ao nome da feição (ex.: `"Medição Linha 1"`, `"Medição Área 1"`, `"Medição Círculo 1"`, `"Polígono 1"`, `"Caminho 1"`, `"Círculo 1"`, `"Marcador 1"`, ou o nome informado pelo usuário no popup de marcador) e estilo preset (`LayerStyle::preset_for_index`).
- **Posicionamento na árvore "Meus Lugares"**:
  1. **Pasta selecionada (`places.selected_node` é `TreeNodeKind::Folder`)**:
     - Insere a nova camada ao final dos filhos da pasta selecionada (`WorkspaceCommand::CreateLayer { parent: Some(folder_id), index, layer }`).
     - Garante que a pasta fique expandida e mantém a pasta selecionada (permitindo salvar múltiplos elementos consecutivos diretamente na mesma pasta), selecionando a nova feição em `places.selected_features`.
  2. **Camada selecionada (`places.selected_node` é `TreeNodeKind::Layer`)**:
     - Executa um comando atômico `WorkspaceCommand::GroupNewLayerInFolder` (em `crates/rm_core/src/command.rs`) que:
       - cria uma nova pasta (`strings::PLACES_DEFAULT_FOLDER`, `"Nova pasta"`, `expanded = true`) na mesma posição (`parent`, `index`) da camada selecionada;
       - move a camada previamente selecionada para dentro da nova pasta (índice `0`);
       - insere a nova camada criada dentro da nova pasta (índice `1`).
     - Seleciona a nova pasta (`places.selected_node = Some(folder_id)`), inicia a renomeação inline da pasta (`places.start_rename(folder_id, workspace)` — comportamento idêntico ao arrastar uma camada sobre outra) e seleciona a nova feição em `places.selected_features`.
  3. **Nenhum nó selecionado (ou nó inexistente)**:
     - Insere a nova camada ao final da raiz de "Meus Lugares" (`parent: None`), seleciona o novo nó de camada (`places.selected_node = Some(new_node_id)`) e seleciona a nova feição em `places.selected_features`.
- **Desfazer / Refazer (`Ctrl+Z` / `Ctrl+Y`) e Persistência**:
  - Tanto `CreateLayer` quanto `GroupNewLayerInFolder` executam e desfazem em uma única operação atômica no `CommandHistory`: ao desfazer `GroupNewLayerInFolder`, a camada original retorna exatamente ao seu `parent` e `index` anteriores e a nova pasta e a nova camada são removidas; ao refazer, o agrupamento é restaurado integralmente.
  - A persistência transacional em `meus_lugares.gpkg` (`rm_store`) reflete automaticamente a nova hierarquia.
  - Remover o fallback legado de acúmulo na camada única `"Desenhos"` (limpando eventual constante não utilizada para manter `clippy::pedantic` sem avisos).

### RF-02 — Cor Diferenciada para Quadros Flutuantes e Balões (`egui::Window`)
- **Paleta (`crates/rm_app/src/theme.rs`)**:
  - Adicionar campo semântico `window_bg: Color32` em `Palette`:
    - **Tema escuro (`ThemeMode::Dark`)**: levemente mais claro que `panel` (`#18181b`) — `Color32::from_rgb(0x23, 0x23, 0x28)`.
    - **Tema claro (`ThemeMode::Light`)**: levemente mais escuro que `panel` (`#ffffff`) — `Color32::from_rgb(0xf2, 0xf2, 0xf5)`.
  - Em `configure_style`, configurar `v.window_fill = p.window_bg` e `v.window_stroke = Stroke::new(1.0, p.border_strong)`.
- **Escopo visual**:
  - Todas as janelas flutuantes, balões informativos e popups construídos com `egui::Window` (balão KML, régua geodésica, painel de estilo, popups de clique direito de coordenada/feição, perfil de elevação, tabela de atributos, conversor de coordenadas, análise espacial, diálogos de importação/exportação/configurações/sobre e confirmação de exclusão) passam a refletir a nova cor automaticamente em ambos os temas.
  - `Palette::map_overlay_bg` (barras de rascunho, linha do tempo Wayback, badges de escala/zoom/atribuição e banners sobre o mapa) permanece inalterado.

### RF-03 — Ícone de "Importar" com Seta para Baixo
- Substituir `icons::UPLOAD_SIMPLE` por `icons::DOWNLOAD_SIMPLE` (seta apontada para baixo) em:
  - botão "Importar" da barra superior de ferramentas (`crates/rm_app/src/app.rs`);
  - botão "Importar" do painel lateral "Meus Lugares" (`crates/rm_app/src/places_panel.rs`).

## 3. Requisitos Não Funcionais

- **Fronteira de UI**: apenas `crates/rm_app` depende de `egui`/`eframe`/`egui-wgpu`; `rm_core` permanece livre de dependências de UI.
- **Qualidade e Segurança**: `unsafe_code = "deny"`, `clippy::pedantic` com `-D warnings`, `cargo fmt --all -- --check` limpo.
- **Versionamento e Orçamento Release**: incrementar versão SemVer (`MINOR`) em `Cargo.toml`, sincronizar `wix/main.wxs` e `Cargo.lock`, mantendo executável release `< 30 MB` e `--self-test < 1000 ms`.

## 4. Critérios de Aceite

1. Com uma pasta selecionada em "Meus Lugares", salvar uma medição na régua (linha, polígono ou círculo) ou finalizar um desenho (polígono, caminho, círculo ou marcador) cria uma nova camada com o nome do elemento diretamente dentro da pasta selecionada, mantendo a pasta selecionada para salvamentos seguintes.
2. Com uma camada selecionada em "Meus Lugares", salvar uma medição na régua ou finalizar qualquer desenho cria atomicamente uma nova pasta na posição da camada selecionada contendo `[camada_anterior, nova_camada]`, seleciona a pasta e ativa a renomeação inline; `Ctrl+Z` restaura a árvore ao estado anterior em 1 passo e `Ctrl+Y` reaplica.
3. Sem nenhum nó selecionado, salvar uma medição ou desenho cria uma nova camada na raiz de "Meus Lugares".
4. Em tema escuro, `visuals.window_fill` é mais claro que `visuals.panel_fill`; em tema claro, `visuals.window_fill` é mais escuro que `visuals.panel_fill`; `map_overlay_bg` permanece inalterado.
5. Tanto o botão "Importar" na barra superior quanto o botão "Importar" em "Meus Lugares" exibem `icons::DOWNLOAD_SIMPLE` (seta para baixo).
6. Todos os testes unitários e headless do workspace passam com 0 falhas, `cargo fmt`/`cargo clippy` passam limpos e o build release atende aos portões de qualidade.

## 5. Fora de Escopo

- Alteração visual de `map_overlay_bg` (barras translúcidas e badges diretamente sobre o mapa).
- Alteração de fluxos de importação de arquivos externos (`.shp`, `.kml`, `.gpkg`, `.csv`), que continuam inserindo em "Meus Lugares" conforme o fluxo atual.
- Criação de diálogo modal para pedir nome antes de salvar cada desenho/medição.
