<#
.SYNOPSIS
Build (if needed) and run Fotella in the foreground, for testers on Windows.

.DESCRIPTION
Checks the Rust toolchain, builds through scripts/build-app.sh (the supported
build) using Git for Windows bash, then opens the folder. Works from any
directory; the repo is located from this script's path. Honours
CARGO_TARGET_DIR. Nothing is deleted or cleaned. The index and thumbnails
live in the user cache directory; edits write a sidecar beside the photo.

.PARAMETER Folder
Photo folder to open (default: your Pictures folder).

.PARAMETER Release
Optimised build (slower first build).

.EXAMPLE
powershell -ExecutionPolicy Bypass -File .\run-fotella.ps1 [-Release] [folder]
#>
param(
    [Parameter(Position = 0)][string]$Folder,
    [switch]$Release
)
$ErrorActionPreference = 'Stop'

# Must match `rust-version` in Cargo.toml.
$MinRust = '1.95'

function Show-Usage {
    Write-Host 'Usage: powershell -ExecutionPolicy Bypass -File .\run-fotella.ps1 [-Release] [folder]'
}

function Fail([string]$Message, [switch]$Usage) {
    [Console]::Error.WriteLine("error: $Message")
    if ($Usage) { Show-Usage }
    exit 1
}

# Resolve the folder against the caller's location before anything else.
if (-not $Folder) {
    $pictures = [Environment]::GetFolderPath('MyPictures')
    if ($pictures -and (Test-Path -LiteralPath $pictures -PathType Container)) {
        $Folder = $pictures
    } else {
        Fail 'no folder given and the Pictures folder does not exist' -Usage
    }
}
$callerPath = Join-Path (Get-Location).ProviderPath $Folder
if ([System.IO.Path]::IsPathRooted($Folder)) { $callerPath = $Folder }
if (-not (Test-Path -LiteralPath $callerPath -PathType Container)) {
    Fail "not a directory: $Folder"
}
$Folder = (Resolve-Path -LiteralPath $callerPath).ProviderPath

$root = $PSScriptRoot

# OS detection: $IsWindows is undefined on Windows PowerShell 5.1.
$onWindows = $false
if ($PSVersionTable.PSEdition -eq 'Desktop') { $onWindows = $true }
elseif ((Get-Variable -Name IsWindows -ValueOnly -ErrorAction SilentlyContinue)) { $onWindows = $true }
$osName = 'unknown'
if ($onWindows) { $osName = 'Windows' }
elseif (Get-Variable -Name IsMacOS -ValueOnly -ErrorAction SilentlyContinue) { $osName = 'macOS' }
elseif (Get-Variable -Name IsLinux -ValueOnly -ErrorAction SilentlyContinue) { $osName = 'Linux' }
Write-Host "Detected OS: $osName"
if (-not $onWindows) {
    Write-Host 'Note: run-fotella.sh is the script for this OS; continuing anyway.'
}

# Rust toolchain check, run from the repo root so rust-toolchain.toml applies.
if (-not (Get-Command rustc -ErrorAction SilentlyContinue)) {
    Fail 'rustc not found. Install Rust from https://rustup.rs'
}
Push-Location $root
try { $rustLine = (& rustc --version) | Out-String } finally { Pop-Location }
if ($rustLine -notmatch 'rustc (\d+\.\d+)') {
    Fail "could not parse the Rust version from: $rustLine"
}
$found = $Matches[1]
if ([version]$found -lt [version]$MinRust) {
    Fail "Rust $found is older than the required $MinRust. Update with: rustup update stable"
}
Write-Host "Rust $found (need $MinRust or later)"

# Locate bash. Git for Windows bash, NOT C:\Windows\System32\bash.exe (WSL).
$bash = $null
if ($onWindows) {
    $candidates = @()
    foreach ($base in @($env:ProgramFiles, ${env:ProgramFiles(x86)})) {
        if ($base) { $candidates += (Join-Path $base 'Git\bin\bash.exe') }
    }
    if ($env:LOCALAPPDATA) { $candidates += (Join-Path $env:LOCALAPPDATA 'Programs\Git\bin\bash.exe') }
    foreach ($c in $candidates) {
        if ($c -and (Test-Path -LiteralPath $c -PathType Leaf)) { $bash = $c; break }
    }
    if (-not $bash) {
        $sys32 = Join-Path $env:SystemRoot 'System32'
        $winApps = $null
        if ($env:LOCALAPPDATA) { $winApps = Join-Path $env:LOCALAPPDATA 'Microsoft\WindowsApps' }
        foreach ($cmd in @(Get-Command bash -All -ErrorAction SilentlyContinue)) {
            if (-not $cmd.Source) { continue }
            if ($cmd.Source.StartsWith($sys32, [System.StringComparison]::OrdinalIgnoreCase)) { continue }
            if ($winApps -and $cmd.Source.StartsWith($winApps, [System.StringComparison]::OrdinalIgnoreCase)) { continue }
            $bash = $cmd.Source; break
        }
    }
    if (-not $bash) {
        Fail 'Git for Windows is required (https://git-scm.com/download/win): the build convention is scripts/build-app.sh, which needs its bash.'
    }
} else {
    $cmd = Get-Command bash -ErrorAction SilentlyContinue
    if ($cmd) { $bash = $cmd.Source }
    else {
        Fail 'bash not found; use run-fotella.sh on this OS'
    }
}

# Build via scripts/build-app.sh from the repo root. Git Bash accepts
# forward-slash Windows paths.
$script = ($root -replace '\\', '/') + '/scripts/build-app.sh'
$buildArgs = @($script)
$buildProfile = 'debug'
if ($Release) { $buildArgs += '--release'; $buildProfile = 'release' }
Push-Location $root
try { & $bash @buildArgs } finally { Pop-Location }
if ($LASTEXITCODE -ne 0) {
    Fail 'build failed'
}

$target = $env:CARGO_TARGET_DIR
if (-not $target) { $target = Join-Path $root 'target' }
$exe = 'fotella'
if ($onWindows) { $exe = 'fotella.exe' }
$bin = Join-Path (Join-Path $target $buildProfile) $exe
if (-not (Test-Path -LiteralPath $bin -PathType Leaf)) {
    Fail "built binary not found: $bin"
}

Write-Host "Launching: $bin $Folder"
Write-Host 'To quit: close the window (Alt+F4), or press Ctrl+C in this terminal.'
& $bin $Folder
exit $LASTEXITCODE
