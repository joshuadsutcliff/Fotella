$d = 'C:\fotella-ci\lan\window-check'
$pr = New-ScheduledTaskPrincipal -UserId 'Administrator' -LogonType Interactive -RunLevel Highest
foreach ($t in @(@('FotellaWindowCheck', "$d\launch.ps1"), @('FotellaWindowProbe', "$d\probe.ps1"), @('FotellaWindowShot', "$d\shot.ps1"), @('FotellaWindowClose', "$d\close.ps1"))) {
  $a = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File $($t[1])"
  Register-ScheduledTask -TaskName $t[0] -Action $a -Principal $pr -Force | Select-Object TaskName, State
}
