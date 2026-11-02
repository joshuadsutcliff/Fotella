Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$b = [System.Windows.Forms.SystemInformation]::VirtualScreen
$bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.CopyFromScreen($b.Left, $b.Top, 0, 0, $bmp.Size)
$bmp.Save('C:\fotella-ci\lan\window-check\desktop.png', [System.Drawing.Imaging.ImageFormat]::Png)
"shot $($b.Width)x$($b.Height) at $(Get-Date -Format o)" | Out-File -Encoding ascii 'C:\fotella-ci\lan\window-check\shot.log'
