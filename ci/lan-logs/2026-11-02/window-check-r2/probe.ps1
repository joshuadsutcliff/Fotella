$d = 'C:\fotella-ci\lan\window-check'
$o = "$d\probe.log"
"probe $(Get-Date -Format o) probe_session=$((Get-Process -Id $PID).SessionId) user=$env:USERNAME interactive=$([Environment]::UserInteractive)" | Out-File -Append -Encoding ascii $o
(query session) | Out-File -Append -Encoding ascii $o
Get-Process fotella -ErrorAction SilentlyContinue | ForEach-Object { "fotella pid=$($_.Id) session=$($_.SessionId) hwnd=$($_.MainWindowHandle) title='$($_.MainWindowTitle)' responding=$($_.Responding)" } | Out-File -Append -Encoding ascii $o
