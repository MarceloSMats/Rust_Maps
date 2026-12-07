# Especificação — Aderência na Régua Geodésica, Toggle por Legenda na Simbologia e Barra de Progresso na Importação

## 1. Visão Geral

Esta trilha adiciona três melhorias de produtividade e feedback visual no **RustMaps**:
1. **Aderência (snap) de vértices na Régua Geodésica**, facilitando medições precisas de áreas e arestas sobre polígonos já existentes no mapa.
2. **Toggle individual de visibilidade por categoria/faixa** nas simbologias **Categorizada** e **Graduada**, permitindo ligar e desligar subconjuntos de feições diretamente pelo editor de estilo da camada.
3. **Barra de progresso simples** na barra de status inferior ao lado do aviso `"Importando polígonos…"` durante a importação de grandes volumes de dados vetoriais.

## 2. Requisitos Funcionais

### RF-01 — Aderência (Snap) de Vértices na Régua Geodésica
- **Ativação**: Sempre que a ferramenta **Régua** (`ActiveTool::Ruler`, modos Linha, Polígono e Círculo) estiver ativa e o ponteiro do mouse passar sobre o mapa, o sistema busca o vértice mais próximo entre os **polígonos visíveis** (anéis externos e internos de `Polygon` e `MultiPolygon`) dentro de um raio de **14 px** em tela.
- **Respeito à visibilidade**: Camadas ocultas (`!layer.visible`) e feições pertencentes a categorias/faixas desligadas (RF-02) **não** devem gerar aderência.
- **Indicação visual e captura**:
  - Quando houver vértice candidato dentro do raio, o cursor da régua exibe um marcador visual destacado sobre o vértice capturado e o segmento/pré-visualização utiliza essa coordenada exata.
  - Ao clicar, o ponto gravado na régua (vértice de linha/polígono ou centro/raio do círculo) usa exatamente a coordenada WGS 84 do vértice aderido.
- **Desativação temporária**: Enquanto a tecla **`Alt`** estiver pressionada, o snap é ignorado temporariamente, permitindo clicar livremente em qualquer ponto próximo ao vértice.
- **Desempenho em grandes volumes**: A busca deve utilizar o índice espacial existente (`R-Tree` em `rm_core`) consultando apenas o envelope geográfico correspondente à janela de ~14 px ao redor do cursor (sem varredura linear sobre todas as feições do workspace).

### RF-02 — Toggle de Visibilidade por Categoria/Faixa na Simbologia
- **Modelo de dados (`rm_core`)**:
  - Adicionar `visible: bool` (padrão `true`, com `#[serde(default = "default_true")]` para retrocompatibilidade) em `CategoryRule` e `GraduatedClass`.
  - Expor método de avaliação de visibilidade da feição na simbologia (ex.: `Symbology::is_feature_visible(&self, feat: &Feature) -> bool`):
    - `Symbology::Single`: sempre `true`.
    - `Symbology::Categorized`: se a feição casar com uma `CategoryRule`, retorna `rule.visible`; se não casar com nenhuma regra (usa `default_style`), permanece visível (`true`).
    - `Symbology::Graduated`: se a feição casar com uma `GraduatedClass`, retorna `cls.visible`; se não casar com nenhuma faixa (usa `default_style`), permanece visível (`true`).
- **Interface no Editor de Estilo (`rm_app`)**:
  - Nos painéis de simbologia **Categorizada** e **Graduada** (`symbology_ui.rs`), exibir um toggle (`checkbox`) ao lado de cada legenda gerada para ligar/desligar a categoria ou classe.
  - A alteração deve passar pelo `CommandHistory` (`WorkspaceCommand::SetLayerSymbology`), suportando **Desfazer / Refazer (`Ctrl+Z` / `Ctrl+Y`)** e marcando o projeto como modificado (`dirty`).
  - Todas as strings/dicas visíveis devem ficar em PT-BR em `crates/rm_app/src/strings.rs`.
- **Propagação consistente no pipeline**:
  - **Renderização GPU (`rm_render`)**: feições cuja categoria/classe esteja desligada não são tesseladas/desenhadas.
  - **Seleção/Picking (`rm_core`)**: feições ocultas pela simbologia não são selecionáveis nem disparam hover/popup, nem snap da régua (RF-01).
  - **Rótulos (`rm_app::labels`)**: rótulos de feições ocultas pela simbologia não são desenhados.
  - **Exportação Cartográfica (`rm_export`)**: feições ocultas não são renderizadas no mapa exportado e suas respectivas entradas não aparecem na legenda exportada (ou respeitam o estado ativo).
  - **Persistência (`rm_store`)**: o campo `visible` de cada categoria/classe é salvo e restaurado no `.gpkg`, mantendo abertura intacta de projetos `.gpkg` legados sem o campo `visible`.

### RF-03 — Barra de Progresso Simples na Importação
- **Relato de progresso desacoplado de UI (`rm_io`)**:
  - Introduzir mecanismo leve de reporte de progresso em `rm_io` (ex.: `ImportProgress` ou callback `Fn(f32)` / `Arc<AtomicU32>` com fração `0.0..=1.0`, mantendo compatibilidade com as funções públicas existentes via variantes `_with_progress` ou campo opcional nas opções).
  - Reportar progresso real durante a leitura/reprojeção de registros/feições em **Shapefile**, **Shapefile ZIP**, **GeoPackage**, **CSV** e **KML/KMZ**, com throttling (sem alocações por feição nem gargalo em 100 mil polígonos).
- **Exibição na Barra de Status (`rm_app`)**:
  - Substituir o aviso estático atual na barra de status inferior durante importações ativas por: rótulo **`"Importando polígonos…"`** (centralizado em `strings.rs`) seguido imediatamente por uma **barra de progresso simples** (`egui::ProgressBar`) compacta, sem contagem numérica de feições.
  - Solicitar repintura (`ctx.request_repaint()`) de forma controlada conforme o progresso avança, garantindo animação fluida e desaparecimento imediato ao término (sucesso ou erro) da importação.
  - Caso haja múltiplas importações simultâneas, consolidar o progresso médio ativo até todas concluírem.

## 3. Requisitos Não Funcionais

- **Fronteira de UI**: apenas `crates/rm_app` depende de `egui`/`eframe`/`egui-wgpu`; `rm_core`, `rm_io`, `rm_render`, `rm_store` e `rm_export` permanecem 100% livres de dependências de UI.
- **Qualidade e Segurança**: `unsafe_code = "deny"`, `clippy::pedantic` com `-D warnings`, formatação `cargo fmt --all -- --check` limpa.
- **Orçamento de Performance 1.0**: manter executável `< 30 MB`, `--self-test < 1000 ms`, pico de RAM `< 150 MB` e pipeline de 100 mil polígonos `< 3000 ms` (incluindo o reporte de progresso sem regressão mensurável).

## 4. Critérios de Aceite

1. Com a Régua ativa e um polígono visível em tela, aproximar o cursor a ≤ 14 px de um vértice exibe o indicador de snap e registra a coordenada exata do vértice ao clicar; segurar `Alt` suprime o snap; vértices de camadas ou categorias ocultas não aderem.
2. Em uma camada com simbologia Categorizada ou Graduada, desmarcar o toggle de uma legenda oculta imediatamente as feições correspondentes no mapa, nos rótulos, no picking e na exportação cartográfica; remarcar restaura; `Ctrl+Z`/`Ctrl+Y` funciona; salvar e reabrir o `.gpkg` preserva os toggles; projetos `.gpkg` antigos abrem com todas as classes visíveis.
3. Ao importar um arquivo vetorial grande (Shapefile, ZIP, GeoPackage, CSV ou KML/KMZ), a barra de status exibe `"Importando polígonos…"` com a barra de progresso simples avançando ao lado até a conclusão, sem mostrar contagem de feições e sem degradar o tempo de importação de 100 mil polígonos.
4. Todos os testes unitários, de integração e headless do workspace passam com 0 falhas e `verify-release-budget.ps1` aprova todas as metas.

## 5. Fora de Escopo

- Snap em segmentos/arestas intermediárias ou em camadas de ponto/linha (escopo focado em vértices de polígonos visíveis).
- Sublista expansível de legendas na árvore "Meus Lugares" (os toggles vivem no editor de estilo da camada).
- Modal/card flutuante de importação ou botão de cancelamento de importação em andamento.
