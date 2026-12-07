# Especificação — Correção do Clipboard do Sistema e Suporte a Coordenada UTM (GD / GMS / UTM)

## Visão Geral
Resolver dois problemas de usabilidade no **RustMaps**:
1. **Copiar e colar fora da aplicação:** atualmente `eframe = "0.38"` é compilado com `default-features = false` sem a feature `"clipboard"`, fazendo o `egui-winit` usar apenas uma área de transferência interna em memória. Como resultado, texto copiado no RustMaps não chega a outros aplicativos do sistema operacional e texto copiado fora não pode ser colado dentro do RustMaps.
2. **Opção de coordenada UTM junto a GD e GMS:** atualmente `CoordFormat` em `rm_crs` suporta apenas `DecimalDegrees` (GD) e `Dms` (GMS). Usuários técnicos brasileiros precisam visualizar, copiar e exportar coordenadas em **UTM** diretamente no fluxo principal (barra de status, popups de clique direito, preferências, busca e exportação cartográfica), com alternância rápida entre os três formatos.

## Requisitos Funcionais

### RF-01 — Área de Transferência Nativa do Sistema Operacional (Clipboard)
- **RF-01.1 (Feature `clipboard` em `eframe`):** Habilitar a feature `"clipboard"` em `eframe = "0.38"` no `Cargo.toml` da raiz do workspace (ativando `egui-winit/clipboard` + `arboard 3.7.0`, já presentes em `Cargo.lock` e `assets/THIRD_PARTY_LICENSES.txt`) e documentar a habilitação em `conductor/tech-stack.md`.
- **RF-01.2 (Copiar da aplicação para fora):** Toda ação que chama `ctx.copy_text(...)` (botão **Copiar** nos popups de coordenada e de feição, botão copiar no **Conversor de Coordenadas**, cópia de licenças na janela **Sobre**) e o atalho `Ctrl+C` / `Ctrl+X` em qualquer campo `TextEdit` deve gravar o texto na área de transferência nativa do Windows/SO.
- **RF-01.3 (Colar de fora para a aplicação):** O atalho `Ctrl+V` em qualquer campo `TextEdit` (barra de pesquisa de coordenadas/lugares, renomeação de camadas/pastas, tabela de atributos, conversor de coordenadas, diálogos OGC/WMS/WFS/basemaps) deve colar texto copiado de aplicativos externos.

### RF-02 — Formato de Coordenada UTM (`CoordFormat::Utm`)
- **RF-02.1 (Enum `CoordFormat`):**
  - Adicionar a variante `CoordFormat::Utm` em `crates/rm_crs/src/format.rs`.
  - Atualizar `CoordFormat::ALL` para `[Self::DecimalDegrees, Self::Dms, Self::Utm]`.
  - Definir rótulo em PT-BR (`CoordFormat::label`): `"UTM (WGS 84 / SIRGAS 2000)"` (mantendo `"Graus decimais"` e `"Graus, minutos e segundos"`).
  - Adicionar método `CoordFormat::next(self) -> Self` ciclando `DecimalDegrees -> Dms -> Utm -> DecimalDegrees`.
  - Garantir compatibilidade de serialização/desserialização `serde` com `AppSettings`.
- **RF-02.2 (Formatação UTM e projeção direta de alta performance):**
  - `format_lonlat(ll, CoordFormat::Utm)` deve formatar no padrão **Zona + Hemisfério (`N`/`S`) + Leste (`E`) e Norte (`N`) em metros com 2 casas decimais**, ex.: `23S  333288.45E  7394575.12N`.
  - Implementar a projeção direta Transversa de Mercator (elipsoide WGS 84 / compatível com SIRGAS 2000 a < 1 mm) em código puro dentro de `rm_crs` (sem instanciar `proj4rs::Proj` por frame), garantindo execução sem alocações pesadas no hot path de 60 FPS da barra de status.
  - A precisão deve concordar em `< 0,05 m` com `Reprojector::from_wgs84` (`EPSG:32723`, `EPSG:32620`, `EPSG:32631`, etc.) dentro da faixa válida de UTM (`-80.0° <= lat <= 84.0°`).
  - Para latitudes fora da cobertura UTM (`lat < -80.0` ou `lat > 84.0`), retornar fallback legível (graus decimais ou indicação clara de fora da faixa UTM com graus decimais, ex.: `"Fora da faixa UTM (-85.000000, 0.000000)"`), nunca `NaN` ou pânico.
- **RF-02.3 (Roundtrip com a busca):** O texto gerado por `format_lonlat(ll, CoordFormat::Utm)` (ex.: `23S  333288.45E  7394575.12N`) deve ser aceito diretamente por `parse_coord_query` em `crates/rm_app/src/parse_coord.rs`, recuperando a coordenada original com precisão `< 1e-4°` (permitindo copiar uma coordenada UTM do mapa/externo e colar na barra de busca).

### RF-03 — Integração na Interface e Alternância Rápida (`rm_app` e `rm_export`)
- **RF-03.1 (Preferências):** A opção **UTM** deve aparecer automaticamente no seletor **Formato de coordenadas** em **Preferências → Coordenadas** (`CoordFormat::ALL`) e persistir em `AppSettings`.
- **RF-03.2 (Barra de status interativa):** Na barra de status inferior (`draw_status_bar`), exibir a coordenada do cursor no formato ativo (`GD`, `GMS` ou `UTM`) em um controle clicável (com dica/tooltip PT-BR centralizada em `strings.rs`, ex.: `"Formato de coordenadas — clique para alternar (GD / GMS / UTM)"`) que ao clicar alterna imediatamente para `self.settings.coord_format.next()`.
- **RF-03.3 (Demais superfícies):** Popups de clique direito no mapa e em feições (exibição e botão **Copiar**), resultados da barra de busca (`search_panel.rs`) e exportação cartográfica (`rm_export/src/layout.rs`) devem refletir automaticamente `CoordFormat::Utm`.

## Requisitos Não Funcionais
- **RNF-01 (Fronteira de UI e Segurança):** `rm_crs` permanece 100% independente de `egui`/`eframe`; `unsafe_code = "deny"` mantido em todo o workspace; `clippy::pedantic` com `-D warnings`.
- **RNF-02 (PT-BR e `strings.rs`):** Todo texto visível ao usuário em `rm_app` deve permanecer centralizado em `crates/rm_app/src/strings.rs`.
- **RNF-03 (Orçamentos de Build e Desempenho):** Sem novas dependências fora do `Cargo.lock` atual; manter executável release `< 30 MB`, `--self-test < 1 s`, RAM `< 150 MB` e pipeline 100k polígonos `< 3 s`.
- **RNF-04 (Documentação do Stack):** Atualizar `conductor/tech-stack.md` registrando a feature `"clipboard"` em `eframe 0.38` antes/durante a implementação, conforme `conductor/workflow.md`.

## Critérios de Aceite
1. `cargo tree -p rm_app -e features -i egui-winit` confirma que a feature `clipboard` (`arboard`) está ativa em `eframe`/`egui-winit`.
2. Copiar uma coordenada (GD, GMS ou UTM) pelo botão **Copiar** no popup ou `Ctrl+C` em um campo de texto permite colar em aplicativos externos (ex.: Bloco de Notas); copiar texto fora e pressionar `Ctrl+V` dentro do RustMaps cola corretamente.
3. `CoordFormat::ALL` contém `[DecimalDegrees, Dms, Utm]` e `format_lonlat(ll, CoordFormat::Utm)` produz valores precisos (`< 0,05 m` vs `proj4rs` em hemisfério Sul e Norte) sem `NaN` nas regiões polares.
4. Colar a string gerada por `format_lonlat(ll, CoordFormat::Utm)` em `parse_coord_query` retorna `CoordInputKind::Utm` com a mesma posição (`< 1e-4°`).
5. Clicar na coordenada na barra de status alterna `DecimalDegrees → Dms → Utm → DecimalDegrees`; Preferências, popups, busca e exportação cartográfica (`rm_export`) exibem UTM corretamente quando selecionado.
6. `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` e `scripts/verify-release-budget.ps1` passam sem erros.

## Fora de Escopo
- Suporte a projeções polares UPS (Universal Polar Stereographic) para latitudes extremas (`< -80°` ou `> 84°`).
- Escolha de datum diferente de WGS 84 / SIRGAS 2000 (ex.: SAD69) na barra de status (permanece no **Conversor de Coordenadas**).
