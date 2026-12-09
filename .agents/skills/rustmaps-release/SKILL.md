---
name: rustmaps-release
description: >-
  Use this skill whenever finishing a feature, bugfix, or preparing a pre-release
  (X.Y.Z-rc.N) or release (X.Y.Z) in RustMaps, including versioning, license
  generation, quality/budget gates, README/CHANGELOG updates, portable ZIP
  packaging in dist/, and local Git commit/tag creation.
---

# Finalização de Alteração e Release — RustMaps

Procedimento padrão para fechar uma entrega no workspace `RustMaps` garantindo
consistência de versão, portões de qualidade/orçamento, artefatos em `dist/` e
histórico Git limpo.

## Passo 1 — Versionamento e Licenças

1. Definir a versão SemVer em `[workspace.package] version` no `Cargo.toml`:
   - Pré-release: `X.Y.Z-rc.N` (ex.: `0.9.1-rc.1`).
   - Release final: `X.Y.Z` (ex.: `0.9.1`).
2. Sincronizar `wix/main.wxs` (`Version="X.Y.Z"`): o instalador MSI exige versão
   numérica de 3 partes **sem** sufixo `-rc.N`.
3. Atualizar o fallback `$version` em `.github/workflows/release.yml` para a mesma
   versão do `Cargo.toml` (tags `v*` com `-` ativam `prerelease: true` no CI).
4. Registrar as mudanças em `CHANGELOG.md` (`## [X.Y.Z-rc.N] — AAAA-MM-DD (Pré-release)`
   ou `## [X.Y.Z] — AAAA-MM-DD`).
5. Sincronizar `Cargo.lock` offline e regenerar licenças de terceiros:
   ```powershell
   . .\activate.ps1
   cargo update --workspace --offline
   .\scripts\generate-licenses.ps1
   ```
   Confirme o total de componentes gerado em `assets/THIRD_PARTY_LICENSES.txt`.

## Passo 2 — Portões de Qualidade e Orçamento

Execute com `. .\activate.ps1`:

1. `cargo fmt --all -- --check` → 0 diferenças.
2. `cargo clippy --workspace --all-targets -- -D warnings` → 0 avisos/erros.
3. `cargo test --workspace` → 0 falhas.
4. `cargo build --release --locked` → gera `target\release\rustmaps.exe`.
5. `.\scripts\verify-release-budget.ps1 -SkipBuild` → valida e coleta métricas reais:
   - Executável `< 30 MB`
   - Inicialização `--self-test` aquecido `< 1000 ms`
   - Pico de RAM `--self-test` `< 150 MB`
   - Pipeline 100 mil polígonos (`--check-budget`) `< 3000 ms`

## Passo 3 — Documentação (`README.md`)

1. Atualizar o badge de versão (no Shields.io, escapar `-` como `--`, ex.: `0.9.1--rc.1`).
2. Atualizar o badge de tamanho do binário com o valor real do Passo 2.
3. Incluir destaques relevantes da versão nas tabelas de funcionalidades.
4. Atualizar a contagem de componentes de terceiros caso tenha mudado no Passo 1.
5. Atualizar a tabela **Metas de Desempenho** (`Atual (vX.Y.Z...)`) com as
   métricas reais obtidas por `verify-release-budget.ps1`.

## Passo 4 — Empacotamento Portátil (`dist/`)

1. Remover arquivos `.zip` de versões anteriores em `dist/` para evitar artefatos obsoletos.
2. Executar `.\scripts\package-portable.ps1 -SkipBuild` (gera
   `dist\rustmaps-v<versão>-x86_64-pc-windows-msvc.zip` e `dist\SHA256SUMS.txt`).
3. Atualizar `dist\RELEASE_NOTES.md` com:
   - Destaques da versão;
   - Tamanho exato do ZIP (MB e bytes) e hash SHA-256 de `dist\SHA256SUMS.txt`;
   - Contagem real de testes e métricas de qualidade/orçamento do Passo 2.

## Passo 5 — Commit Local e Tag Anotada (sem push automático)

1. Conferir `git status --short` (sem arquivos temporários; `dist/` permanece no `.gitignore`).
2. Criar commit atômico (todos os arquivos alterados juntos para manter cada commit compilável):
   ```powershell
   git add -A
   git commit -m "chore(release): Prepare pre-release v<versão>" # ou Release v<versão>
   git tag -a v<versão> -m "RustMaps v<versão> (pre-release)"
   ```
   *(No Windows, caso a sandbox bloqueie `.git/index.lock`, execute os comandos de escrita Git fora da sandbox.)*
3. **Nunca** executar `git push` sem solicitação explícita. Ao final, informe os
   artefatos gerados em `dist/` e o comando para publicação:
   ```powershell
   git push origin main --follow-tags
   ```
