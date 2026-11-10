# WI-07 real-printer smoke test for Windows (spooler and GDI band route).
#
# Prints a generated sample photo and a two-photo collage through Fotella's
# production print path to the queue named by FOTELLA_SMOKE_PRINTER, then
# reads the spooler's record of each job. It passes only when every job is
# recorded as printed on a queue whose port is a real printer: not loopback,
# not a PDF or XPS writer, not a file or null port.
#
# Usage, from the repository root in the interactive session:
#   $env:FOTELLA_SMOKE_PRINTER = '<queue>'; powershell -File scripts\print-smoke.ps1
#
# Discovery first, when no queue is known yet:
#   Get-Printer | Format-Table Name,DriverName,PortName
#
# A printed job usually leaves the queue at once. The script reads it from the
# queue while it is there, and otherwise from the PrintService operational log
# (event 307), which must be enabled:
#   wevtutil sl Microsoft-Windows-PrintService/Operational /e:true
#
# Last line of output, one of:
#   PRINT-SMOKE: PASS
#   PRINT-SMOKE: FAIL <reason>       exit 1
#   PRINT-SMOKE: NOT RUN <reason>    exit 2 (no real printer on this host)

$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent $PSScriptRoot
$Queue = $env:FOTELLA_SMOKE_PRINTER
$Timeout = if ($env:FOTELLA_SMOKE_TIMEOUT) { [int]$env:FOTELLA_SMOKE_TIMEOUT } else { 600 }
$Evidence = $env:FOTELLA_SMOKE_EVIDENCE

function Say([string]$Line) {
    Write-Output $Line
    if ($Evidence) { Add-Content -Path $Evidence -Value $Line }
}
function NotRun([string]$Why) { Say "PRINT-SMOKE: NOT RUN $Why"; exit 2 }
function Fail([string]$Why) { Say "PRINT-SMOKE: FAIL $Why"; exit 1 }

if (-not $Queue) {
    NotRun 'FOTELLA_SMOKE_PRINTER is not set. Discover a queue with: Get-Printer'
}

Say ("host={0} date_utc={1} queue={2}" -f $env:COMPUTERNAME, (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ'), $Queue)

try { $Printer = Get-Printer -Name $Queue } catch { NotRun "no queue named $Queue" }
$Port = $Printer.PortName
$Driver = $Printer.DriverName
Say "driver=$Driver port=$Port"

$Lower = ("$Driver $Port").ToLowerInvariant()
if ($Lower -match 'pdf|xps|onenote|fax') { NotRun "the queue $Queue is a document writer ($Driver, $Port)" }
if ($Port -match '^(nul:?|file:|portprompt:)$' -or $Port -match '\.(prn|pdf|xps)$') {
    NotRun "the port of $Queue is a file or null port ($Port)"
}
try {
    $PortInfo = Get-PrinterPort -Name $Port
    $Address = $PortInfo.PrinterHostAddress
    if (-not $Address) { $Address = $PortInfo.HostName }
    if ($Address) {
        Say "port_address=$Address"
        if ($Address -match '^(localhost|127\.|::1$)') { NotRun "the port of $Queue is loopback ($Address)" }
    }
} catch {
    Say "port_address=unknown ($($_.Exception.Message))"
}

# Submit through Fotella's production output worker.
Push-Location $Root
$env:FOTELLA_SMOKE_PRINTER = $Queue
# Cargo writes progress to stderr. Under Windows PowerShell 5.1 a native
# command's stderr becomes error records, so 'Stop' would end the script here.
$ErrorActionPreference = 'Continue'
$Out = & cargo test -p fotella-app --test print_smoke -- --ignored --nocapture --test-threads=1 2>&1 | ForEach-Object { "$_" }
$Driver_Exit = $LASTEXITCODE
$ErrorActionPreference = 'Stop'
Pop-Location
$Lines = @($Out | Where-Object { $_ -like 'PRINT_SMOKE *' })
$Lines | ForEach-Object { Say $_ }
if ($Driver_Exit -ne 0) {
    $Out | Select-Object -Last 30 | ForEach-Object { Write-Output $_ }
    Fail "the print driver exited $Driver_Exit"
}
$Jobs = @($Lines | ForEach-Object { if ($_ -match ' job=(\d+) ') { [int]$Matches[1] } })
if ($Jobs.Count -ne 2) { Fail "expected 2 job ids from the driver, got $($Jobs.Count)" }

$Since = (Get-Date).AddMinutes(-30)
foreach ($Job in $Jobs) {
    $Deadline = (Get-Date).AddSeconds($Timeout)
    while ($true) {
        $Entry = Get-PrintJob -PrinterName $Queue -ID $Job -ErrorAction SilentlyContinue
        if ($Entry) {
            $Status = "$($Entry.JobStatus)"
            if ($Status -match 'Printed') { Say "job=$Job status=$Status"; break }
            if ($Status -match 'Error|Deleted|Offline|PaperOut|Blocked') { Fail "job $Job status $Status" }
        } else {
            $Printed = Get-WinEvent -FilterHashtable @{
                LogName = 'Microsoft-Windows-PrintService/Operational'; Id = 307; StartTime = $Since
            } -ErrorAction SilentlyContinue | Where-Object {
                $_.Properties.Count -gt 0 -and "$($_.Properties[0].Value)" -eq "$Job" -and $_.Message -match [regex]::Escape($Queue)
            } | Select-Object -First 1
            if ($Printed) { Say "job=$Job event307=$($Printed.TimeCreated.ToUniversalTime().ToString('o'))"; break }
        }
        if ((Get-Date) -ge $Deadline) {
            Fail "job $Job has no Printed status and no event 307 within ${Timeout}s (enable the PrintService operational log)"
        }
        Start-Sleep -Seconds 5
    }
}

Say 'PRINT-SMOKE: PASS'
