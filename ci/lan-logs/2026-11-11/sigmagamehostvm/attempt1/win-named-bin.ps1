# Lane H corrective step, 2026-11-11, head 3cb2977. The leg's named step used --lib and matched zero tests.
# The three WI-05 tests live in the fotella bin target. Waits for the leg's DONE marker, at most 7200 s.
$ErrorActionPreference = 'Continue'
Remove-Item Env:FOTELLA_RAW_CORPUS, Env:FOTELLA_RAW_FULLFRAME -ErrorAction SilentlyContinue
$env:RUSTUP_TOOLCHAIN = '1.99.1'
$env:CARGO_TARGET_DIR = 'C:\fotella-ci\target-3cb2977'
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
$L = 'C:\fotella-ci\logs\2026-11-11-3cb2977'
$deadline = (Get-Date).AddSeconds(7200)
while (-not (Test-Path "$L\DONE") -and (Get-Date) -lt $deadline) { Start-Sleep -Seconds 20 }
$cmd = 'cargo test -p fotella-app --bin fotella -- read_optional_refuses_oversized_without_reading read_optional_catches_growth_after_stat oversized_sidecar_surfaces_library_error_and_is_untouched'
$log = "$L\named-bin.log"
@("host: $env:COMPUTERNAME  head: 3cb2977", (& rustc --version), "+ $cmd") | Set-Content $log
$p = Start-Process cmd.exe -ArgumentList '/d', '/c', "$cmd >> `"$log`" 2>&1" -PassThru -NoNewWindow -WorkingDirectory C:\fotella-ci\src-3cb2977
$null = $p.Handle
if (-not $p.WaitForExit(1800000)) { & taskkill.exe /T /F /PID $p.Id | Out-Null; $rc = 124; "timeout: killed after 1800 s" | Add-Content $log } else { $rc = $p.ExitCode }
"named-bin_exit=$rc" | Add-Content $log
New-Item -ItemType File -Force "$L\DONE-named-bin" | Out-Null
