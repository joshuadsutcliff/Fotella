$ErrorActionPreference = 'Continue'
Set-Location C:\fotella-ci\lan
curl.exe -sS -o src\Cargo.lock http://100.127.187.17:8766/fix1/Cargo.lock
curl.exe -sS -o src\crates\fotella-edit\Cargo.toml http://100.127.187.17:8766/fix1/Cargo.toml
Set-Location src
'Cargo.lock', 'crates/fotella-edit/Cargo.toml' | git hash-object --no-filters --stdin-paths
Set-Location C:\fotella-ci\lan
New-Item -ItemType Directory -Force logs\r1 | Out-Null
Get-ChildItem logs -File | Move-Item -Destination logs\r1 -Force
if (Test-Path logs\acceptance) { Move-Item logs\acceptance logs\r1\acceptance -Force }
$r = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{CommandLine = 'cmd /c powershell -NoProfile -ExecutionPolicy Bypass -File C:\fotella-ci\lan\win-run.ps1 > C:\fotella-ci\lan\logs\run.log 2>&1'; CurrentDirectory = 'C:\fotella-ci\lan' }
"rv=$($r.ReturnValue) pid=$($r.ProcessId)"
