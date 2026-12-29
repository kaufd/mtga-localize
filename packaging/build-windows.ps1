# Builds a portable MTGA Overlay folder for Windows x64: overlay.exe (GUI) with cards.db next to it.
# usage: powershell -ExecutionPolicy Bypass -File packaging\build-windows.ps1 <cards-ru-v7.db> [output-folder]
#        packaging\build-windows.ps1 -WithoutDatabase [-Out <output-folder>]   (CI: no cards.db, added later)
#
# Only the exact v7 source database is accepted, by its pinned SHA256. schema_version 4 alone
# does not identify v7. The source is copied to cards.db in the bundle and the copy is checked
# against the same hash. The GUI subsystem comes from the windows_subsystem attribute in
# overlay/src/main.rs; no manual linker flags are added here.
[CmdletBinding(DefaultParameterSetName = 'Db')]
param(
    [Parameter(Mandatory = $true, Position = 0, ParameterSetName = 'Db')][string]$Database,
    [Parameter(Mandatory = $true, ParameterSetName = 'NoDb')][switch]$WithoutDatabase,
    [Parameter(Position = 1)][string]$Out
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$triple = 'x86_64-pc-windows-msvc'
$v7Sha256 = '75bb85058acc531f355d1f6ab07dde2f3f5f46b06add7a24537325dec692a746'

function Fail([string]$message) {
    [Console]::Error.WriteLine("error: $message")
    exit 1
}

# Absolute path relative to the PowerShell location, not the .NET current directory.
function Get-FullPath([string]$path) {
    [System.IO.Path]::GetFullPath([System.IO.Path]::Combine($PWD.ProviderPath, $path))
}

# True for files, folders and links, including broken links.
function Test-Exists([string]$path) {
    [int](New-Object System.IO.FileInfo $path).Attributes -ne -1
}

if ([Environment]::OSVersion.Platform -ne 'Win32NT') { Fail 'this script runs only on Windows' }
$arch = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
if ($arch -ne 'AMD64') { Fail "Windows x64 required, found $arch" }
$rustc = rustc -vV
if ($LASTEXITCODE -ne 0) { Fail 'rustc -vV failed' }
if ($rustc -notcontains "host: $triple") { Fail "MSVC Rust toolchain required (host $triple)" }

$root = Split-Path -Parent $PSScriptRoot
$out = if ($Out) { Get-FullPath $Out } else { Join-Path $root 'dist\MTGA Overlay' }

if (-not $WithoutDatabase) {
    $Database = Get-FullPath $Database
    if (-not (Test-Path -LiteralPath $Database -PathType Leaf)) { Fail "database not found: $Database" }
    $sourceHash = (Get-FileHash -LiteralPath $Database -Algorithm SHA256).Hash
    if ($sourceHash -ne $v7Sha256) {
        Fail "database is not the expected cards-ru-v7.db (sha256 $sourceHash, expected $v7Sha256)"
    }
}
if (Test-Exists $out) { Fail "output already exists, refusing to overwrite: $out" }

$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
$release = Join-Path ([System.IO.Path]::Combine($root, $target)) "$triple\release"

# Stage beside the output so the final rename stays on one volume.
$parent = Split-Path -Parent $out
New-Item -ItemType Directory -Force -Path $parent | Out-Null
$stage = Join-Path $parent ".mtga-overlay-build-$([guid]::NewGuid())"
New-Item -ItemType Directory -Path $stage | Out-Null

Push-Location -LiteralPath $root
try {
    # One command builds both packages. The GUI subsystem is set by the attribute in main.rs.
    cargo build --locked --offline --release -j 2 --target $triple -p builder -p overlay
    if ($LASTEXITCODE -ne 0) { Fail 'cargo build failed' }

    $bundle = Join-Path $stage 'MTGA Overlay'
    New-Item -ItemType Directory -Path $bundle | Out-Null
    $exe = Join-Path $bundle 'overlay.exe'
    Copy-Item -LiteralPath (Join-Path $release 'overlay.exe') -Destination $exe

    # PE header: machine must be x64 (0x8664), subsystem must be Windows GUI (2).
    $pe = [System.IO.File]::ReadAllBytes($exe)
    $header = [BitConverter]::ToInt32($pe, 0x3C)
    $machine = [BitConverter]::ToUInt16($pe, $header + 4)
    $subsystem = [BitConverter]::ToUInt16($pe, $header + 24 + 68)
    if ($machine -ne 0x8664 -or $subsystem -ne 2) {
        Fail ("overlay.exe is not an x64 GUI executable (machine 0x{0:X4}, subsystem {1})" -f $machine, $subsystem)
    }

    Copy-Item -LiteralPath (Join-Path $root 'overlay\resources\en.ftl') -Destination (Join-Path $bundle 'en.ftl')
    Copy-Item -LiteralPath (Join-Path $root 'overlay\resources\ru.ftl') -Destination (Join-Path $bundle 'ru.ftl')
    Copy-Item -LiteralPath (Join-Path $root 'LICENSE') -Destination (Join-Path $bundle 'LICENSE.txt')
    Copy-Item -LiteralPath (Join-Path $root 'overlay\resources\mana\LICENSE') -Destination (Join-Path $bundle 'Mana-LICENSE.txt')
    Copy-Item -LiteralPath (Join-Path $root 'vendor\gpui\LICENSE-APACHE') -Destination (Join-Path $bundle 'GPUI-LICENSE-APACHE.txt')

    if (-not $WithoutDatabase) {
        $copy = Join-Path $bundle 'cards.db'
        Copy-Item -LiteralPath $Database -Destination $copy

        # Audit the exact database placed into the folder before publishing it.
        & (Join-Path $release 'builder.exe') audit $copy
        if ($LASTEXITCODE -ne 0) { Fail 'audit failed; folder not published' }

        $copyHash = (Get-FileHash -LiteralPath $copy -Algorithm SHA256).Hash
        if ($copyHash -ne $v7Sha256) { Fail 'cards.db does not match the pinned v7 SHA256; folder not published' }
        Write-Output "cards.db sha256: $copyHash"
    }

    # Directory.Move refuses an existing destination, so a late output is never overwritten.
    try {
        [System.IO.Directory]::Move($bundle, $out)
    } catch {
        Fail "could not publish to $out (not overwritten): $($_.Exception.Message)"
    }
    Write-Output "packaged: $out"
} finally {
    Pop-Location
    if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
}
