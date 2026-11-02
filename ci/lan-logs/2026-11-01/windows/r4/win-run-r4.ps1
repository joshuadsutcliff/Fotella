# LAN Windows leg r4, 2026-11-01: the tree at c12b269, harness without --corpus, bounded at 5400 s.
# Started detached; output to C:\fotella-ci\lan\logs-r4\run.log.
$ErrorActionPreference = 'Continue'
$env:RUSTUP_TOOLCHAIN = '1.95'
$env:CARGO_TARGET_DIR = 'C:\fotella-ci\target'
$L = 'C:\fotella-ci\lan\logs-r4'
New-Item -ItemType Directory -Force $L | Out-Null
$bash = 'C:\Program Files\Git\bin\bash.exe'
Set-Location C:\fotella-ci\lan\src-c12b269
function Stamp($m) { "== $m $((Get-Date).ToUniversalTime().ToString('s'))Z" }
& { rustc -Vv; cargo -V; rustup component list --installed; & $bash --version | Select-Object -First 1 } *> "$L\toolchain.log"
Stamp 'acceptance'
$env:FOTELLA_ACCEPT_LOG_DIR = 'C:/fotella-ci/lan/logs-r4/acceptance'
& $bash -lc 'cd /c/fotella-ci/lan/src-c12b269 && timeout -k 60 5400 bash scripts/platform-ci-acceptance.sh' *> "$L\acceptance.log"
"acceptance_exit=$LASTEXITCODE"
Get-Process cargo, rustc -ErrorAction SilentlyContinue | Stop-Process -Force
Stamp 'done'
