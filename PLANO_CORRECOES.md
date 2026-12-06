# Plano de Correções — RustMaps

## Instruções para o agente executor

Qualquer agente (ou pessoa) pode seguir este plano de forma autônoma:

1. **Leia primeiro** `AGENTS.md` (regras do workspace, invariantes e checklist) e `README.md` (visão dos crates). As regras do `AGENTS.md` têm precedência.
2. **Ambiente**: antes de qualquer `cargo`, no PowerShell da raiz do projeto, execute `. .\activate.ps1`. Não use `&&`/`||` (PowerShell 5.1); encadeie com `;` e confira `$LASTEXITCODE`. `rg` não está instalado: use `Select-String`.
3. **Ordem**: execute as seções 1 → 8. A seção 7 depende da 6 (seleção múltipla) e a 8 depende da 7. As demais são independentes entre si.
4. **Uma seção por vez**: implemente, verifique e só então marque os checkboxes (`- [ ]` → `- [x]`) deste arquivo. Não marque item que não foi verificado.
5. **Verificação ao concluir cada seção** (checklist final abaixo): `fmt`, `clippy -D warnings`, `test --workspace`; ao concluir tudo, também `build --release` e `--self-test`. Corrija qualquer falha antes de seguir.
6. **Invariantes que não podem ser violadas**:
   - Toda a interface em **PT-BR**, centralizada em `crates/rm_app/src/strings.rs`.
   - `egui`/`eframe`/`egui-wgpu` **somente** em `crates/rm_app`; `rm_core`, `rm_store`, `rm_tiles`, `rm_render`, `rm_io` etc. permanecem independentes de UI.
   - Arquivos importados vão direto para "Meus Lugares"; unidade agrária padrão: Alqueire Paulista (`2,42 ha`).
   - Não adicionar dependências fora do `Cargo.lock`; não habilitar `aws-lc-rs`.
   - `clippy::pedantic` com `-D warnings` (atenção a `too_many_lines`, `assigning_clones`, `doc_markdown`, `similar_names`, `map_unwrap_or`).
   - APIs pinadas: `egui 0.38` (`Panel::*`, `ui.close()`, `ui.make_persistent_id`), `wgpu 30`, `rstar 0.14`, `geo-types 0.7`.
7. **Mudanças de modelo (seção 7)**: novos campos em `rm_core`/`rm_store` devem usar `#[serde(default)]` e manter leitura de GeoPackage antigo.
8. **Testes**: adicione testes unitários/headless para cada comportamento novo (ex.: padrão `app::tests` com `ctx.run_ui` e `out.textures_delta.clear()`).
9. **Ao terminar**: atualize o `README.md` com as entregas e reporte os resultados medidos (testes, tamanho do `rustmaps.exe` < 30 MB, `--self-test` aquecido < 1000 ms).
10. **Se algo for ambíguo ou contradizer o código**, não improvise: registre a dúvida no final deste arquivo (seção "Dúvidas/Notas") e pergunte ao usuário.

## Decisões acordadas

Decisões acordadas na entrevista. Toda a UI em PT-BR (`crates/rm_app/src/strings.rs`) e a fronteira de crates do `AGENTS.md` deve ser mantida (`egui`/`eframe` apenas em `rm_app`).

## 1. Régua geodésica (linha/polígono)
- [x] Clique direito encerra a plotagem mantendo a medição já feita (sem o segmento até o cursor)
- [x] `ESC` encerra a plotagem com o mesmo comportamento
- [x] Novo clique esquerdo inicia uma nova medição
- [x] Segundo `ESC` (ou `ESC` sem plotagem em andamento) limpa a medição
- [x] Teste headless cobrindo encerrar/limpar

## 2. Overzoom em área rural (Esri World Imagery)
- [x] Reproduzir o tile em branco além do nível máximo real da região (área rural)
- [x] Corrigir o fallback para o tile pai (`coord.parent()`) quando o tile está indisponível/placeholder, para a imagem nunca sumir
- [x] Garantir filtragem bilinear no overzoom (zoom até 23)
- [x] Teste de regressão (`rm_tiles`/`rm_render`)

## 3. Clique direito em área vazia (somente ferramenta Navegar)
- [x] Popup na posição do clique com as coordenadas
- [x] Botão "Copiar coordenadas"
- [x] "Criar marcador aqui" abre mini-diálogo para nomear antes de criar (com desfazer/refazer)
- [x] Ferramentas de Régua e de desenho/edição mantêm o comportamento atual do botão direito
- [x] Strings PT-BR em `strings.rs`

## 4. Clique direito sobre uma feição (ferramenta Navegar)
- [x] Popup com a coordenada do ponto clicado
- [x] Polígono: área (m², ha, Alqueire Paulista) e perímetro
- [x] Linha: comprimento; ponto: apenas coordenada
- [x] "Abrir tabela de atributos" já posicionada/selecionando a feição
- [x] "Selecionar feição" e "Copiar coordenadas"
- [x] Strings PT-BR em `strings.rs`

## 5. Importação de Shapefile
- [x] `detect_format` / seletor de arquivos / arrastar-e-soltar reconhecem `.zip`
- [x] Extração do `.zip` (memória ou diretório temporário) e localização dos `.shp`
- [x] Vários `.shp` no `.zip`: importar todos como camadas na mesma pasta de Meus Lugares
- [x] `.shp` avulso continua funcionando; sem `.prj` pergunta o SRC como já ocorre
- [x] Teste de importação de `.zip` em `rm_io`

## 6. Seleção múltipla de feições
- [x] Modelo de seleção múltipla em `places_panel` (substitui `selected_feature` único)
- [x] `Ctrl`+clique adiciona/remove feições da seleção
- [x] `Shift`+arrastar desenha retângulo de seleção no mapa
- [x] Clique simples seleciona uma; clique em área vazia limpa a seleção
- [x] Destaque visual de todas as selecionadas no render
- [x] Ajustar ferramentas/atalhos que dependem de uma única feição selecionada

## 7. Estilo por seleção
- [x] Com feições selecionadas, estilo simples grava `style_override` só nelas
- [x] Sem seleção, estilo afeta toda a camada
- [x] Simbologia temática (categorizada/graduada) com seleção é gravada como `style_override` só nas selecionadas
- [x] Novo `label_override` por feição (ativado/campo/tamanho) em `rm_core`, com padrão na camada
- [x] Persistência de `label_override` no GeoPackage (`rm_store`) mantendo compatibilidade com arquivos antigos
- [x] Render de rótulos respeitando `label_override`
- [x] Desfazer/refazer para as novas edições de estilo

## 8. Quadro de estilo flutuante
- [x] Mover o menu de edição de estilo (`symbology_ui`) para uma janela flutuante (`egui::Window`) ancorada à direita, arrastável e com botão de fechar
- [x] Abrir pelo menu de contexto da camada ("Estilo…") e por botão no cabeçalho
- [x] Segue a seleção atual
- [x] Cabeçalho mostra "Editando: N feições selecionadas" ou "Toda a camada"
- [x] Strings PT-BR em `strings.rs`

## Checklist final (a cada fase, conforme `AGENTS.md`)
- [x] `. .\activate.ps1; cargo fmt --all -- --check` → 0 diferenças
- [x] `. .\activate.ps1; cargo clippy --workspace --all-targets -- -D warnings` → 0 avisos/erros
- [x] `. .\activate.ps1; cargo test --workspace` → 0 falhas
- [x] `. .\activate.ps1; cargo build --release` → `target\release\rustmaps.exe` < 30 MB (25.97 MB)
- [x] `--self-test` com exit 0 e tempo aquecido < 1000 ms (843 ms)
- [x] `README.md` atualizado com as entregas

## D�vidas/Notas

- (vazio)
