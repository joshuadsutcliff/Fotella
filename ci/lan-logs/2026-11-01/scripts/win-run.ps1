# LAN Windows leg run, 2026-11-01. Started detached with Start-Process; output to C:\fotella-ci\lan\logs\run.log.
$ErrorActionPreference = 'Continue'
$env:RUSTUP_TOOLCHAIN = '1.95'
$env:CARGO_TARGET_DIR = 'C:\fotella-ci\target'
$L = 'C:\fotella-ci\lan\logs'
$bash = 'C:\Program Files\Git\bin\bash.exe'
Set-Location C:\fotella-ci\lan\src
function Stamp($m) { "== $m $((Get-Date).ToUniversalTime().ToString('s'))Z" }
& { rustc -Vv; cargo -V; python --version; & $bash --version | Select-Object -First 1 } *> "$L\toolchain.log"
Stamp 'cargo-deny install'
cargo deny --version 2>$null
if ($LASTEXITCODE -ne 0) {
    cargo install cargo-deny --locked --version 0.20.2 *> "$L\cargo-deny-install.log"
    "cargo_deny_install_exit=$LASTEXITCODE"
}
cargo deny --version
Stamp 'build'
& { rustc -V; cargo build --workspace --all-targets; "build_exit=$LASTEXITCODE" } *> "$L\build.log"
Get-Content "$L\build.log" -Tail 1
Stamp 'waiting for corpus'
while (-not (Test-Path C:\fotella-ci\lan\corpus\.done)) { Start-Sleep -Seconds 20 }
Stamp 'acceptance'
$env:FOTELLA_RAW_CORPUS = 'C:/fotella-ci/lan/corpus/raw'
$env:FOTELLA_ACCEPT_LOG_DIR = 'C:/fotella-ci/lan/logs/acceptance'
& $bash scripts/platform-ci-acceptance.sh --corpus *> "$L\acceptance.log"
"acceptance_exit=$LASTEXITCODE"
Remove-Item Env:FOTELLA_RAW_CORPUS, Env:FOTELLA_ACCEPT_LOG_DIR
Stamp 'tester shortcut'
$p = Start-Process powershell -ArgumentList '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', 'C:\fotella-ci\lan\src\run-fotella.ps1', 'C:\fotella-ci\lan\corpus\raw' `
    -RedirectStandardOutput "$L\run-fotella.log" -RedirectStandardError "$L\run-fotella.err.log" -PassThru -WindowStyle Hidden
if (-not $p.WaitForExit(180000)) { "run_fotella: still running after 180 s, stopping"; Stop-Process -Id $p.Id -Force; Get-Process fotella -ErrorAction SilentlyContinue | Stop-Process -Force }
else { "run_fotella_exit=$($p.ExitCode)" }
Stamp 'done'
