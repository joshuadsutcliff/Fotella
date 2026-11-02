"--- environment a tester's fresh PowerShell has"
"HOME=" + $env:HOME
"LOCALAPPDATA=" + $env:LOCALAPPDATA
"RUSTUP_TOOLCHAIN=" + $env:RUSTUP_TOOLCHAIN
"CARGO_TARGET_DIR=" + $env:CARGO_TARGET_DIR
Set-Location C:\fotella-ci\lan\src-c12b269
rustup show active-toolchain
"--- run 1: no folder argument"
powershell -ExecutionPolicy Bypass -File .\run-fotella.ps1
"run1_exit=" + $LASTEXITCODE
Get-Process fotella -ErrorAction SilentlyContinue | Format-Table Id,StartTime -Auto | Out-String
Get-Process fotella -ErrorAction SilentlyContinue | Stop-Process -Force
"--- run 2: with a folder"
powershell -ExecutionPolicy Bypass -File .\run-fotella.ps1 C:\fotella-ci\lan\corpus\raw
"run2_exit=" + $LASTEXITCODE
Get-Process fotella -ErrorAction SilentlyContinue | Format-Table Id,StartTime -Auto | Out-String
Get-Process fotella -ErrorAction SilentlyContinue | Stop-Process -Force

