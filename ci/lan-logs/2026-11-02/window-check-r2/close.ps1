$d = 'C:\fotella-ci\lan\window-check'
$o = "$d\close.log"
Get-Process fotella -ErrorAction SilentlyContinue | ForEach-Object { "close pid=$($_.Id) CloseMainWindow=$($_.CloseMainWindow()) at $(Get-Date -Format o)" } | Out-File -Append -Encoding ascii $o
