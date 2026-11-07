# Phase 7 release smoke: Windows leg (P7-I2 skeleton). [kiro 2026-11-06]
#
# Dot-sourced by scripts/release-artifact-smoke.ps1 on sigmagamehostvm. Every check
# is a stub and reports NOT-IMPLEMENTED. P7-I5 replaces each stub with the real MSI
# check following Argon layout note sections 3.2 and 6.2. Windows signing_posture is
# NotSigned (no Authenticode certificate, Fable 21). The GUI-subsystem fotella.exe
# prints nothing to a console, so the leg reads redirected log files, not stdout
# (AL-10).

function Invoke-ReleaseSmokeLeg {
    param([array]$Checks)
    foreach ($c in $Checks) { Stub $c.Id $c.Name }
}
