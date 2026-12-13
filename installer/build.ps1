<#
.SYNOPSIS
    Builds CutGut.exe and the Inno Setup installer.

.DESCRIPTION
    The installer is intentionally not signed. It installs into
    %LOCALAPPDATA%\CutGut, so it does not need administrator rights.
    FFmpeg is not bundled; the app offers to download it on first launch.

.EXAMPLE
    .\installer\build.ps1
    .\installer\build.ps1 -SkipBuild
#>
[CmdletBinding()]
param(
    [switch]$SkipBuild
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$cargo = Join-Path $root 'cutgut-gui\Cargo.toml'
$version = (Select-String -Path $cargo -Pattern '^version\s*=\s*"([^"]+)"').Matches[0].Groups[1].Value

if (-not $SkipBuild) {
    cargo build --release --manifest-path (Join-Path $root 'cutgut-gui\Cargo.toml')
    if ($LASTEXITCODE -ne 0) {
        throw 'cargo build failed'
    }
}

$built = Join-Path $root 'cutgut-gui\target\release\cutgut-gui.exe'
if (-not (Test-Path $built)) {
    throw "Missing $built. Run without -SkipBuild first."
}
Copy-Item $built (Join-Path $root 'CutGut.exe') -Force

$candidates = @(
    (Join-Path $env:ProgramFiles 'Inno Setup 6\ISCC.exe'),
    (Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe'),
    (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe')
)
$iscc = $candidates | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) {
    throw 'Inno Setup 6 not found. Install it with: winget install JRSoftware.InnoSetup'
}

New-Item -ItemType Directory -Force (Join-Path $root 'dist') | Out-Null
& $iscc (Join-Path $PSScriptRoot 'CutGut.iss') "/DAppVersion=$version"
if ($LASTEXITCODE -ne 0) {
    throw 'Inno Setup failed'
}
Write-Host "Built dist\CutGut-Setup-$version.exe"
