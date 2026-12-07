<#
.SYNOPSIS
    Empacota o RustMaps para distribuição portátil no Windows (.zip + SHA256SUMS.txt).
#>
[CmdletBinding()]
param(
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
$repoRoot = Split-Path -Parent $PSScriptRoot
Set-Location $repoRoot

. (Join-Path $repoRoot "activate.ps1")

if (-not $SkipBuild) {
    Write-Host "Compilando RustMaps em modo release (--locked)..." -ForegroundColor Cyan
    & cargo build --release --locked
    if ($LASTEXITCODE -ne 0) {
        throw "Falha ao compilar cargo build --release --locked"
    }
}

$exePath = Join-Path $repoRoot "target\release\rustmaps.exe"
if (-not (Test-Path $exePath)) {
    throw "Binário não encontrado em $exePath"
}

$exeSizeBytes = (Get-Item $exePath).Length
$exeSizeMb = [math]::Round($exeSizeBytes / 1MB, 2)
if ($exeSizeBytes -ge 30 * 1024 * 1024) {
    throw "Executável excedeu o limite de 30 MB ($exeSizeMb MB)"
}

# Valida o self-test antes de empacotar.
$null = & $exePath --self-test | Out-Null
if ($LASTEXITCODE -ne 0) {
    throw "rustmaps.exe --self-test falhou com código $LASTEXITCODE"
}

$version = "1.0.0"
$cargoToml = Get-Content (Join-Path $repoRoot "Cargo.toml") -Raw
if ($cargoToml -match 'version\s*=\s*"([^"]+)"') {
    $version = $Matches[1]
}

$distDir = Join-Path $repoRoot "dist"
$stageName = "rustmaps-v$version-x86_64-pc-windows-msvc"
$stageDir = Join-Path $distDir $stageName
$zipPath = Join-Path $distDir "$stageName.zip"

if (Test-Path $stageDir) { Remove-Item $stageDir -Recurse -Force }
if (Test-Path $zipPath) { Remove-Item $zipPath -Force }
New-Item -ItemType Directory -Path (Join-Path $stageDir "assets") -Force | Out-Null

Copy-Item $exePath (Join-Path $stageDir "rustmaps.exe")
Copy-Item (Join-Path $repoRoot "README.md") (Join-Path $stageDir "README.md")
if (Test-Path (Join-Path $repoRoot "CHANGELOG.md")) {
    Copy-Item (Join-Path $repoRoot "CHANGELOG.md") (Join-Path $stageDir "CHANGELOG.md")
}
Copy-Item (Join-Path $repoRoot "LICENSE-MIT") (Join-Path $stageDir "LICENSE-MIT")
Copy-Item (Join-Path $repoRoot "LICENSE-APACHE") (Join-Path $stageDir "LICENSE-APACHE")
Copy-Item (Join-Path $repoRoot "assets\THIRD_PARTY_LICENSES.txt") (Join-Path $stageDir "assets\THIRD_PARTY_LICENSES.txt")
Copy-Item (Join-Path $repoRoot "assets\basemaps.json") (Join-Path $stageDir "assets\basemaps.json")

Add-Type -AssemblyName System.IO.Compression.FileSystem
[System.IO.Compression.ZipFile]::CreateFromDirectory(
    $stageDir,
    $zipPath,
    [System.IO.Compression.CompressionLevel]::Optimal,
    $false
)
Remove-Item $stageDir -Recurse -Force

$hash = (Get-FileHash -Path $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
$shaFile = Join-Path $distDir "SHA256SUMS.txt"
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllText($shaFile, "$hash  $stageName.zip`n", $utf8NoBom)

$zipSizeMb = [math]::Round((Get-Item $zipPath).Length / 1MB, 2)
Write-Host "Pacote portátil gerado: $zipPath ($zipSizeMb MB; EXE $exeSizeMb MB)" -ForegroundColor Green
Write-Host "SHA256: $hash" -ForegroundColor Cyan
