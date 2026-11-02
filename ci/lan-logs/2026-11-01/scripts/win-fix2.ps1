$ErrorActionPreference = 'Continue'
# Stop round 2 (it ran on the tree without these two test fixes).
Get-CimInstance Win32_Process | Where-Object { $_.CommandLine -like '*win-run.ps1*' -and $_.ProcessId -ne $PID } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
Stop-Process -Name cargo, rustc, bash, fotella -Force -ErrorAction SilentlyContinue
Start-Sleep 3
Set-Location C:\fotella-ci\lan
curl.exe -sS -o src\crates\fotella-image\tests\display_transform.rs http://100.127.187.17:8766/fix2/display_transform.rs
curl.exe -sS -o src\crates\fotella-image\tests\platform_probes.rs http://100.127.187.17:8766/fix2/platform_probes.rs
Set-Location src
'Cargo.lock', 'crates/fotella-edit/Cargo.toml', 'crates/fotella-image/tests/display_transform.rs', 'crates/fotella-image/tests/platform_probes.rs' | git hash-object --no-filters --stdin-paths
Set-Location C:\fotella-ci\lan
rustup component add clippy rustfmt --toolchain 1.95 *> logs\rustup-components.log
"components_exit=$LASTEXITCODE"
rustup component list --toolchain 1.95 --installed
New-Item -ItemType Directory -Force logs\r2 | Out-Null
Get-ChildItem logs -File | Where-Object { $_.Name -ne 'rustup-components.log' } | Move-Item -Destination logs\r2 -Force
if (Test-Path logs\acceptance) { Move-Item logs\acceptance logs\r2\acceptance -Force }
$r = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{CommandLine = 'cmd /c powershell -NoProfile -ExecutionPolicy Bypass -File C:\fotella-ci\lan\win-run.ps1 > C:\fotella-ci\lan\logs\run.log 2>&1'; CurrentDirectory = 'C:\fotella-ci\lan' }
"rv=$($r.ReturnValue) pid=$($r.ProcessId)"
