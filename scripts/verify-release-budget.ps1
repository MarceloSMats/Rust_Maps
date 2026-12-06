<#
.SYNOPSIS
    Verifica o cumprimento das metas de desempenho e orçamento de memória do RustMaps 1.0.
#>
[CmdletBinding()]
param(
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"
$repoRoot = Split-Path -Parent $PSScriptRoot
Set-Location $repoRoot

. (Join-Path $repoRoot "activate.ps1")

if (-not $SkipBuild) {
    Write-Host "Compilando release para verificação de orçamento..." -ForegroundColor Cyan
    & cargo build --release --locked
    if ($LASTEXITCODE -ne 0) {
        throw "Falha no cargo build --release --locked"
    }
}

$exePath = Join-Path $repoRoot "target\release\rustmaps.exe"
if (-not (Test-Path $exePath)) {
    throw "Executável não encontrado: $exePath"
}

# 1. Tamanho do executável (< 30 MB)
$exeBytes = (Get-Item $exePath).Length
$exeMb = [math]::Round($exeBytes / 1MB, 2)
Write-Host "[1/4] Tamanho do executável: $exeMb MB (meta < 30 MB)"
if ($exeBytes -ge 30 * 1024 * 1024) {
    throw "FALHA: executável >= 30 MB ($exeMb MB)"
}

# 2. Inicialização a frio / aquecida (< 1000 ms)
$null = & $exePath --self-test | Out-Null # aquecimento pós-link
$selfTime = Measure-Command {
    $selfOut = & $exePath --self-test | Out-String
}
if ($LASTEXITCODE -ne 0) {
    throw "FALHA: --self-test retornou código $LASTEXITCODE"
}
$selfMs = [math]::Round($selfTime.TotalMilliseconds, 1)
Write-Host "[2/4] Inicialização (--self-test aquecido): $selfMs ms (meta < 1000 ms)"
if ($selfMs -ge 1000) {
    throw "FALHA: inicialização >= 1000 ms ($selfMs ms)"
}

# 3. Pico / WorkingSet de RAM durante execução headless (--self-test) (< 150 MB)
$proc = Start-Process -FilePath $exePath -ArgumentList "--self-test" -PassThru -NoNewWindow
[long]$peakBytes = 0
try {
    while (-not $proc.HasExited) {
        $proc.Refresh()
        if ($proc.WorkingSet64 -gt $peakBytes) {
            $peakBytes = $proc.WorkingSet64
        }
        if ($proc.PeakWorkingSet64 -gt $peakBytes) {
            $peakBytes = $proc.PeakWorkingSet64
        }
        Start-Sleep -Milliseconds 15
    }
    $proc.WaitForExit()
    try {
        if ($proc.PeakWorkingSet64 -gt $peakBytes) {
            $peakBytes = $proc.PeakWorkingSet64
        }
    } catch { }
} finally {
    if (-not $proc.HasExited) {
        $proc.Kill()
        $proc.WaitForExit(3000) | Out-Null
    }
}
$ramMb = [math]::Round($peakBytes / 1MB, 2)
Write-Host "[3/4] Pico de RAM (--self-test): $ramMb MB (meta < 150 MB)"
if ($peakBytes -eq 0) {
    throw "FALHA: não foi possível capturar PeakWorkingSet64 do processo"
}
if ($ramMb -ge 150) {
    throw "FALHA: RAM >= 150 MB ($ramMb MB)"
}

# 4. Pipeline 100k polígonos: importação SHP + tesselação (< 3000 ms)
$budgetOut = (& $exePath --check-budget | Out-String).Trim()
if ($LASTEXITCODE -ne 0) {
    throw "FALHA: --check-budget retornou código $LASTEXITCODE"
}
Write-Host "[4/4] $budgetOut"
if ($budgetOut -match 'total_ms=(\d+)') {
    $totalMs = [int]$Matches[1]
    if ($totalMs -ge 3000) {
        throw "FALHA: pipeline 100k polígonos >= 3000 ms ($totalMs ms)"
    }
} else {
    throw "FALHA: saída inesperada de --check-budget: $budgetOut"
}

Write-Host "TODAS AS METAS DE ORCAMENTO 1.0 ATINGIDAS!" -ForegroundColor Green
