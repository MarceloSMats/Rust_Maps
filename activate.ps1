# Ativa o ambiente virtual Rust do projeto RustMaps (.venv\cargo)
# Uso no PowerShell: . .\activate.ps1

$script:_rmRepoRoot = $PSScriptRoot
$script:_rmVenvCargo = Join-Path $script:_rmRepoRoot ".venv\cargo"
$script:_rmVenvCargoBin = Join-Path $script:_rmVenvCargo "bin"

if (-not (Test-Path $script:_rmVenvCargoBin)) {
    New-Item -ItemType Directory -Path $script:_rmVenvCargoBin -Force | Out-Null
}

# Salva estado anterior apenas na primeira ativação
if (-not $env:_RM_VENV_ACTIVE) {
    $env:_RM_OLD_CARGO_HOME = if (Test-Path Env:CARGO_HOME) { $env:CARGO_HOME } else { "" }
    $env:_RM_OLD_PATH = $env:PATH
    $env:_RM_OLD_LIB = if (Test-Path Env:LIB) { $env:LIB } else { "" }
    $env:_RM_OLD_INCLUDE = if (Test-Path Env:INCLUDE) { $env:INCLUDE } else { "" }
    if (Test-Path Function:\prompt) {
        $function:_rm_old_prompt = $function:prompt
    }
    $env:_RM_VENV_ACTIVE = "1"
}

$env:CARGO_HOME = $script:_rmVenvCargo

# Prepara PATH com .venv\cargo\bin e toolchain do usuário (~/.cargo/bin)
$userCargoBin = Join-Path $env:USERPROFILE ".cargo\bin"
$pathParts = @($script:_rmVenvCargoBin, $userCargoBin)

# Detecta MSVC e Windows SDK via sistema de arquivos se link.exe ou LIB estiverem ausentes
$hasLink = Get-Command link.exe -ErrorAction SilentlyContinue
if (-not $hasLink -or [string]::IsNullOrWhiteSpace($env:LIB)) {
    $vsEditions = @("BuildTools", "Community", "Professional", "Enterprise")
    $msvcRoot = $null
    foreach ($ed in $vsEditions) {
        $candidate = "C:\Program Files (x86)\Microsoft Visual Studio\2022\$ed\VC\Tools\MSVC"
        if (Test-Path $candidate) {
            $msvcRoot = Get-ChildItem $candidate -Directory | Sort-Object Name -Descending | Select-Object -First 1
            if ($msvcRoot) { break }
        }
        $candidate64 = "C:\Program Files\Microsoft Visual Studio\2022\$ed\VC\Tools\MSVC"
        if (Test-Path $candidate64) {
            $msvcRoot = Get-ChildItem $candidate64 -Directory | Sort-Object Name -Descending | Select-Object -First 1
            if ($msvcRoot) { break }
        }
    }

    if ($msvcRoot) {
        $msvcBin = Join-Path $msvcRoot.FullName "bin\Hostx64\x64"
        $msvcLib = Join-Path $msvcRoot.FullName "lib\x64"
        $msvcInc = Join-Path $msvcRoot.FullName "include"
        if (Test-Path $msvcBin) { $pathParts += $msvcBin }
        $libParts = @()
        if (Test-Path $msvcLib) { $libParts += $msvcLib }
        $incParts = @()
        if (Test-Path $msvcInc) { $incParts += $msvcInc }

        $kitsBase = "C:\Program Files (x86)\Windows Kits\10"
        $kitsLibBase = Join-Path $kitsBase "Lib"
        if (Test-Path $kitsLibBase) {
            $sdkVer = Get-ChildItem $kitsLibBase -Directory |
                Where-Object { Test-Path (Join-Path $_.FullName "um\x64\kernel32.lib") } |
                Sort-Object Name -Descending |
                Select-Object -First 1
            if ($sdkVer) {
                $sdkBin = Join-Path $kitsBase "bin\$($sdkVer.Name)\x64"
                if (Test-Path $sdkBin) { $pathParts += $sdkBin }
                $umLib = Join-Path $sdkVer.FullName "um\x64"
                $ucrtLib = Join-Path $sdkVer.FullName "ucrt\x64"
                if (Test-Path $umLib) { $libParts += $umLib }
                if (Test-Path $ucrtLib) { $libParts += $ucrtLib }

                $incVer = Join-Path $kitsBase "Include\$($sdkVer.Name)"
                foreach ($sub in @("ucrt", "um", "shared")) {
                    $p = Join-Path $incVer $sub
                    if (Test-Path $p) { $incParts += $p }
                }
            }
        }

        if ($libParts.Count -gt 0) {
            $env:LIB = ($libParts -join ";") + $(if ($env:LIB) { ";" + $env:LIB } else { "" })
        }
        if ($incParts.Count -gt 0) {
            $env:INCLUDE = ($incParts -join ";") + $(if ($env:INCLUDE) { ";" + $env:INCLUDE } else { "" })
        }
    }
}

$env:PATH = ($pathParts -join ";") + ";" + $env:PATH

function global:deactivate {
    if ($env:_RM_VENV_ACTIVE) {
        if ([string]::IsNullOrEmpty($env:_RM_OLD_CARGO_HOME)) {
            Remove-Item Env:CARGO_HOME -ErrorAction SilentlyContinue
        } else {
            $env:CARGO_HOME = $env:_RM_OLD_CARGO_HOME
        }
        $env:PATH = $env:_RM_OLD_PATH
        if ([string]::IsNullOrEmpty($env:_RM_OLD_LIB)) {
            Remove-Item Env:LIB -ErrorAction SilentlyContinue
        } else {
            $env:LIB = $env:_RM_OLD_LIB
        }
        if ([string]::IsNullOrEmpty($env:_RM_OLD_INCLUDE)) {
            Remove-Item Env:INCLUDE -ErrorAction SilentlyContinue
        } else {
            $env:INCLUDE = $env:_RM_OLD_INCLUDE
        }
        if (Test-Path Function:\_rm_old_prompt) {
            $function:prompt = $function:_rm_old_prompt
            Remove-Item Function:\_rm_old_prompt -ErrorAction SilentlyContinue
        }
        Remove-Item Env:_RM_OLD_CARGO_HOME, Env:_RM_OLD_PATH, Env:_RM_OLD_LIB, Env:_RM_OLD_INCLUDE, Env:_RM_VENV_ACTIVE -ErrorAction SilentlyContinue
    }
    Remove-Item Function:\deactivate -ErrorAction SilentlyContinue
}

function global:prompt {
    $orig = if (Test-Path Function:\_rm_old_prompt) { & $function:_rm_old_prompt } else { "PS $($executionContext.SessionState.Path.CurrentLocation)> " }
    "(rustmaps) $orig"
}

Write-Host "Ambiente virtual RustMaps ativado (CARGO_HOME=$env:CARGO_HOME)" -ForegroundColor Cyan
