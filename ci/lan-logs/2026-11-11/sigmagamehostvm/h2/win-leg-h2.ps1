# Lane H2 Windows leg, 2026-11-11. Clippy gate, the 14 failing tests, then G0 on sigmagamehostvm.
# Usage: launched detached through Win32_Process Create with -H <head>, so it outlives the SSH session.
# Flags as r2 (disk): CARGO_INCREMENTAL=0, CARGO_PROFILE_DEV_DEBUG=0, CARGO_PROFILE_TEST_DEBUG=0.
# A watchdog kills a step when free space on C: drops below 20 GiB.
# Suite bound 3600 s. The split runs only when the single run hits its bound.
param([string]$H)
$ErrorActionPreference = 'Continue'
Remove-Item Env:FOTELLA_RAW_CORPUS, Env:FOTELLA_RAW_FULLFRAME -ErrorAction SilentlyContinue
$env:RUSTUP_TOOLCHAIN = '1.99.1'
$env:CARGO_TARGET_DIR = 'C:\fotella-ci\target-h2'
$env:CARGO_INCREMENTAL = '0'
$env:CARGO_PROFILE_DEV_DEBUG = '0'
$env:CARGO_PROFILE_TEST_DEBUG = '0'
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
$L = "C:\fotella-ci\logs\2026-11-11-$H-h2"
$R = "$L\run.log"
$S = "C:\fotella-ci\src-$H"
$minFree = 20GB
New-Item -ItemType Directory -Force $L | Out-Null
Set-Location $S
function Free { (Get-PSDrive C).Free }
function Stamp($m) { "== $m $((Get-Date).ToUniversalTime().ToString('s'))Z free_bytes=$(Free)" | Add-Content $R }
function Step($name, $bound, $cmd) {
    Stamp $name
    $log = "$L\$name.log"
    @("host: $env:COMPUTERNAME  head: $H", (& rustc --version),
      "env: RUSTUP_TOOLCHAIN=$env:RUSTUP_TOOLCHAIN CARGO_INCREMENTAL=$env:CARGO_INCREMENTAL CARGO_PROFILE_DEV_DEBUG=$env:CARGO_PROFILE_DEV_DEBUG CARGO_PROFILE_TEST_DEBUG=$env:CARGO_PROFILE_TEST_DEBUG",
      "+ timeout $bound $cmd") | Set-Content $log
    $t0 = Get-Date
    $p = Start-Process cmd.exe -ArgumentList '/d', '/c', "$cmd >> `"$log`" 2>&1" -PassThru -NoNewWindow -WorkingDirectory $S
    $null = $p.Handle
    $deadline = $t0.AddSeconds($bound)
    $rc = $null
    while (-not $p.WaitForExit(10000)) {
        if ((Free) -lt $minFree) { & taskkill.exe /T /F /PID $p.Id | Out-Null; $rc = 125; "watchdog: killed, free space under 20 GiB" | Add-Content $log; break }
        if ((Get-Date) -gt $deadline) { & taskkill.exe /T /F /PID $p.Id | Out-Null; $rc = 124; "timeout: killed after $bound s" | Add-Content $log; break }
    }
    if ($null -eq $rc) { $rc = $p.ExitCode }
    "elapsed_s=$([int]((Get-Date) - $t0).TotalSeconds)" | Add-Content $log
    "${name}_exit=$rc" | Add-Content $log
    "${name}_exit=$rc" | Add-Content $R
    return $rc
}
& { rustc -Vv; cargo -V; cargo deny --version } *> "$L\toolchain.log"
$null = Step 'clippy-keep-going' 1800 'cargo clippy --workspace --all-targets --keep-going -- -D warnings'
$null = Step 'targeted-app' 1800 'cargo test -p fotella-app --test index_recovery --test instance_guard --test sidecar_concurrency --test state_relocation --test watcher_wiring --no-fail-fast'
$null = Step 'targeted-bin' 1800 'cargo test -p fotella-app --bin fotella -- capture_order'
$null = Step 'targeted-catalog' 1800 'cargo test -p fotella-catalog --lib -- immutable_probe uri_drops'
$null = Step 'build' 1800 'cargo build --workspace'
$t = Step 'test' 3600 'cargo test --workspace --no-fail-fast'
if ($t -eq 124) {
    $null = Step 'test-rest' 3600 'cargo test --workspace --no-fail-fast -- --skip hundred_megapixel_image_stays_within_budget'
    $null = Step 'test-hundred-mp' 3600 'cargo test -p fotella-edit --test increment7_budget -- hundred_megapixel_image_stays_within_budget'
}
$null = Step 'clippy' 1800 'cargo clippy --workspace --all-targets -- -D warnings'
$null = Step 'deny' 300 'cargo deny --locked check licenses bans'
Stamp 'done'
"target_bytes=" + ((Get-ChildItem $env:CARGO_TARGET_DIR -Recurse -File -ErrorAction SilentlyContinue | Measure-Object Length -Sum).Sum) | Add-Content $R
New-Item -ItemType File -Force "$L\DONE" | Out-Null
