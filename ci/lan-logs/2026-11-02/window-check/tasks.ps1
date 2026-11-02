$d = 'C:\fotella-ci\lan\window-check'
$pr = New-ScheduledTaskPrincipal -UserId 'josh' -LogonType Interactive -RunLevel Highest
foreach ($t in @(@('FotellaWindowCheck', "$d\launch.ps1"), @('FotellaWindowShot', "$d\shot.ps1"))) {
  $a = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument "-NoProfile -ExecutionPolicy Bypass -File $($t[1])"
  Register-ScheduledTask -TaskName $t[0] -Action $a -Principal $pr -Force | Select-Object TaskName, State
}
