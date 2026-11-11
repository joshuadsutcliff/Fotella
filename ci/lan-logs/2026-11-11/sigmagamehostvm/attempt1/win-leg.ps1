# Lane H Windows leg, 2026-11-11, head 3cb2977. Step 10 (WI-05) and G0 on sigmagamehostvm.
# Launched detached through Win32_Process Create so it outlives the SSH session.
$ErrorActionPreference = 'Continue'
Remove-Item Env:FOTELLA_RAW_CORPUS, Env:FOTELLA_RAW_FULLFRAME -ErrorAction SilentlyContinue
$env:RUSTUP_TOOLCHAIN = '1.99.1'
$env:CARGO_TARGET_DIR = 'C:\fotella-ci\target-3cb2977'
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
$L = 'C:\fotella-ci\logs\2026-11-11-3cb2977'
$R = "$L\run.log"
Set-Location C:\fotella-ci\src-3cb2977
function Stamp($m) { "== $m $((Get-Date).ToUniversalTime().ToString('s'))Z" | Add-Content $R }
function Step($name, $cmd) {
    Stamp $name
    $log = "$L\$name.log"
    @("host: $env:COMPUTERNAME  head: 3cb2977", (& rustc --version), "+ $cmd") | Set-Content $log
    $p = Start-Process cmd.exe -ArgumentList '/d', '/c', "$cmd >> `"$log`" 2>&1" -PassThru -NoNewWindow -WorkingDirectory C:\fotella-ci\src-3cb2977
    $null = $p.Handle
    if (-not $p.WaitForExit(1800000)) {
        & taskkill.exe /T /F /PID $p.Id | Out-Null
        $rc = 124
        "timeout: killed after 1800 s" | Add-Content $log
    } else { $rc = $p.ExitCode }
    "${name}_exit=$rc" | Add-Content $log
    "${name}_exit=$rc" | Add-Content $R
}
& { rustc -Vv; cargo -V; cargo deny --version; python --version } *> "$L\toolchain.log"
Step 'clippy-install' 'rustup component add clippy --toolchain 1.99.1'
Step 'sidecar' 'cargo test -p fotella-app sidecar'
Step 'named' 'cargo test -p fotella-app --lib -- read_optional_refuses_oversized_without_reading read_optional_catches_growth_after_stat oversized_sidecar_surfaces_library_error_and_is_untouched'
Step 'build' 'cargo build --workspace'
Step 'test' 'cargo test --workspace --no-fail-fast'
Step 'clippy' 'cargo clippy --workspace --all-targets -- -D warnings'
Step 'deny' 'cargo deny --locked check licenses bans'
Stamp 'done'
New-Item -ItemType File -Force "$L\DONE" | Out-Null
