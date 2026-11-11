# Lane H Windows leg r2, 2026-11-11, head 3cb2977. Step 10 (WI-05) and G0 on sigmagamehostvm.
# Attempt 1 was stopped by the lane at the build step, after plex filled its disk with the same flags.
# r2 ruling: CARGO_INCREMENTAL=0, CARGO_PROFILE_DEV_DEBUG=0, CARGO_PROFILE_TEST_DEBUG=0.
# The gate commands are unchanged. A watchdog kills a step when free space on C: drops below 8 GiB.
# Launched detached through Win32_Process Create so it outlives the SSH session.
$ErrorActionPreference = 'Continue'
Remove-Item Env:FOTELLA_RAW_CORPUS, Env:FOTELLA_RAW_FULLFRAME -ErrorAction SilentlyContinue
$env:RUSTUP_TOOLCHAIN = '1.99.1'
$env:CARGO_TARGET_DIR = 'C:\fotella-ci\target-3cb2977-r2'
$env:CARGO_INCREMENTAL = '0'
$env:CARGO_PROFILE_DEV_DEBUG = '0'
$env:CARGO_PROFILE_TEST_DEBUG = '0'
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
$L = 'C:\fotella-ci\logs\2026-11-11-3cb2977-r2'
$R = "$L\run.log"
$minFree = 8GB
Set-Location C:\fotella-ci\src-3cb2977
function Free { (Get-PSDrive C).Free }
function Stamp($m) { "== $m $((Get-Date).ToUniversalTime().ToString('s'))Z free_bytes=$(Free)" | Add-Content $R }
function Step($name, $cmd) {
    Stamp $name
    $log = "$L\$name.log"
    @("host: $env:COMPUTERNAME  head: 3cb2977", (& rustc --version),
      "env: RUSTUP_TOOLCHAIN=$env:RUSTUP_TOOLCHAIN CARGO_INCREMENTAL=$env:CARGO_INCREMENTAL CARGO_PROFILE_DEV_DEBUG=$env:CARGO_PROFILE_DEV_DEBUG CARGO_PROFILE_TEST_DEBUG=$env:CARGO_PROFILE_TEST_DEBUG",
      "+ $cmd") | Set-Content $log
    $p = Start-Process cmd.exe -ArgumentList '/d', '/c', "$cmd >> `"$log`" 2>&1" -PassThru -NoNewWindow -WorkingDirectory C:\fotella-ci\src-3cb2977
    $null = $p.Handle
    $deadline = (Get-Date).AddSeconds(1800)
    $rc = $null
    while (-not $p.WaitForExit(10000)) {
        if ((Free) -lt $minFree) { & taskkill.exe /T /F /PID $p.Id | Out-Null; $rc = 125; "watchdog: killed, free space under 8 GiB" | Add-Content $log; break }
        if ((Get-Date) -gt $deadline) { & taskkill.exe /T /F /PID $p.Id | Out-Null; $rc = 124; "timeout: killed after 1800 s" | Add-Content $log; break }
    }
    if ($null -eq $rc) { $rc = $p.ExitCode }
    "${name}_exit=$rc" | Add-Content $log
    "${name}_exit=$rc" | Add-Content $R
}
& { rustc -Vv; cargo -V; cargo deny --version; python --version } *> "$L\toolchain.log"
Step 'sidecar' 'cargo test -p fotella-app sidecar'
Step 'named' 'cargo test -p fotella-app --bin fotella -- read_optional_refuses_oversized_without_reading read_optional_catches_growth_after_stat oversized_sidecar_surfaces_library_error_and_is_untouched'
Step 'build' 'cargo build --workspace'
Step 'test' 'cargo test --workspace --no-fail-fast'
Step 'clippy' 'cargo clippy --workspace --all-targets -- -D warnings'
Step 'deny' 'cargo deny --locked check licenses bans'
Stamp 'done'
"target_bytes=" + ((Get-ChildItem $env:CARGO_TARGET_DIR -Recurse -File -ErrorAction SilentlyContinue | Measure-Object Length -Sum).Sum) | Add-Content $R
New-Item -ItemType File -Force "$L\DONE" | Out-Null
