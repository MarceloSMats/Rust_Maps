# Plano de Implementação — Correção do Clipboard do Sistema e Suporte a Coordenada UTM (GD / GMS / UTM)

## Fase 1: Formatação UTM em `rm_crs` e Integração com Exportação/Busca [checkpoint: 5510894]

- [x] Task: Implementar `CoordFormat::Utm`, `CoordFormat::next()` e formatação UTM direta em `rm_crs` (cf75f8f)
  - [x] Escrever testes unitários (Red) em `crates/rm_crs/src/format.rs` cobrindo: `CoordFormat::ALL` contendo 3 formatos (`DecimalDegrees`, `Dms`, `Utm`), ciclo `next()` (`GD → GMS → UTM → GD`), precisão `< 0,05 m` da formatação UTM comparada a `Reprojector::from_wgs84` no hemisfério Sul (São Paulo `23S`, Brasília `23S`), hemisfério Norte (Boa Vista `20N`, Londres `30N`, Tóquio `54N`), limites de zona (`-180°` / `+180°`), e fallback seguro fora da faixa UTM (`lat < -80°` ou `lat > 84°`) sem `NaN`.
  - [x] Implementar a variante `CoordFormat::Utm`, `CoordFormat::ALL`, `CoordFormat::label()`, `CoordFormat::next()` e a projeção Transversa de Mercator WGS 84 direta (sem alocação de `Proj` por chamada) em `crates/rm_crs/src/format.rs`.
  - [x] Refatorar e confirmar passagem de `cargo test -p rm_crs` e `cargo clippy -p rm_crs --all-targets -- -D warnings`.

- [x] Task: Validar roundtrip UTM na busca (`parse_coord.rs`) e renderização na exportação cartográfica (`rm_export`) (5510894)
  - [x] Escrever testes unitários (Red/Verificação) em `crates/rm_app/src/parse_coord.rs` (garantindo que a saída de `format_lonlat(ll, CoordFormat::Utm)` seja reinterpretada por `parse_coord_query` com precisão `< 1e-4°`) e em `crates/rm_export/src/lib.rs` (garantindo que o layout cartográfico renderize com `CoordFormat::Utm` sem pânico).
  - [x] Ajustar `parse_coord.rs` ou `rm_export/src/layout.rs` se necessário para suportar o formato UTM gerado com fidelidade total.
  - [x] Verificar `cargo test -p rm_crs -p rm_export -p rm_app parse_coord`.

- [x] Task: Phase Verification & Checkpoint (Refer to workflow.md)

## Fase 2: Clipboard Nativo do Sistema (`eframe`), Alternância Rápida na Barra de Status e Orçamento de Release

- [x] Task: Habilitar área de transferência nativa do SO em `eframe` e atualizar `tech-stack.md` (5a894b9)
  - [x] Documentar a habilitação da feature `"clipboard"` (`egui-winit/clipboard` + `arboard`) em `eframe 0.38` no arquivo `conductor/tech-stack.md`.
  - [x] Adicionar `"clipboard"` às features de `eframe` no `Cargo.toml` da raiz do workspace e verificar offline com `cargo tree -p rm_app -e features -i egui-winit` que `egui-winit feature "clipboard"` e `arboard` estão ativos sem alterar `Cargo.lock` nem introduzir dependências não licenciadas.
  - [x] Executar `cargo check --workspace --all-targets` e `cargo test -p rm_app`.

- [x] Task: Adicionar alternância rápida `GD → GMS → UTM` na barra de status e testes headless (`rm_app`) (98147ec)
  - [x] Escrever testes headless com `egui::Context` (Red) em `crates/rm_app/src/app.rs` validando: exibição da coordenada em UTM na barra de status, clique na coordenada da barra de status ciclando `DecimalDegrees → Dms → Utm → DecimalDegrees`, exibição/cópia em UTM no popup de clique direito e presença das 3 opções em Preferências (`CoordFormat::ALL`).
  - [x] Adicionar string de dica/tooltip PT-BR em `crates/rm_app/src/strings.rs` (ex.: `STATUS_COORD_CLICK_HINT`) e atualizar `draw_status_bar` em `crates/rm_app/src/app.rs` para tornar o rótulo de coordenada clicável (com cursor apontador e tooltip) alternando `self.settings.coord_format = self.settings.coord_format.next()`.
  - [x] Refatorar e verificar passagem de `cargo test -p rm_app`.

- [x] Task: Verificação final do workspace e orçamento de release (98147ec)
  - [x] Executar suíte completa de portões de qualidade: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo build --release --locked` e `powershell -ExecutionPolicy Bypass -File .\scripts\verify-release-budget.ps1 -SkipBuild`.
  - [x] Conferir atendimento integral de todos os critérios de aceite da `spec.md`.

- [ ] Task: Phase Verification & Checkpoint (Refer to workflow.md)
