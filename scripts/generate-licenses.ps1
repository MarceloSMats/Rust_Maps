<#
.SYNOPSIS
    Gera assets/THIRD_PARTY_LICENSES.txt a partir do Cargo.lock (via cargo-about ou cargo metadata).
#>
[CmdletBinding()]
param(
    [string]$OutputPath = ""
)

$ErrorActionPreference = "Stop"
$repoRoot = Split-Path -Parent $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($OutputPath)) {
    $OutputPath = Join-Path $repoRoot "assets\THIRD_PARTY_LICENSES.txt"
}
Set-Location $repoRoot

. (Join-Path $repoRoot "activate.ps1")

$resolvedOut = [System.IO.Path]::GetFullPath($OutputPath)
$outDir = Split-Path -Parent $resolvedOut
if (-not (Test-Path $outDir)) {
    New-Item -ItemType Directory -Path $outDir -Force | Out-Null
}

# Prefere cargo-about quando instalado no ambiente; caso contrário gera o mesmo formato a partir de cargo metadata --locked.
$cargoAbout = Get-Command cargo-about -ErrorAction SilentlyContinue
if ($cargoAbout) {
    Write-Host "Gerando licenças com cargo-about..." -ForegroundColor Cyan
    & cargo about generate (Join-Path $repoRoot "about.hbs") -o $resolvedOut
    if ($LASTEXITCODE -eq 0) {
        Write-Host "Licenças geradas em $resolvedOut" -ForegroundColor Green
        exit 0
    }
    Write-Warning "cargo-about retornou código $LASTEXITCODE; usando fallback via cargo metadata."
}

Write-Host "Gerando licenças de terceiros via cargo metadata --locked..." -ForegroundColor Cyan
$metaJson = & cargo metadata --format-version 1 --locked
if ($LASTEXITCODE -ne 0) {
    throw "Falha ao executar cargo metadata --format-version 1 --locked"
}
$meta = $metaJson | ConvertFrom-Json

$pkgById = @{}
foreach ($pkg in $meta.packages) {
    $pkgById[$pkg.id] = $pkg
}

$nodeById = @{}
foreach ($node in $meta.resolve.nodes) {
    $nodeById[$node.id] = $node
}

# Percorre o grafo de dependências de runtime/build a partir dos membros do workspace (ignorando dev-dependencies).
$visited = New-Object System.Collections.Generic.HashSet[string]
$queue = New-Object System.Collections.Generic.Queue[string]
foreach ($memberId in $meta.workspace_members) {
    if ($visited.Add($memberId)) {
        $queue.Enqueue($memberId)
    }
}

while ($queue.Count -gt 0) {
    $current = $queue.Dequeue()
    $node = $nodeById[$current]
    if (-not $node) { continue }
    foreach ($dep in $node.deps) {
        $hasNonDev = $false
        if (-not $dep.dep_kinds -or $dep.dep_kinds.Count -eq 0) {
            $hasNonDev = $true
        } else {
            foreach ($dk in $dep.dep_kinds) {
                if ($dk.kind -ne "dev") {
                    $hasNonDev = $true
                    break
                }
            }
        }
        if ($hasNonDev -and $visited.Add($dep.pkg)) {
            $queue.Enqueue($dep.pkg)
        }
    }
}

$entries = @()
foreach ($pkgId in $visited) {
    $pkg = $pkgById[$pkgId]
    if (-not $pkg -or [string]::IsNullOrWhiteSpace($pkg.source)) {
        continue
    }
    $license = if ($pkg.license) { $pkg.license.Trim() } elseif ($pkg.license_file) { "Arquivo: $($pkg.license_file)" } else { "Ver repositório" }
    $repo = if ($pkg.repository) { $pkg.repository.Trim() } elseif ($pkg.homepage) { $pkg.homepage.Trim() } else { "" }
    $entries += [PSCustomObject]@{
        Name       = $pkg.name
        Version    = $pkg.version
        License    = $license
        Repository = $repo
    }
}

$sorted = $entries | Sort-Object Name, Version -Unique

$lines = New-Object System.Collections.Generic.List[string]
$lines.Add("# RustMaps — Licenças de Componentes de Terceiros")
$lines.Add("# Gerado automaticamente a partir do Cargo.lock (dependências de compilação e execução).")
$lines.Add("# Formato: NOME | VERSÃO | LICENÇA_SPDX | REPOSITÓRIO")
$lines.Add("")
foreach ($item in $sorted) {
    $lines.Add("$($item.Name) | $($item.Version) | $($item.License) | $($item.Repository)")
}

$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllLines($resolvedOut, $lines, $utf8NoBom)
Write-Host ("Gerado {0} com {1} componentes de terceiros." -f $resolvedOut, $sorted.Count) -ForegroundColor Green
