# WI-07 print-path smoke test for Windows (spooler and GDI band route).
#
# Prints a generated sample photo and a two-photo collage through Fotella's
# production print path to the queue named by FOTELLA_SMOKE_PRINTER, then
# finds each job again with Get-PrintJob. The evidence rule (plan version 4,
# decision D18) asks for a job accepted by the spooler through GDI on a queue
# that needs no device, with the job id recorded and the job found again by
# lookup. The Print to PDF and XPS writer queues qualify. No physical printer
# is driven and no paper is needed. Where the queue finishes a job without a
# device, the completed state is recorded as well (Get-PrintJob status, or the
# event 307 record in the PrintService operational log). Jobs still in the
# queue when the script ends are removed.
#
# Usage, from the repository root in the interactive session:
#   $env:FOTELLA_SMOKE_PRINTER = "<queue>" then run powershell -File scripts\print-smoke.ps1
#
# Discovery first, when no queue is known yet:
#   Get-Printer | Format-Table Name,DriverName,PortName
#
# Optional:
#   FOTELLA_SMOKE_EVIDENCE file the evidence lines are appended to
#
# Last line of output, one of:
#   PRINT-SMOKE: PASS
#   PRINT-SMOKE: FAIL <reason>       exit 1
#   PRINT-SMOKE: NOT RUN <reason>    exit 2 (no such queue)

$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent $PSScriptRoot
$Queue = $env:FOTELLA_SMOKE_PRINTER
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
    # Lookup: the job is in the queue, or the spooler already logged it as printed.
    $Entry = $null
    $Printed = $null
    foreach ($Try in 1..5) {
        $Entry = Get-PrintJob -PrinterName $Queue -ID $Job -ErrorAction SilentlyContinue
        if ($Entry) { break }
        $Printed = Get-WinEvent -FilterHashtable @{
            LogName = 'Microsoft-Windows-PrintService/Operational'; Id = 307; StartTime = $Since
        } -ErrorAction SilentlyContinue | Where-Object {
            $_.Properties.Count -gt 0 -and "$($_.Properties[0].Value)" -eq "$Job" -and $_.Message -match [regex]::Escape($Queue)
        } | Select-Object -First 1
        if ($Printed) { break }
        Start-Sleep -Seconds 1
    }
    if ($Entry) {
        $Status = "$($Entry.JobStatus)"
        Say "lookup job=$Job found in queue status=$Status"
        if ($Status -match 'Printed') { Say "completed job=$Job status=$Status" }
        if ($Status -match 'Error|Deleted|Offline|PaperOut|Blocked') { Fail "job $Job status $Status" }
        Remove-PrintJob -PrinterName $Queue -ID $Job -ErrorAction SilentlyContinue
    } elseif ($Printed) {
        Say "lookup job=$Job found in log event307=$($Printed.TimeCreated.ToUniversalTime().ToString('o'))"
        Say "completed job=$Job"
    } else {
        Fail "job $Job was accepted but lookup (Get-PrintJob, event 307) did not find it"
    }
}

Say 'PRINT-SMOKE: PASS'
