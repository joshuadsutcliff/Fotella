"--- environment, with HOME removed as on a Windows desktop session"
Remove-Item Env:HOME -ErrorAction SilentlyContinue
"HOME=" + $env:HOME
"LOCALAPPDATA=" + $env:LOCALAPPDATA
Set-Location C:\fotella-ci\lan\src-c12b269
"--- blob id of crates/fotella-app/src/main.rs on the host"
git hash-object --no-filters crates/fotella-app/src/main.rs
"--- run: with a folder"
powershell -ExecutionPolicy Bypass -File .\run-fotella.ps1 C:\fotella-ci\lan\corpus\raw
"run_exit=" + $LASTEXITCODE
Get-Process fotella -ErrorAction SilentlyContinue | Format-Table Id,StartTime -Auto | Out-String
Get-Process fotella -ErrorAction SilentlyContinue | Stop-Process -Force
"--- run: no folder argument"
powershell -ExecutionPolicy Bypass -File .\run-fotella.ps1
"run_exit=" + $LASTEXITCODE
Get-Process fotella -ErrorAction SilentlyContinue | Format-Table Id,StartTime -Auto | Out-String
Get-Process fotella -ErrorAction SilentlyContinue | Stop-Process -Force
Get-ChildItem $env:LOCALAPPDATA\fotella -ErrorAction SilentlyContinue | Select-Object -First 6 | ForEach-Object { $_.Name }

