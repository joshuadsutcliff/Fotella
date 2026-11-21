# Phase 7 release artifact smoke wrapper: Windows. [kiro 2026-11-06]
#
# P7-I2 skeleton plus the P7-I5 leg. Runs on sigmagamehostvm inside an interactive RDP
# session. It owns the clean-host PATH refusal, the -List flag and the final
# RELEASE-SMOKE line, then dispatches to scripts/release-smoke/windows.ps1. A check the
# leg does not implement (or a missing leg file) reports NOT-IMPLEMENTED, which the
# gate treats as FAIL; -List asks the leg which IDs it implements. The checklist S01 to
# S12 is Argon layout note section 6.2; signing_posture for Windows is NotSigned (Fable 21).
#
# Usage:
#   powershell -ExecutionPolicy Bypass -File scripts/release-artifact-smoke.ps1 -List
#   powershell -ExecutionPolicy Bypass -File scripts/release-artifact-smoke.ps1 `
#     -Artifact <path-to-msi> -ExpectedSha256 <64-hex> `
#     -RawCorpus <path> -OutDir target/release-smoke/windows-sigmagamehostvm

param(
    [switch]$List,
    [string]$Artifact = "",
    [string]$ExpectedSha256 = "",
    [string]$RawCorpus = "",
    [string]$OutDir = "",
    [string]$PreviousMsi = "",
    [string]$HeicSample = ""
)

$ErrorActionPreference = "Stop"

# Ordered checklist, kept in sync with Argon layout note section 6.2 (S01-S12).
$Checks = @(
    @{ Id = "S01";  Name = "clean-host-and-digest-precheck" },
    @{ Id = "S02";  Name = "artifact-layout-and-notices" },
    @{ Id = "S03";  Name = "unsigned-posture-record" },
    @{ Id = "S04";  Name = "clean-install" },
    @{ Id = "S05";  Name = "zero-arg-and-capability-launch" },
    @{ Id = "S06";  Name = "bundled-raw-worker-decode" },
    @{ Id = "S07a"; Name = "utf8-persistence-script" },
    @{ Id = "S07b"; Name = "live-ime-and-keyboard-attestation" },
    @{ Id = "S08";  Name = "import-edit-export-print-reopen" },
    @{ Id = "S09";  Name = "upgrade-and-failed-replacement" },
    @{ Id = "S10";  Name = "uninstall-data-retention" },
    @{ Id = "S11";  Name = "panic-log-clean" },
    @{ Id = "S12";  Name = "attestation-bundle" },
    @{ Id = "S13";  Name = "msi-table-guard" },
    @{ Id = "S14";  Name = "shortcuts" },
    @{ Id = "S15";  Name = "panic-guard" },
    @{ Id = "S16";  Name = "upgrade-path" }
)

$script:RequiredFail = $false

function Record([string]$Result, [string]$Id, [string]$Name, [string]$Seconds, [string]$Detail) {
    "{0,-16} {1,-5} {2,-34} {3,5}s  {4}" -f $Result, $Id, $Name, $Seconds, $Detail | Write-Output
    if ($Result -in @("FAIL", "NOT-IMPLEMENTED", "SKIP")) { $script:RequiredFail = $true }
}

function Stub([string]$Id, [string]$Name) {
    Record "NOT-IMPLEMENTED" $Id $Name "0" "leg not implemented (P7-I2 skeleton)"
}

if ($List) {
    # Listing loads the leg only to ask which IDs it implements; no check runs and the
    # clean-host PATH sanitise is skipped. A missing leg or missing function lists all
    # checks as NOT-IMPLEMENTED.
    $listLeg = Join-Path (Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)) "scripts\release-smoke\windows.ps1"
    $implemented = @()
    if (Test-Path $listLeg) {
        . $listLeg
        if (Get-Command Get-ReleaseSmokeLegImplemented -ErrorAction SilentlyContinue) {
            $implemented = @(Get-ReleaseSmokeLegImplemented)
        }
    }
    foreach ($c in $Checks) {
        $state = "NOT-IMPLEMENTED"
        if ($implemented -contains $c.Id) { $state = "IMPLEMENTED" }
        "{0,-5} {1,-34} {2}" -f $c.Id, $c.Name, $state | Write-Output
    }
    exit 0
}

# Clean-host refusal: a development toolchain on PATH aborts before S01.
$env:Path = "C:\Windows\System32;C:\Windows;C:\Windows\System32\Wbem;C:\Windows\System32\WindowsPowerShell\v1.0"
Remove-Item Env:\FOTELLA_RAW_WORKER -ErrorAction SilentlyContinue
"sanitised PATH=$($env:Path)" | Write-Output
foreach ($tool in @("cargo", "rustc", "rustup")) {
    if (Get-Command $tool -ErrorAction SilentlyContinue) {
        "RELEASE-SMOKE: FAIL (dev tool on PATH)" | Write-Output
        exit 2
    }
}

$root = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
$leg = Join-Path $root "scripts\release-smoke\windows.ps1"

$env:SMOKE_OS = "windows"
$env:SMOKE_ARTIFACT = $Artifact
$env:SMOKE_EXPECTED_SHA256 = $ExpectedSha256
$env:SMOKE_RAW_CORPUS = $RawCorpus
$env:SMOKE_PREVIOUS_MSI = $PreviousMsi
$env:SMOKE_HEIC_SAMPLE = $HeicSample
if ([string]::IsNullOrEmpty($OutDir)) { $OutDir = Join-Path $root "target\release-smoke\windows" }
$env:SMOKE_OUT_DIR = $OutDir

if (Test-Path $leg) {
    . $leg
    if (Get-Command Invoke-ReleaseSmokeLeg -ErrorAction SilentlyContinue) {
        Invoke-ReleaseSmokeLeg -Checks $Checks
    } else {
        foreach ($c in $Checks) { Stub $c.Id $c.Name }
    }
} else {
    foreach ($c in $Checks) { Stub $c.Id $c.Name }
}

"----" | Write-Output
if ($script:RequiredFail) {
    "RELEASE-SMOKE: FAIL" | Write-Output
    exit 1
}
"RELEASE-SMOKE: PASS" | Write-Output
exit 0
