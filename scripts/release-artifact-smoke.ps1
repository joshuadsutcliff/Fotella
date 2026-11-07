# Phase 7 release artifact smoke wrapper: Windows. [kiro 2026-11-06]
#
# P7-I2 skeleton. Runs on sigmagamehostvm inside an interactive RDP session. It owns
# the clean-host PATH refusal, the --list flag and the final RELEASE-SMOKE line, then
# dispatches to scripts/release-smoke/windows.ps1. Every check is a stub today and
# reports NOT-IMPLEMENTED, which the gate treats as FAIL. The checklist S01 to S12 is
# Argon layout note section 6.2; signing_posture for Windows is NotSigned (Fable 21).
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
    [string]$OutDir = ""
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
    @{ Id = "S12";  Name = "attestation-bundle" }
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
    foreach ($c in $Checks) { "{0,-5} {1,-34} {2}" -f $c.Id, $c.Name, "NOT-IMPLEMENTED" | Write-Output }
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
