<#
.SYNOPSIS
  Prepare the pinned FFmpeg SDK and the four runtime DLLs used by dxgi_hw.
.DESCRIPTION
  Build tools use the full prefix. Distribution contains only the runtime DLLs
  required by that prefix (and its license/source notice). No global PATH
  changes are made. SourceDirectory is for a known, already installed local SDK.
#>
[CmdletBinding()]
param(
    [string]$SourceDirectory = '',
    [string]$Destination = ''
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$project = Split-Path -Parent $PSScriptRoot
if (-not $Destination) {
    $Destination = Join-Path $project 'dist\ffmpeg-sdk'
}
$Destination = [IO.Path]::GetFullPath($Destination)

$url = 'https://api.github.com/repos/FFmpeg-Builds/FFmpeg-Builds/releases/assets/940902470'
$expectedHash = 'AC1B7772BB456195705EF62E22C28C51EEC14E97F06A2EF4C33B7AF1A5A81581'
$requiredFiles = @(
    'include\libavcodec\avcodec.h',
    'include\libavformat\avformat.h',
    'include\libavutil\avutil.h',
    'include\libavutil\hwcontext_d3d11va.h',
    'lib\avcodec.lib',
    'lib\avformat.lib',
    'lib\avutil.lib',
    'bin\avcodec-63.dll',
    'bin\avformat-63.dll',
    'bin\avutil-61.dll',
    'bin\swresample-7.dll',
    'LICENSE.txt'
)

if ($SourceDirectory) {
    $sdk = [IO.Path]::GetFullPath($SourceDirectory)
} else {
    $temporary = [IO.Path]::GetTempPath()
    $archive = Join-Path $temporary 'cutgut-ffmpeg-sdk-68a85f0c.zip'
    $extractRoot = Join-Path $temporary 'cutgut-ffmpeg-sdk-68a85f0c'

    if (Test-Path $archive) {
        if ((Get-FileHash $archive -Algorithm SHA256).Hash -ne $expectedHash) {
            Remove-Item -LiteralPath $archive -Force
        }
    }
    if (-not (Test-Path $archive)) {
        Invoke-WebRequest -Uri $url -Headers @{ Accept = 'application/octet-stream'; 'User-Agent' = 'CutGut-release' } -OutFile $archive -UseBasicParsing
    }
    if ((Get-FileHash $archive -Algorithm SHA256).Hash -ne $expectedHash) {
        throw "FFmpeg SDK checksum mismatch: $archive"
    }

    $sdk = Join-Path $extractRoot 'ffmpeg-n9.1-latest-win64-lgpl-shared-9.1'
    if (-not (Test-Path (Join-Path $sdk 'include\libavcodec\avcodec.h'))) {
        New-Item -ItemType Directory -Force $extractRoot | Out-Null
        Expand-Archive -LiteralPath $archive -DestinationPath $extractRoot -Force
    }
}

if (-not (Test-Path $sdk -PathType Container)) {
    throw "FFmpeg SDK prefix not found: $sdk"
}
foreach ($relative in $requiredFiles) {
    $path = Join-Path $sdk $relative
    if (-not (Test-Path $path -PathType Leaf)) {
        throw "Incomplete FFmpeg SDK, missing: $path"
    }
}

# Do not accidentally turn the build source into a self-copy operation.
if ([IO.Path]::GetFullPath($sdk).TrimEnd('\') -ieq $Destination.TrimEnd('\')) {
    throw 'Destination must be different from the SDK source directory.'
}

$runtimeBin = Join-Path $Destination 'bin'
New-Item -ItemType Directory -Force $runtimeBin | Out-Null
foreach ($name in @('avcodec-63.dll', 'avformat-63.dll', 'avutil-61.dll', 'swresample-7.dll')) {
    Copy-Item (Join-Path $sdk "bin\$name") (Join-Path $runtimeBin $name) -Force
}
Copy-Item (Join-Path $sdk 'LICENSE.txt') (Join-Path $Destination 'LICENSE.txt') -Force

$sourceNotice = @"
FFmpeg 9.1 LGPL shared runtime for CutGut's dxgi_hw backend.
Download: $url
SHA-256: $expectedHash
FFmpeg source: https://github.com/FFmpeg/FFmpeg
Build recipes: https://github.com/FFmpeg-Builds/FFmpeg-Builds
The original LGPL license text is provided in LICENSE.txt in this directory.
"@
Set-Content -LiteralPath (Join-Path $Destination 'SOURCE.txt') -Value $sourceNotice -Encoding utf8

# These affect only this process and subsequent CI steps, never a global PATH.
$env:FFMPEG_DIR = $sdk
$env:FFMPEG_SDK = $Destination
if ($env:GITHUB_ENV) {
    "FFMPEG_DIR=$sdk" | Out-File -FilePath $env:GITHUB_ENV -Append -Encoding utf8
    "FFMPEG_SDK=$Destination" | Out-File -FilePath $env:GITHUB_ENV -Append -Encoding utf8
}

if (Test-Path 'C:\Program Files\LLVM\bin\libclang.dll') {
    $env:LIBCLANG_PATH = 'C:\Program Files\LLVM\bin'
    if ($env:GITHUB_ENV) {
        "LIBCLANG_PATH=$env:LIBCLANG_PATH" | Out-File -FilePath $env:GITHUB_ENV -Append -Encoding utf8
    }
} elseif (-not $env:LIBCLANG_PATH) {
    throw 'libclang.dll not found. Install LLVM or set LIBCLANG_PATH for the local build.'
}

Write-Host "FFmpeg SDK prepared: $sdk"
Write-Host "dxgi_hw runtime staged: $Destination"
