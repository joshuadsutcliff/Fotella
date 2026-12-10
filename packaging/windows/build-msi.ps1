# Build Fotella-1.0.0-windows-x86_64.msi from the staged install tree.
#
# ASSUMED INSTALLER TOOL: WiX Toolset v5 (wix.exe). Its licence read is still OWED
# before use (layout note requires a licence read before using any packaging tool;
# Astra ruling 1 applies the same per-tool rule to WiX). Approved under J6.
#
# perUser install (ruling 24 / KL-14): %LOCALAPPDATA%\Programs\Fotella, no elevation.
# Uninstall keeps user data: fotella.wxs carries no user-data removal action.
#
# Reads identity values from packaging\bundle-identity.env (plain KEY=value; this
# script parses each line by splitting on the first '='). Delegates the cargo build
# to scripts\build-app.sh (run under the project's usual build shell). Runs no git.
# Safe to read without running.
#
# Usage:
#   powershell -ExecutionPolicy Bypass -File packaging\windows\build-msi.ps1 `
#       [-RepoRoot <path>] [-OutDir <path>] [-SkipBuild]

param(
    [string]$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path,
    [string]$OutDir = "",
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"

# --- Parse bundle-identity.env (KEY=value per line). --------------------------
$idEnvPath = Join-Path $RepoRoot "packaging\bundle-identity.env"
if (-not (Test-Path $idEnvPath)) { throw "bundle-identity.env not found at $idEnvPath" }
$id = @{}
foreach ($line in Get-Content $idEnvPath) {
    $trimmed = $line.Trim()
    if ($trimmed -eq "" -or $trimmed.StartsWith("#")) { continue }
    $eq = $trimmed.IndexOf("=")
    if ($eq -lt 1) { continue }
    $key = $trimmed.Substring(0, $eq).Trim()
    $val = $trimmed.Substring($eq + 1).Trim()
    if ($val.Length -ge 2 -and $val.StartsWith('"') -and $val.EndsWith('"')) {
        $val = $val.Substring(1, $val.Length - 2)
    }
    $id[$key] = $val
}

$version     = $id["FOTELLA_VERSION"]
$vendor      = $id["FOTELLA_VENDOR"]
$upgradeCode = $id["FOTELLA_MSI_UPGRADE_CODE"]
$artifactBase = $id["FOTELLA_ARTIFACT_BASE"]
if (-not $version -or -not $vendor -or -not $upgradeCode) {
    throw "bundle-identity.env is missing a required identity value"
}

if ($OutDir -eq "") { $OutDir = Join-Path $RepoRoot "target\release-artifacts\windows" }
$stage = Join-Path $OutDir "msi-stage"
$licStage = Join-Path $stage "Licenses"

# --- Build release binaries (delegated). --------------------------------------
if (-not $SkipBuild) {
    Write-Host "==> building release binaries via scripts/build-app.sh --release"
    & bash (Join-Path $RepoRoot "scripts/build-app.sh") "--release"
    if ($LASTEXITCODE -ne 0) { throw "scripts/build-app.sh failed" }
}

$releaseDir = Join-Path $RepoRoot "target\release"
$binSrc    = Join-Path $releaseDir "fotella.exe"
$workerSrc = Join-Path $releaseDir "fotella-raw-worker.exe"
foreach ($f in @($binSrc, $workerSrc)) {
    if (-not (Test-Path $f)) { throw "built binary missing: $f" }
}

# --- Stage the install tree. --------------------------------------------------
Write-Host "==> staging $stage"
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force -Path $stage | Out-Null
New-Item -ItemType Directory -Force -Path $licStage | Out-Null

Copy-Item $binSrc    (Join-Path $stage "fotella.exe")
Copy-Item $workerSrc (Join-Path $stage "fotella-raw-worker.exe")
Copy-Item (Join-Path $RepoRoot "assets\icon\fotella.ico") (Join-Path $stage "fotella.ico")
Copy-Item (Join-Path $RepoRoot "packaging\FIRST-RUN-UNSIGNED.txt") (Join-Path $stage "FIRST-RUN-UNSIGNED.txt")

$noticeSrc = Join-Path $RepoRoot "packaging\licenses"
Copy-Item (Join-Path $RepoRoot "LICENSE-MIT")            (Join-Path $licStage "LICENSE-MIT")
Copy-Item (Join-Path $RepoRoot "LICENSE-APACHE")         (Join-Path $licStage "LICENSE-APACHE")
Copy-Item (Join-Path $RepoRoot "THIRD-PARTY-NOTICES.md") (Join-Path $licStage "THIRD-PARTY-NOTICES.md")
Copy-Item (Join-Path $noticeSrc "THIRD-PARTY-CRATE-NOTICES.txt")  (Join-Path $licStage "THIRD-PARTY-CRATE-NOTICES.txt")
Copy-Item (Join-Path $noticeSrc "LICENSE-LGPL-2.1.txt")          (Join-Path $licStage "LICENSE-LGPL-2.1.txt")
Copy-Item (Join-Path $noticeSrc "RAWLER-SOURCE-OFFER.txt")       (Join-Path $licStage "RAWLER-SOURCE-OFFER.txt")
Copy-Item (Join-Path $noticeSrc "LICENSE-Liberation-OFL-1.1.txt") (Join-Path $licStage "LICENSE-Liberation-OFL-1.1.txt")
Copy-Item (Join-Path $RepoRoot "packaging\FIRST-RUN-UNSIGNED.txt") (Join-Path $licStage "FIRST-RUN-UNSIGNED.txt")

# --- Compile the MSI with WiX v5. ---------------------------------------------
$wxs = Join-Path $RepoRoot "packaging\windows\fotella.wxs"
$msiPath = Join-Path $OutDir ("Fotella-Windows-Installer-{0}.msi" -f $version)
if (Test-Path $msiPath) { Remove-Item -Force $msiPath }

if (-not (Get-Command wix -ErrorAction SilentlyContinue)) {
    throw "wix.exe not found on PATH (WiX v5, J6 tool; licence read still owed)"
}

Write-Host "==> building $msiPath"
& wix build $wxs `
    -arch x64 `
    -d "Version=$version" `
    -d "Vendor=$vendor" `
    -d "UpgradeCode=$upgradeCode" `
    -d "SourceDir=$stage" `
    -o $msiPath
if ($LASTEXITCODE -ne 0) { throw "wix build failed" }

Write-Host "==> built $msiPath"
