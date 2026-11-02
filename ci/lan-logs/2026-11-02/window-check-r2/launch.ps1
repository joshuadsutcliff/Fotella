$d = 'C:\fotella-ci\lan\window-check'
Remove-Item Env:HOME -ErrorAction SilentlyContinue
"start $(Get-Date -Format o) launcher_session=$((Get-Process -Id $PID).SessionId) user=$env:USERNAME interactive=$([Environment]::UserInteractive)" | Out-File -Encoding ascii "$d\launch.log"
$p = Start-Process -FilePath 'C:\fotella-ci\target\debug\fotella.exe' -ArgumentList 'C:\fotella-ci\lan\corpus\raw' -RedirectStandardOutput "$d\fotella.out.log" -RedirectStandardError "$d\fotella.err.log" -PassThru
$null = $p.Handle
"pid $($p.Id) session=$($p.SessionId)" | Out-File -Append -Encoding ascii "$d\launch.log"
$p.WaitForExit()
"exit $($p.ExitCode) at $(Get-Date -Format o)" | Out-File -Append -Encoding ascii "$d\launch.log"
