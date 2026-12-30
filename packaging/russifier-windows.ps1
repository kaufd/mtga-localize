# Builds a portable MTGA Russifier folder for Windows x64: MTGA Russifier.exe (tray icon), mtga-ru.exe
# (commands for a terminal) and package.db next to them.
# usage: powershell -ExecutionPolicy Bypass -File packaging\russifier-windows.ps1 <package.db> [output-folder]
#        packaging\russifier-windows.ps1 -WithoutPackage [-Out <output-folder>]   (CI: package.db is added later)
[CmdletBinding(DefaultParameterSetName = 'Package')]
param(
    [Parameter(Mandatory = $true, Position = 0, ParameterSetName = 'Package')][string]$Package,
    [Parameter(Mandatory = $true, ParameterSetName = 'NoPackage')][switch]$WithoutPackage,
    [Parameter(Position = 1)][string]$Out
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$triple = 'x86_64-pc-windows-msvc'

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

# PE header: machine must be x64 (0x8664), subsystem 2 is Windows GUI, 3 is console.
function Assert-Program([string]$path, [int]$expected) {
    $pe = [System.IO.File]::ReadAllBytes($path)
    $header = [BitConverter]::ToInt32($pe, 0x3C)
    $machine = [BitConverter]::ToUInt16($pe, $header + 4)
    $subsystem = [BitConverter]::ToUInt16($pe, $header + 24 + 68)
    if ($machine -ne 0x8664 -or $subsystem -ne $expected) {
        Fail ("{0}: machine 0x{1:X4}, subsystem {2}, expected x64 and {3}" -f $path, $machine, $subsystem, $expected)
    }
}

if ([Environment]::OSVersion.Platform -ne 'Win32NT') { Fail 'this script runs only on Windows' }
$arch = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
if ($arch -ne 'AMD64') { Fail "Windows x64 required, found $arch" }
$rustc = rustc -vV
if ($LASTEXITCODE -ne 0) { Fail 'rustc -vV failed' }
if ($rustc -notcontains "host: $triple") { Fail "MSVC Rust toolchain required (host $triple)" }

$root = Split-Path -Parent $PSScriptRoot
$out = if ($Out) { Get-FullPath $Out } else { Join-Path $root 'dist\MTGA Russifier' }

if (-not $WithoutPackage) {
    $Package = Get-FullPath $Package
    if (-not (Test-Path -LiteralPath $Package -PathType Leaf)) { Fail "package not found: $Package" }
}
if (Test-Exists $out) { Fail "output already exists, refusing to overwrite: $out" }

# The same directory whether or not the crate belongs to a workspace.
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
$target = [System.IO.Path]::Combine($root, $target)
$release = Join-Path $target "$triple\release"

# Stage beside the output so the final rename stays on one volume.
$parent = Split-Path -Parent $out
New-Item -ItemType Directory -Force -Path $parent | Out-Null
$stage = Join-Path $parent ".mtga-russifier-build-$([guid]::NewGuid())"
New-Item -ItemType Directory -Path $stage | Out-Null

$oldTarget, $oldFlags = $env:CARGO_TARGET_DIR, $env:RUSTFLAGS
Push-Location -LiteralPath (Join-Path $root 'russifier')
try {
    $env:CARGO_TARGET_DIR = $target
    # Static CRT: the portable programs must start without the VC++ Redistributable.
    $env:RUSTFLAGS = '-C target-feature=+crt-static'
    cargo build --locked --offline --release -j 2 --target $triple
    if ($LASTEXITCODE -ne 0) { Fail 'cargo build failed' }

    $bundle = Join-Path $stage 'MTGA Russifier'
    New-Item -ItemType Directory -Path $bundle | Out-Null
    $tray = Join-Path $bundle 'MTGA Russifier.exe'
    $console = Join-Path $bundle 'mtga-ru.exe'
    Copy-Item -LiteralPath (Join-Path $release 'mtga-ru-tray.exe') -Destination $tray
    Copy-Item -LiteralPath (Join-Path $release 'mtga-ru.exe') -Destination $console
    Assert-Program $tray 2
    Assert-Program $console 3
    Copy-Item -LiteralPath (Join-Path $root 'LICENSE') -Destination (Join-Path $bundle 'LICENSE.txt')
    if (-not $WithoutPackage) {
        Copy-Item -LiteralPath $Package -Destination (Join-Path $bundle 'package.db')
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
    $env:CARGO_TARGET_DIR, $env:RUSTFLAGS = $oldTarget, $oldFlags
    if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
}
