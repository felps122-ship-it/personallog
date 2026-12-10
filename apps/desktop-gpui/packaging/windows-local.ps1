[CmdletBinding()]
param(
    [string]$OutputDirectory,
    [switch]$SkipTests
)

$ErrorActionPreference = 'Stop'
$desktop = Split-Path $PSScriptRoot -Parent
$target = 'x86_64-pc-windows-msvc'
if (-not $IsWindows -and $env:OS -ne 'Windows_NT') {
    throw 'Run this script on Windows with Visual Studio C++ Build Tools and the Windows SDK installed.'
}
if (-not $OutputDirectory) { $OutputDirectory = Join-Path $desktop 'target/local-windows' }
$OutputDirectory = [System.IO.Path]::GetFullPath($OutputDirectory)

# Local packages must not take over an upstream channel's data or use its update feed.
Remove-Item Env:ANARLOG_CHANNEL -ErrorAction SilentlyContinue
Remove-Item Env:ORT_LIB_LOCATION -ErrorAction SilentlyContinue
Remove-Item Env:ORT_PREFER_DYNAMIC_LINK -ErrorAction SilentlyContinue
Remove-Item Env:CARGO_TARGET_DIR -ErrorAction SilentlyContinue
$env:APP_VERSION = '0.1.0-local'
$env:CARGO_PROFILE_DEV_DEBUG = '0'
$env:CARGO_PROFILE_TEST_DEBUG = '0'
if (Test-Path 'C:\Program Files\LLVM\bin\libclang.dll') {
    $env:LIBCLANG_PATH = 'C:\Program Files\LLVM\bin'
}

Push-Location $desktop
try {
    rustup show
    if ($LASTEXITCODE -ne 0) { throw 'The pinned Rust toolchain could not be installed.' }
    rustup target add $target
    if ($LASTEXITCODE -ne 0) { throw 'The Windows Rust target could not be installed.' }
    if (-not $SkipTests) {
        cargo test --locked --lib --target $target
        if ($LASTEXITCODE -ne 0) { throw 'Windows library tests failed.' }
    }
    cargo build --locked --release --bin desktop-gpui --target $target
    if ($LASTEXITCODE -ne 0) { throw 'The Windows desktop build failed.' }

    $crt = $null
    if ($env:VCToolsRedistDir) {
        $crt = Get-ChildItem -Path (Join-Path $env:VCToolsRedistDir 'x64/Microsoft.VC*.CRT') -Directory |
            Sort-Object FullName -Descending | Select-Object -First 1
    }
    if (-not $crt) {
        $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
        $vs = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
        if ($LASTEXITCODE -ne 0 -or -not $vs) { throw 'Visual Studio C++ redistributables were not found.' }
        $crt = Get-ChildItem -Path (Join-Path $vs 'VC/Redist/MSVC/*/x64/Microsoft.VC*.CRT') -Directory |
            Sort-Object FullName -Descending | Select-Object -First 1
    }
    if (-not $crt) { throw 'Install the Visual Studio C++ x64 build tools and redistributables.' }
    $binary = Join-Path $desktop "target/$target/release/desktop-gpui.exe"
    python (Join-Path $PSScriptRoot 'windows_local.py') --binary $binary --crt-dir $crt.FullName --output-dir $OutputDirectory
    if ($LASTEXITCODE -ne 0) { throw 'Windows portable packaging failed.' }
} finally {
    Pop-Location
}
