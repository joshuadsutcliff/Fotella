# Phase 7 release smoke: Windows leg (P7-I5). [claude-code 2026-11-08]
#
# Dot-sourced by scripts/release-artifact-smoke.ps1. Runs the ordered checklist S01
# to S12 (Argon layout note section 6.2) against Fotella-1.0.0-windows-x86_64.msi:
# digest precheck, msiexec /a administrative extract diffed against
# packaging/expected-contents.toml [windows], Authenticode posture (NotSigned), a
# per-user clean install, version and capability launches, bundled RAW worker decode,
# UTF-8 and workflow edit scripts, MSI reinstall plus failed replacement, msiexec /x
# with user-data retention, panic-log inspection, and the attestation bundle.
#
# Isolation: the MSI is per-user, so S04 installs under the running account's real
# %LOCALAPPDATA%\Programs\Fotella (the install-only account fotella-smoke is the clean
# host). Every APP and WORKER run gets USERPROFILE, HOME, LOCALAPPDATA and APPDATA
# pointed at $SMOKE_USER_HOME (default: user-home under the out dir) and a hard
# timeout. fotella.exe is a GUI-subsystem exe and prints nothing to a console, so the
# leg asserts on --log-file files, not on stdout (AL-10). Windowed checks need an
# interactive desktop session; in session 0 / non-interactive they record an honest
# FAIL naming the missing desktop, never a synthetic PASS. SMOKE_FORCE_WINDOWED=1
# attempts them anyway. Optional inputs: SMOKE_IME_ATTESTATION (S07b file path),
# SMOKE_UPGRADE_ARTIFACT (a higher-version MSI for a real MajorUpgrade in S09).
#
# This file only defines functions and state; dot-sourcing it has no side effects, so
# the wrapper may dot-source it for -List. $script:W_Implemented below lists status.

$script:W_Implemented = @{
    "S01" = "IMPLEMENTED"; "S02" = "IMPLEMENTED (needs msiexec /a rights)"; "S03" = "IMPLEMENTED"
    "S04" = "IMPLEMENTED"; "S05" = "IMPLEMENTED (smoke needs desktop)"; "S06" = "IMPLEMENTED (smoke needs desktop)"
    "S07a" = "IMPLEMENTED (needs desktop)"; "S07b" = "IMPLEMENTED (automated SendInput; needs desktop)"; "S08" = "IMPLEMENTED (needs desktop)"
    "S09" = "IMPLEMENTED"; "S10" = "IMPLEMENTED"; "S11" = "IMPLEMENTED"; "S12" = "IMPLEMENTED"
    "S13" = "IMPLEMENTED"; "S14" = "IMPLEMENTED"; "S15" = "IMPLEMENTED"; "S16" = "IMPLEMENTED (optional -PreviousMsi)"
}

$script:W_Repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$script:W_Sys = Join-Path $env:SystemRoot "System32"
$script:W_Msiexec = Join-Path $script:W_Sys "msiexec.exe"
$script:W_Taskkill = Join-Path $script:W_Sys "taskkill.exe"
$script:W_Utf8 = New-Object System.Text.UTF8Encoding($false)
$script:W_Out = ""
$script:W_Home = ""
$script:W_Msi = ""
$script:W_InstallDir = ""
$script:W_Bin = ""
$script:W_Worker = ""
$script:W_ExtractExeSha = ""
$script:W_Desktop = $false
$script:W_AbortSeen = $false
$script:W_ArpKey = ""
$script:W_ProductCode = ""
$script:W_AppLaunched = $false
$script:W_Gui = 180
$script:W_Names = @{}
$script:W_Results = New-Object System.Collections.ArrayList
$script:W_Evidence = @{}
$script:W_Recorded = @{}
# The expected `fotella --version` line: SMOKE_EXPECTED_VERSION when set, else
# [workspace.package] version from the repo's Cargo.toml (never hardcoded).
function W-WorkspaceVersion {
    $toml = Join-Path $script:W_Repo "Cargo.toml"
    if (-not (Test-Path -LiteralPath $toml)) { return "" }
    $inPkg = $false
    foreach ($line in [System.IO.File]::ReadAllLines($toml)) {
        $t = $line.Trim()
        if ($t.StartsWith("[")) { $inPkg = ($t -eq "[workspace.package]"); continue }
        if ($inPkg -and $t -match '^version\s*=\s*"([^"]+)"') { return $Matches[1] }
    }
    return ""
}
$script:W_Version = if ($env:SMOKE_EXPECTED_VERSION) { "fotella $env:SMOKE_EXPECTED_VERSION" } else { "fotella $(W-WorkspaceVersion)" }
$script:W_RunsLog = ""
$script:W_PanicPath = ""
$script:W_PanicStart = -1

function W-Now { return [int][DateTimeOffset]::UtcNow.ToUnixTimeSeconds() }

function W-Append([string]$Path, [string]$Text) {
    [System.IO.File]::AppendAllText($Path, $Text + "`r`n", $script:W_Utf8)
}

function W-Read([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) { return "" }
    return [System.IO.File]::ReadAllText($Path, $script:W_Utf8)
}

function W-Log([string]$Id, [string]$Text) { W-Append (Join-Path $script:W_Out "$Id.log") $Text }

function W-Ev([string]$Id, [string]$Key, $Value) {
    $v = ([string]$Value) -replace "[\r\n]+", " | "
    W-Log $Id "$Key=$v"
    if (-not $script:W_Evidence.ContainsKey($Id)) { $script:W_Evidence[$Id] = [ordered]@{} }
    $script:W_Evidence[$Id][$Key] = $v
}

function W-Rec([string]$Result, [string]$Id, [int]$Start, [string]$Detail) {
    $secs = (W-Now) - $Start
    $script:W_Recorded[$Id] = $true
    $null = $script:W_Results.Add([pscustomobject]@{ Id = $Id; Result = $Result; Detail = $Detail })
    Record $Result $Id $script:W_Names[$Id] ([string]$secs) $Detail
}

function W-Sha([string]$Path) { return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLower() }

function W-Q([string]$s) {
    if ($s -eq "") { return '""' }
    if ($s -match '[\s"]') { return '"' + ($s -replace '"', '\"') + '"' }
    return $s
}

# W-Run TIMEOUT STDOUTFILE EXE ARGS [STDIN] [APPENV] [EXTRA]: run with a hard timeout.
# ARGS are already-quoted strings. stdout goes to STDOUTFILE and stderr to
# STDOUTFILE.err. Returns an object with Code (124 on timeout) and TimedOut.
# APPENV redirects the profile into the smoke user home and clears FOTELLA_* overrides.
function W-Run([int]$TimeoutSec, [string]$OutFile, [string]$Exe, [string[]]$ArgList, [string]$StdinFile, [bool]$AppEnv, [hashtable]$Extra) {
    $names = @("USERPROFILE", "HOME", "LOCALAPPDATA", "APPDATA", "FOTELLA_RAW_WORKER", "FOTELLA_PANIC_LOG", "FOTELLA_RAW_WORKER_PROBES")
    $saved = @{}
    foreach ($n in $names) { $saved[$n] = [Environment]::GetEnvironmentVariable($n, "Process") }
    $extraSaved = @{}
    $code = -1
    $timedOut = $false
    try {
        if ($AppEnv) {
            $h = $script:W_Home
            $env:USERPROFILE = $h
            $env:HOME = $h
            $env:LOCALAPPDATA = Join-Path $h "AppData\Local"
            $env:APPDATA = Join-Path $h "AppData\Roaming"
            foreach ($n in @("FOTELLA_RAW_WORKER", "FOTELLA_PANIC_LOG", "FOTELLA_RAW_WORKER_PROBES")) {
                [Environment]::SetEnvironmentVariable($n, $null, "Process")
            }
        }
        if ($Extra) {
            foreach ($k in $Extra.Keys) {
                $extraSaved[$k] = [Environment]::GetEnvironmentVariable($k, "Process")
                [Environment]::SetEnvironmentVariable($k, [string]$Extra[$k], "Process")
            }
        }
        $sp = @{
            FilePath = $Exe
            RedirectStandardOutput = $OutFile
            RedirectStandardError = ($OutFile + ".err")
            PassThru = $true
            NoNewWindow = $true
            ErrorAction = "Stop"
        }
        if ($ArgList -and $ArgList.Count -gt 0) { $sp["ArgumentList"] = ($ArgList -join " ") }
        if ($StdinFile) { $sp["RedirectStandardInput"] = $StdinFile }
        $p = Start-Process @sp
        $null = $p.Handle
        if (-not $p.WaitForExit($TimeoutSec * 1000)) {
            $timedOut = $true
            $tk = Start-Process -FilePath $script:W_Taskkill -ArgumentList @("/T", "/F", "/PID", [string]$p.Id) -PassThru -NoNewWindow -Wait -ErrorAction SilentlyContinue
            $null = $p.WaitForExit(15000)
            $code = 124
        } else {
            $p.WaitForExit()
            $code = $p.ExitCode
        }
    } catch {
        $code = -2
        W-Append ($OutFile + ".err") ("W-Run exception: " + $_.Exception.Message)
    } finally {
        foreach ($n in $names) { [Environment]::SetEnvironmentVariable($n, $saved[$n], "Process") }
        foreach ($k in $extraSaved.Keys) { [Environment]::SetEnvironmentVariable($k, $extraSaved[$k], "Process") }
    }
    if ($script:W_RunsLog) {
        W-Append $script:W_RunsLog ("{0} rc={1} {2} {3}" -f (Get-Date).ToUniversalTime().ToString("HH:mm:ssZ"), $code, (Split-Path -Leaf $Exe), ($ArgList -join " "))
    }
    if ($AppEnv -and -not $timedOut -and $code -lt -1000000000) { $script:W_Abort = $true; $script:W_AbortSeen = $true }
    return [pscustomobject]@{ Code = $code; TimedOut = $timedOut }
}

# Run the installed fotella.exe with --log-file; returns the run object. The log text is
# read by the caller from LogFile (the stdout of a GUI-subsystem exe is not a record).
function W-App([int]$TimeoutSec, [string]$LogFile, [string[]]$AppArgs) {
    $a = @()
    foreach ($x in $AppArgs) { $a += (W-Q $x) }
    $a += "--log-file"
    $a += (W-Q $LogFile)
    if (Test-Path -LiteralPath $LogFile) { Remove-Item -LiteralPath $LogFile -Force -ErrorAction SilentlyContinue }
    return (W-Run $TimeoutSec ($LogFile + ".stdout") $script:W_Bin $a "" $true $null)
}

function W-Msi([int]$TimeoutSec, [string]$LogName, [string[]]$MsiArgs) {
    $log = Join-Path $script:W_Out $LogName
    $a = @($MsiArgs) + @("/qn", "/norestart", "/l*v", (W-Q $log))
    return (W-Run $TimeoutSec (Join-Path $script:W_Out ($LogName + ".run")) $script:W_Msiexec $a "" $false $null)
}

# Digest of every file under a tree: lower-cased relative path TAB sha256, ordinal sorted.
function W-Digest([string]$Dir, [string]$OutFile) {
    $rows = New-Object System.Collections.ArrayList
    if (Test-Path -LiteralPath $Dir) {
        $base = (Resolve-Path -LiteralPath $Dir).Path.TrimEnd("\")
        foreach ($f in (Get-ChildItem -LiteralPath $Dir -Recurse -File -Force -ErrorAction SilentlyContinue)) {
            $rel = $f.FullName.Substring($base.Length).TrimStart("\").Replace("\", "/").ToLower()
            try { $h = W-Sha $f.FullName } catch { $h = "unreadable" }
            $null = $rows.Add("$rel`t$h")
        }
    }
    $arr = $rows.ToArray()
    [Array]::Sort($arr, [StringComparer]::Ordinal)
    [System.IO.File]::WriteAllText($OutFile, ($arr -join "`n") + $(if ($arr.Count -gt 0) { "`n" } else { "" }), $script:W_Utf8)
    return $arr.Count
}

function W-SameFile([string]$A, [string]$B) { return ((W-Read $A) -ceq (W-Read $B)) }

function W-NeedsDesktop([string]$Id, [int]$Start, [string]$What) {
    if ($script:W_Desktop) { return $false }
    W-Ev $Id desktop_available false
    W-Rec FAIL $Id $Start ("no interactive desktop session (session_id=" + $script:W_SessionId + "): " + $What + " not attempted; rerun in an RDP/console session or set SMOKE_FORCE_WINDOWED=1")
    return $true
}

# Reads the PE headers of an exe: subsystem, OS version and the static import table.
function W-PeInfo([string]$Path) {
    $b = [System.IO.File]::ReadAllBytes($Path)
    if ($b.Length -lt 64 -or $b[0] -ne 0x4D -or $b[1] -ne 0x5A) { throw "not an MZ file: $Path" }
    $pe = [BitConverter]::ToInt32($b, 0x3C)
    if ([BitConverter]::ToUInt32($b, $pe) -ne 0x4550) { throw "no PE signature: $Path" }
    $nsec = [BitConverter]::ToUInt16($b, $pe + 6)
    $optSize = [BitConverter]::ToUInt16($b, $pe + 20)
    $opt = $pe + 24
    $magic = [BitConverter]::ToUInt16($b, $opt)
    $subsys = [BitConverter]::ToUInt16($b, $opt + 68)
    $osMaj = [BitConverter]::ToUInt16($b, $opt + 40)
    $osMin = [BitConverter]::ToUInt16($b, $opt + 42)
    if ($magic -eq 0x20B) { $dd = $opt + 112 } else { $dd = $opt + 96 }
    $impRva = [BitConverter]::ToUInt32($b, $dd + 8)
    $secs = @()
    for ($i = 0; $i -lt $nsec; $i++) {
        $s = $opt + $optSize + 40 * $i
        $secs += ,@([BitConverter]::ToUInt32($b, $s + 12), [BitConverter]::ToUInt32($b, $s + 8), [BitConverter]::ToUInt32($b, $s + 16), [BitConverter]::ToUInt32($b, $s + 20))
    }
    $toOff = {
        param([uint32]$rva)
        foreach ($s in $secs) {
            $span = [Math]::Max([uint32]$s[1], [uint32]$s[2])
            if ($rva -ge $s[0] -and $rva -lt ($s[0] + $span)) { return [int]($rva - $s[0] + $s[3]) }
        }
        return -1
    }
    $imports = @()
    if ($impRva -ne 0) {
        $off = & $toOff $impRva
        while ($off -ge 0 -and ($off + 20) -le $b.Length) {
            $nameRva = [BitConverter]::ToUInt32($b, $off + 12)
            if ($nameRva -eq 0 -and [BitConverter]::ToUInt32($b, $off) -eq 0) { break }
            $no = & $toOff $nameRva
            if ($no -lt 0) { break }
            $e = $no
            while ($e -lt $b.Length -and $b[$e] -ne 0) { $e++ }
            $imports += [System.Text.Encoding]::ASCII.GetString($b, $no, $e - $no)
            $off += 20
        }
    }
    return [pscustomobject]@{ Subsystem = $subsys; OsVersion = "$osMaj.$osMin"; Imports = $imports; Pe32Plus = ($magic -eq 0x20B) }
}

# Small stdlib-free PNGs (zlib via DeflateStream), so the windowed runs have photos.
function W-MakePng([string]$Path, [int]$W, [int]$H, [scriptblock]$Pix) {
    $crcT = New-Object 'uint32[]' 256
    for ($n = 0; $n -lt 256; $n++) {
        [uint32]$c = $n
        for ($k = 0; $k -lt 8; $k++) { if ($c -band 1) { $c = [uint32](3988292384 -bxor [uint32]($c -shr 1)) } else { $c = [uint32]($c -shr 1) } }
        $crcT[$n] = $c
    }
    $raw = New-Object System.Collections.Generic.List[byte]
    for ($y = 0; $y -lt $H; $y++) {
        $raw.Add(0)
        for ($x = 0; $x -lt $W; $x++) { foreach ($v in (& $Pix $x $y)) { $raw.Add([byte]($v -band 255)) } }
    }
    $rb = $raw.ToArray()
    [uint32]$a = 1; [uint32]$bb = 0
    foreach ($v in $rb) { $a = ($a + $v) % 65521; $bb = ($bb + $a) % 65521 }
    $ms = New-Object System.IO.MemoryStream
    $ms.WriteByte(0x78); $ms.WriteByte(0x9C)
    $ds = New-Object System.IO.Compression.DeflateStream($ms, [System.IO.Compression.CompressionMode]::Compress, $true)
    $ds.Write($rb, 0, $rb.Length); $ds.Close()
    $ad = [uint32](($bb -shl 16) -bor $a)
    foreach ($sh in 24, 16, 8, 0) { $ms.WriteByte([byte](($ad -shr $sh) -band 255)) }
    $idat = $ms.ToArray()
    $be = { param([uint32]$v) [byte[]]@((($v -shr 24) -band 255), (($v -shr 16) -band 255), (($v -shr 8) -band 255), ($v -band 255)) }
    $chunk = {
        param([string]$type, [byte[]]$data)
        $tb = [System.Text.Encoding]::ASCII.GetBytes($type)
        $body = $tb + $data
        [uint32]$crc = 4294967295
        foreach ($v in $body) { $crc = [uint32]($crcT[($crc -bxor $v) -band 255] -bxor ($crc -shr 8)) }
        $crc = [uint32]([uint32]$crc -bxor [uint32]4294967295)
        return ((& $be ([uint32]$data.Length)) + $body + (& $be $crc))
    }
    $iend = New-Object byte[] 0
    $ihdr = (& $be ([uint32]$W)) + (& $be ([uint32]$H)) + [byte[]]@(8, 2, 0, 0, 0)
    $png = [byte[]]@(0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A) + (& $chunk "IHDR" $ihdr) + (& $chunk "IDAT" $idat) + (& $chunk "IEND" $iend)
    [System.IO.File]::WriteAllBytes($Path, $png)
}

function W-MakePngs([string]$Dir) {
    New-Item -ItemType Directory -Force -Path $Dir | Out-Null
    W-MakePng (Join-Path $Dir "sample-1.png") 96 64 { param($x, $y) @((($x * 2) % 256), (($y * 3) % 256), 128) }
    W-MakePng (Join-Path $Dir "sample-2.png") 96 64 { param($x, $y) @(200, (($x + $y) % 256), ($x % 256)) }
    W-MakePng (Join-Path $Dir "sample-3.png") 64 96 { param($x, $y) @((($x * $y) % 256), 90, (($y * 2) % 256)) }
}

# ---------------------------------------------------------------------------
# S01 clean-host-and-digest-precheck
# ---------------------------------------------------------------------------
function W-S01 {
    $t0 = W-Now
    $ok = $true
    $detail = ""
    W-Ev S01 sanitised_path $env:Path
    $tools = @()
    foreach ($t in @("cargo", "rustc", "rustup")) { if (Get-Command $t -ErrorAction SilentlyContinue) { $tools += $t } }
    if ($tools.Count -gt 0) { $ok = $false; $detail = "dev tool on PATH: " + ($tools -join ",") }
    W-Ev S01 dev_tools_on_path $(if ($tools.Count -eq 0) { "none" } else { $tools -join "," })
    $admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
    W-Ev S01 account ([Security.Principal.WindowsIdentity]::GetCurrent().Name)
    W-Ev S01 elevated $admin
    W-Ev S01 session_id $script:W_SessionId
    W-Ev S01 session_name $(if ($env:SESSIONNAME) { $env:SESSIONNAME } else { "none" })
    W-Ev S01 user_interactive ([Environment]::UserInteractive)
    W-Ev S01 session_type $(if ($script:W_Desktop) { "interactive-desktop" } else { "non-interactive (no desktop)" })
    W-Ev S01 ssh_connection $(if ($env:SSH_CONNECTION) { $env:SSH_CONNECTION } else { "none" })
    W-Ev S01 force_windowed $(if ($env:SMOKE_FORCE_WINDOWED) { $env:SMOKE_FORCE_WINDOWED } else { "unset" })
    W-Ev S01 smoke_user_home $script:W_Home
    W-Ev S01 host_id ($env:COMPUTERNAME.ToLower())
    if (-not $script:W_Msi -or -not (Test-Path -LiteralPath $script:W_Msi -PathType Leaf)) {
        W-Rec FAIL S01 $t0 ("artifact not found: " + $env:SMOKE_ARTIFACT); return
    }
    $got = W-Sha $script:W_Msi
    $bytes = (Get-Item -LiteralPath $script:W_Msi).Length
    W-Ev S01 artifact_sha256 $got
    W-Ev S01 artifact_bytes $bytes
    W-Ev S01 expected_sha256 $env:SMOKE_EXPECTED_SHA256
    if (-not $env:SMOKE_EXPECTED_SHA256 -or $got -ne $env:SMOKE_EXPECTED_SHA256.ToLower()) {
        $ok = $false; $detail = "artifact sha256 $got != expected " + $env:SMOKE_EXPECTED_SHA256
    }
    $cr2 = Join-Path $env:SMOKE_RAW_CORPUS "cc0\eos20d-raw.cr2"
    $manifest = W-Read (Join-Path $script:W_Repo "ci\raw-corpus\manifest.json")
    $m = [regex]::Match($manifest, '"path"\s*:\s*"cc0/eos20d-raw\.cr2"[^}]*?"bytes"\s*:\s*(\d+)[^}]*?"sha256"\s*:\s*"([0-9a-fA-F]{64})"')
    if ((Test-Path -LiteralPath $cr2) -and $m.Success) {
        $csha = W-Sha $cr2
        $cbytes = (Get-Item -LiteralPath $cr2).Length
        W-Log S01 "corpus cr2 sha256=$csha bytes=$cbytes manifest_sha256=$($m.Groups[2].Value) manifest_bytes=$($m.Groups[1].Value)"
        if ($csha -eq $m.Groups[2].Value.ToLower() -and [string]$cbytes -eq $m.Groups[1].Value -and $cbytes -eq 7489116) {
            W-Ev S01 corpus_fixture_verified true
        } else {
            W-Ev S01 corpus_fixture_verified false
            $ok = $false; $detail = ($detail + "; corpus fixture mismatch").TrimStart("; ")
        }
    } else {
        W-Ev S01 corpus_fixture_verified false
        $ok = $false; $detail = ($detail + "; corpus fixture or manifest entry missing").TrimStart("; ")
    }
    if ($ok) { W-Rec PASS S01 $t0 "sha256 match, $bytes bytes, corpus fixture verified, session_id=$($script:W_SessionId) desktop=$($script:W_Desktop)" }
    else { W-Rec FAIL S01 $t0 $detail }
}

# ---------------------------------------------------------------------------
# S02 artifact-layout-and-notices (msiexec /a administrative extract)
# ---------------------------------------------------------------------------
function W-S02 {
    $t0 = W-Now
    $ok = $true
    $fails = @()
    $ext = Join-Path $script:W_Out "admin-extract"
    if (Test-Path -LiteralPath $ext) { Remove-Item -LiteralPath $ext -Recurse -Force -ErrorAction SilentlyContinue }
    New-Item -ItemType Directory -Force -Path $ext | Out-Null
    $r = W-Msi 600 "S02-msiexec-admin.log" @("/a", (W-Q $script:W_Msi), ("TARGETDIR=" + (W-Q $ext)))
    W-Ev S02 admin_extract_exit $r.Code
    W-Ev S02 extract_method "msiexec /a (administrative image) into admin-extract"
    $exe = Get-ChildItem -LiteralPath $ext -Recurse -File -Filter "fotella.exe" -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($r.Code -ne 0 -or -not $exe) {
        W-Rec FAIL S02 $t0 ("msiexec /a exit=" + $r.Code + "; fotella.exe " + $(if ($exe) { "found" } else { "not found" }) + " in extract (admin image may need administrator rights; see S02-msiexec-admin.log)"); return
    }
    $root = $exe.DirectoryName
    W-Ev S02 extract_root $root
    $script:W_ExtractExeSha = W-Sha $exe.FullName
    # [[windows.entries]] rows from the manifest: path and kind.
    $toml = (W-Read (Join-Path $script:W_Repo "packaging\expected-contents.toml")) -split "\r?\n"
    $entries = @(); $inWin = $false; $cur = $null
    foreach ($line in $toml) {
        if ($line -match '^\s*\[\[windows\.entries\]\]') { $inWin = $true; $cur = @{ path = ""; kind = "" }; $entries += ,$cur; continue }
        if ($line -match '^\s*\[') { $inWin = $false; continue }
        if ($inWin -and $line -match '^\s*path\s*=\s*"([^"]*)"') { $cur.path = $Matches[1] }
        if ($inWin -and $line -match '^\s*kind\s*=\s*"([^"]*)"') { $cur.kind = $Matches[1] }
    }
    W-Ev S02 expected_entries $entries.Count
    if ($entries.Count -eq 0) { W-Rec FAIL S02 $t0 "no [[windows.entries]] rows read from packaging\expected-contents.toml"; return }
    $expectedSet = @{}
    foreach ($e in $entries) {
        $rel = $e.path.Replace("\", "/")
        $expectedSet[$rel.ToLower()] = $true
        $f = Join-Path $root ($rel.Replace("/", "\"))
        if (-not (Test-Path -LiteralPath $f -PathType Leaf) -or (Get-Item -LiteralPath $f).Length -le 0) { $ok = $false; $fails += "missing:$rel" }
    }
    $tree = @()
    $rootFull = (Resolve-Path -LiteralPath $root).Path.TrimEnd("\")
    $extFull = (Resolve-Path -LiteralPath $ext).Path.TrimEnd("\")
    foreach ($f in (Get-ChildItem -LiteralPath $ext -Recurse -File -Force)) {
        if ($f.DirectoryName.TrimEnd("\") -ieq $extFull -and $f.Extension -ieq ".msi") { continue }   # the admin image's own msi copy
        if ($f.FullName.StartsWith($rootFull + "\", [StringComparison]::OrdinalIgnoreCase)) {
            $tree += $f.FullName.Substring($rootFull.Length + 1).Replace("\", "/")
        } else {
            $tree += "<outside-root>/" + $f.FullName.Substring($extFull.Length + 1).Replace("\", "/")
        }
    }
    W-Log S02 "bundled_files_manifest:"
    foreach ($t in ($tree | Sort-Object)) { W-Log S02 $t }
    W-Ev S02 bundled_files_count $tree.Count
    $extras = @($tree | Where-Object { -not $expectedSet.ContainsKey($_.ToLower()) })
    if ($extras.Count -gt 0) { $ok = $false; $fails += ("unexpected:" + ($extras -join ",")) }
    $weights = @($tree | Where-Object { $_ -match '\.(onnx|pt|safetensors|bin)$' })
    W-Ev S02 model_weight_files $(if ($weights.Count) { $weights -join "," } else { "none" })
    if ($weights.Count) { $ok = $false; $fails += "model-weights" }
    $wine = @($tree | Where-Object { $_ -match 'wine' })
    W-Ev S02 wine_files $(if ($wine.Count) { $wine -join "," } else { "none" })
    if ($wine.Count) { $ok = $false; $fails += "wine-files" }
    # Dependents: dumpbin is not on a clean host, so a pure PowerShell PE import-table reader is used.
    W-Ev S02 dependents_method "PowerShell PE import-table reader (dumpbin not used; static imports only, delay-load imports not listed)"
    $dllLog = New-Object System.Collections.ArrayList
    $minos = @()
    foreach ($n in @("fotella.exe", "fotella-raw-worker.exe")) {
        $p = Join-Path $root $n
        if (-not (Test-Path -LiteralPath $p)) { continue }
        try { $pi = W-PeInfo $p } catch { $ok = $false; $fails += "pe-read:$n"; W-Log S02 "PE read failed for $n : $($_.Exception.Message)"; continue }
        $null = $dllLog.Add("$n subsystem=$($pi.Subsystem) pe32plus=$($pi.Pe32Plus) os=$($pi.OsVersion)")
        $minos += "${n}:subsystem=$($pi.Subsystem),os=$($pi.OsVersion)"
        if ($pi.Subsystem -ne 2) { $ok = $false; $fails += "not-gui-subsystem:$n" }
        foreach ($d in $pi.Imports) {
            $l = $d.ToLower()
            $sysOk = ($l -match '^(api|ext)-ms-win-') -or (Test-Path -LiteralPath (Join-Path $script:W_Sys $d))
            $redist = $l -match '^(vcruntime|msvcp|concrt|vcomp|vccorlib)\d'
            $null = $dllLog.Add("  imports $d" + $(if ($redist) { "  [REDISTRIBUTABLE]" } elseif (-not $sysOk) { "  [NOT-IN-SYSTEM32]" } else { "" }))
            if ($redist) { $ok = $false; $fails += "redistributable-dependent:$n->$d" }
            elseif (-not $sysOk) { $ok = $false; $fails += "non-system-dependent:$n->$d" }
        }
    }
    W-Log S02 "dynamic_libs_log:"
    foreach ($l in $dllLog) { W-Log S02 $l }
    W-Ev S02 max_glibc_or_minos ($minos -join "; ")
    if ($ok) { W-Rec PASS S02 $t0 "all $($entries.Count) manifest entries present, no extras, 0 model weights, system-only imports, GUI subsystem; $($minos -join '; ')" }
    else { W-Rec FAIL S02 $t0 ("layout:" + ($fails -join " ")) }
}

# ---------------------------------------------------------------------------
# S03 unsigned-posture-record (the installed exe is re-checked at S04)
# ---------------------------------------------------------------------------
function W-S03 {
    $t0 = W-Now
    $ok = $true
    $fails = @()
    $targets = @(,@("msi", $script:W_Msi))
    $ext = Get-ChildItem -LiteralPath (Join-Path $script:W_Out "admin-extract") -Recurse -File -Filter "fotella.exe" -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($ext) { $targets += ,@("extracted_fotella_exe", $ext.FullName) } else { $ok = $false; $fails += "no-extracted-exe(S02)" }
    $summary = @()
    W-Log S03 "signature_probe_output (Get-AuthenticodeSignature):"
    foreach ($t in $targets) {
        $s = Get-AuthenticodeSignature -LiteralPath $t[1]
        W-Log S03 ("{0}: Status={1} StatusMessage={2} Signer={3} Path={4}" -f $t[0], $s.Status, $s.StatusMessage, $(if ($s.SignerCertificate) { $s.SignerCertificate.Subject } else { "none" }), $t[1])
        W-Ev S03 ($t[0] + "_status") $s.Status
        $summary += ($t[0] + "=" + $s.Status)
        if ([string]$s.Status -ne "NotSigned") { $ok = $false; $fails += ($t[0] + "-" + $s.Status) }
    }
    W-Ev S03 signing_posture $(if ($ok) { "NotSigned" } else { "unexpected" })
    if ($ok) { W-Rec PASS S03 $t0 ("Status NotSigned: " + ($summary -join ", ") + "; installed fotella.exe re-checked in S04") }
    else { W-Rec FAIL S03 $t0 ("posture:" + ($fails -join " ")) }
}

# Packed GUID (Windows Installer "squished" form used under Installer\Products and
# UserData\<SID>\Products): the first three GUID groups are reversed character by
# character, the last two groups have each byte's two nibbles swapped.
function W-PackGuid([string]$Guid) {
    $h = ($Guid -replace '[{}\-]', '').ToUpper()
    if ($h -notmatch '^[0-9A-F]{32}$') { throw "not a GUID: $Guid" }
    $rev = { param([string]$x) $c = $x.ToCharArray(); [Array]::Reverse($c); return (-join $c) }
    $out = (& $rev $h.Substring(0, 8)) + (& $rev $h.Substring(8, 4)) + (& $rev $h.Substring(12, 4))
    $tail = $h.Substring(16)
    for ($i = 0; $i -lt $tail.Length; $i += 2) { $out += $tail.Substring($i + 1, 1) + $tail.Substring($i, 1) }
    return $out
}

# ProductCode of the MSI under test, from its Property table (WindowsInstaller.Installer
# COM, late bound). Returns "" on any failure.
function W-ProductCode([string]$MsiPath) {
    $db = $null; $view = $null; $rec = $null
    try {
        $i = New-Object -ComObject WindowsInstaller.Installer
        $db = $i.GetType().InvokeMember('OpenDatabase', 'InvokeMethod', $null, $i, @($MsiPath, 0))
        $view = $db.GetType().InvokeMember('OpenView', 'InvokeMethod', $null, $db, @("SELECT ``Value`` FROM ``Property`` WHERE ``Property``='ProductCode'"))
        $null = $view.GetType().InvokeMember('Execute', 'InvokeMethod', $null, $view, $null)
        $rec = $view.GetType().InvokeMember('Fetch', 'InvokeMethod', $null, $view, $null)
        if ($null -eq $rec) { return "" }
        return [string]$rec.GetType().InvokeMember('StringData', 'GetProperty', $null, $rec, @(1))
    } catch { return "" }
}

# ARP lookup keyed on the ProductCode of the MSI under test (never on DisplayName).
# Observed on sigmagamehostvm 2026-11-08 for an ELEVATED per-user /i of this MSI
# (docs: w1-msi-scope-evidence): the ARP key was at native HKLM
# Software\Microsoft\Windows\CurrentVersion\Uninstall\{ProductCode}, nothing under HKCU
# Uninstall, while the install context was per-user (UserData\<user SID>\Products\<packed>
# and HKCU Installer\Products\<packed>). Non-elevated placement is a separate record,
# not yet observed, so all three hives are searched. Returns an object, or $null when
# the ProductCode cannot be read.
function W-FindArp([string]$ProductCode) {
    if (-not $ProductCode) { return $null }
    $packed = W-PackGuid $ProductCode
    $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    $uninst = "Microsoft\Windows\CurrentVersion\Uninstall\" + $ProductCode
    $cands = @(
        @("HKLM", ("HKLM:\SOFTWARE\" + $uninst)),
        @("HKLM-WOW6432Node", ("HKLM:\SOFTWARE\WOW6432Node\" + $uninst)),
        @("HKCU", ("HKCU:\Software\" + $uninst))
    )
    $hive = ""; $key = ""; $ver = ""; $dn = ""
    foreach ($c in $cands) {
        if (Test-Path -LiteralPath $c[1]) {
            $hive = $c[0]; $key = $c[1]
            $p = Get-ItemProperty -LiteralPath $c[1] -ErrorAction SilentlyContinue
            if ($p) { $ver = [string]$p.DisplayVersion; $dn = [string]$p.DisplayName }
            break
        }
    }
    $ud = "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Installer\UserData\" + $sid + "\Products\" + $packed
    $hk = "HKCU:\Software\Microsoft\Installer\Products\" + $packed
    $sys = "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Installer\UserData\S-1-5-18\Products\" + $packed
    return [pscustomobject]@{
        ProductCode = $ProductCode; Packed = $packed; Sid = $sid
        Hive = $hive; Key = $key; DisplayVersion = $ver; DisplayName = $dn
        KeyLeaf = $(if ($key) { Split-Path -Leaf $key } else { "" })
        UserDataKey = $ud; UserDataExists = (Test-Path -LiteralPath $ud)
        HkcuProductKey = $hk; HkcuProductExists = (Test-Path -LiteralPath $hk)
        SystemKey = $sys; SystemExists = (Test-Path -LiteralPath $sys)
    }
}

# ---------------------------------------------------------------------------
# S04 clean-install (per-user MSI, no elevation)
# ---------------------------------------------------------------------------
function W-S04 {
    $t0 = W-Now
    $script:W_InstallDir = Join-Path $env:LOCALAPPDATA "Programs\Fotella"
    $script:W_Bin = Join-Path $script:W_InstallDir "fotella.exe"
    $script:W_Worker = Join-Path $script:W_InstallDir "fotella-raw-worker.exe"
    W-Ev S04 install_dir $script:W_InstallDir
    if (Test-Path -LiteralPath $script:W_Bin) {
        W-Rec FAIL S04 $t0 ("host is not clean: " + $script:W_Bin + " already exists before the install"); return
    }
    $r = W-Msi 900 "install.log" @("/i", (W-Q $script:W_Msi))
    W-Ev S04 install_exit_code $r.Code
    W-Ev S04 installed_bin_path $script:W_Bin
    W-Ev S04 installed_worker_path $script:W_Worker
    $binOk = Test-Path -LiteralPath $script:W_Bin -PathType Leaf
    $wrkOk = Test-Path -LiteralPath $script:W_Worker -PathType Leaf
    $mz = $false
    if ($binOk -and $wrkOk) {
        $mz = ([System.IO.File]::ReadAllBytes($script:W_Bin)[0] -eq 0x4D) -and ([System.IO.File]::ReadAllBytes($script:W_Worker)[0] -eq 0x4D)
    }
    $instLog = W-Read (Join-Path $script:W_Out "install.log")
    $logOk = $instLog -match "Installation success or error status: 0"
    W-Ev S04 msi_log_success_line $logOk
    $same = $false
    if ($binOk -and $script:W_ExtractExeSha) {
        $same = ((W-Sha $script:W_Bin) -eq $script:W_ExtractExeSha)
        W-Ev S04 installed_exe_matches_extracted $same
    }
    $sigStatus = "unchecked"
    if ($binOk) {
        $sigStatus = [string](Get-AuthenticodeSignature -LiteralPath $script:W_Bin).Status
        W-Ev S03 installed_fotella_exe_status $sigStatus
        W-Log S04 ("installed fotella.exe Authenticode Status=" + $sigStatus)
    }
    $script:W_ProductCode = W-ProductCode $script:W_Msi
    $arp = W-FindArp $script:W_ProductCode
    $arpOk = $false
    $ctx = "unknown"
    $arpWhy = ""
    if (-not $arp) { $arpWhy = "ProductCode unreadable from the MSI Property table" }
    else {
        $perUser = $arp.UserDataExists -and $arp.HkcuProductExists -and -not $arp.SystemExists
        $ctx = if ($perUser) { "per-user" } else { "per-machine" }
        $script:W_ArpKey = $arp.Key
        W-Ev S04 product_code $arp.ProductCode
        W-Ev S04 packed_product_code $arp.Packed
        W-Ev S04 arp_hive $(if ($arp.Hive) { $arp.Hive } else { "none" })
        W-Ev S04 arp_key_path $(if ($arp.Key) { $arp.Key } else { "none (looked in HKLM, HKLM Wow6432Node, HKCU for Uninstall\" + $arp.ProductCode + ")" })
        W-Ev S04 userdata_current_sid_key ($arp.UserDataKey + " exists=" + $arp.UserDataExists)
        W-Ev S04 hkcu_installer_products_key ($arp.HkcuProductKey + " exists=" + $arp.HkcuProductExists)
        W-Ev S04 userdata_system_key ($arp.SystemKey + " exists=" + $arp.SystemExists)
        W-Ev S04 install_context $ctx
        W-Ev S04 arp_display_name $arp.DisplayName
        W-Ev S04 arp_key_leaf $arp.KeyLeaf
        W-Ev S04 arp_entry $(if ($arp.Key) { "Fotella " + $arp.DisplayVersion + " at " + $arp.Key } else { "none" })
        if (-not $arp.Key) { $arpWhy = "no ARP key for ProductCode " + $arp.ProductCode }
        elseif ($arp.KeyLeaf -ne $arp.ProductCode) { $arpWhy = "ARP key leaf '" + $arp.KeyLeaf + "' is not the ProductCode " + $arp.ProductCode }
        elseif ($arp.DisplayName -ne "Fotella") { $arpWhy = "ARP DisplayName '" + $arp.DisplayName + "' is not 'Fotella'" }
        elseif ($ctx -ne "per-user") { $arpWhy = "install context is per-machine (product claims per-user)" }
        else { $arpOk = $true }
    }
    if ($arpWhy) { W-Log S04 ("ARP/context failure: " + $arpWhy) }
    if ($r.Code -eq 0 -and $binOk -and $wrkOk -and $mz -and $logOk -and $sigStatus -eq "NotSigned" -and $arpOk) {
        $m = ""
        if (-not $same) { $m = "; WARNING installed exe differs from extracted exe" }
        if ($same -or -not $script:W_ExtractExeSha) {
            W-Rec PASS S04 $t0 ("msiexec /i exit 0, per-user install at " + $script:W_InstallDir + ", fotella.exe + worker present, installed exe NotSigned, ARP " + $arp.Key + ", context " + $ctx + $m)
        } else { W-Rec FAIL S04 $t0 ("installed exe differs from the S02 extracted exe") }
    } else {
        W-Rec FAIL S04 $t0 ("msiexec exit=" + $r.Code + " bin=" + $binOk + " worker=" + $wrkOk + " mz=" + $mz + " logsuccess=" + $logOk + " installed-sig=" + $sigStatus + " arp=" + $arpOk + " (" + $arpWhy + ")")
    }
}

# ---------------------------------------------------------------------------
# S05 zero-arg-and-capability-launch
# ---------------------------------------------------------------------------
function W-S05 {
    $t0 = W-Now
    $ok = $true
    $fails = ""
    if (-not (Test-Path -LiteralPath $script:W_Bin)) { W-Rec FAIL S05 $t0 "precondition missing: installed app (S04)"; return }
    $vlog = Join-Path $script:W_Out "version.log"
    $r = W-App 60 $vlog @("--version")
    $ver = (W-Read $vlog).Trim()
    W-Ev S05 version_stdout $ver
    W-Ev S05 version_stdout_bytes_direct ((Get-Item -LiteralPath ($vlog + ".stdout") -ErrorAction SilentlyContinue).Length)
    W-Ev S05 version_exit $r.Code
    if ($r.Code -ne 0 -or $ver -ne $script:W_Version) { $ok = $false; $fails += " version(rc=$($r.Code),'$ver')" }
    $clog = Join-Path $script:W_Out "caps.log"
    $r = W-App 120 $clog @("--print-capabilities")
    $text = W-Read $clog
    $lines = $text -split "\r?\n"
    $line = ($lines | Where-Object { $_ -like "RAW worker: *" } | Select-Object -First 1)
    $resolved = if ($line) { $line.Substring(12).Trim() } else { "" }
    $caps = @($lines | Where-Object { $_ -match '^capability=' }).Count
    $np = @($lines | Where-Object { $_ -match 'not_probed' }).Count
    W-Ev S05 resolved_worker_path $resolved
    W-Ev S05 capability_lines_count $caps
    W-Ev S05 not_probed_count $np
    W-Ev S05 print_capabilities_exit $r.Code
    $norm = $resolved -replace '^\\\\\?\\', ''
    if ($r.Code -ne 0) { $ok = $false; $fails += " caps-rc=$($r.Code)" }
    if ($norm -ine $script:W_Worker) { $ok = $false; $fails += " worker-path('$norm' != '$($script:W_Worker)')" }
    if ($caps -ne 10) { $ok = $false; $fails += " caps=$caps" }
    if ($np -ne 0) { $ok = $false; $fails += " not_probed=$np" }
    if ($text -match "RAW support unavailable") { $ok = $false; $fails += " raw-unavailable" }
    # Windowed zero-argument launch on the populated Pictures folder: needs a desktop.
    $smokeNote = ""
    if ($script:W_Desktop) {
        $slog = Join-Path $script:W_Out "smoke.log"
        $r = W-App $script:W_Gui $slog @("--smoke")
        $st = W-Read $slog
        W-Ev S05 smoke_exit $r.Code
        $all = (($st -split "\r?\n") | Where-Object { $_ -like "SMOKE all_thumbs *" } | Select-Object -Last 1)
        W-Log S05 ((($st -split "\r?\n") | Where-Object { $_ -match '^(launch:|SMOKE )' }) -join "`r`n")
        $launch = $st -match ("(?m)^launch: no persisted library roots, opening (\\\\\?\\)?" + [regex]::Escape($script:W_Home) + "[\\/]Pictures\s*$")
        if ($r.Code -eq 0 -and $st -match "(?m)^SMOKE first_screen " -and $all -and $all -match " failed=0 " -and $launch) {
            $script:W_AppLaunched = $true
            W-Ev S05 smoke_all_thumbs_ok true; $smokeNote = "; zero-arg smoke: $all"
        } else {
            W-Ev S05 smoke_all_thumbs_ok false; $ok = $false; $fails += " smoke(rc=$($r.Code),'$all',launch=$launch)"
        }
    } else {
        W-Ev S05 smoke_all_thumbs_ok false
        W-Ev S05 smoke_skipped_reason ("no interactive desktop (session_id=" + $script:W_SessionId + ")")
        $ok = $false; $fails += " zero-arg-smoke-not-run(no desktop session)"
    }
    if ($ok) { W-Rec PASS S05 $t0 "$ver; 10 caps, 0 not_probed, sibling worker$smokeNote" }
    else { W-Rec FAIL S05 $t0 $fails.Trim() }
}

# ---------------------------------------------------------------------------
# S06 bundled-raw-worker-decode
# ---------------------------------------------------------------------------
function W-S06 {
    $t0 = W-Now
    $ok = $true
    $fails = ""
    if (-not (Test-Path -LiteralPath $script:W_Bin)) { W-Rec FAIL S06 $t0 "precondition missing: installed app (S04)"; return }
    $rawDir = Join-Path $script:W_Home "Pictures\raw"
    New-Item -ItemType Directory -Force -Path $rawDir | Out-Null
    try { Copy-Item -LiteralPath (Join-Path $env:SMOKE_RAW_CORPUS "cc0\eos20d-raw.cr2") -Destination $rawDir -Force -ErrorAction Stop }
    catch { W-Rec FAIL S06 $t0 ("cannot copy the corpus fixture: " + $_.Exception.Message); return }
    $cr2 = Join-Path $rawDir "eos20d-raw.cr2"
    if ($script:W_Desktop) {
        $rlog = Join-Path $script:W_Out "raw-smoke.log"
        $r = W-App $script:W_Gui $rlog @($rawDir, "--smoke")
        $st = W-Read $rlog
        $all = (($st -split "\r?\n") | Where-Object { $_ -like "SMOKE all_thumbs *" } | Select-Object -Last 1)
        W-Log S06 ((($st -split "\r?\n") | Where-Object { $_ -match '^(RAW worker|launch:|library:|SMOKE |warning)' }) -join "`r`n")
        W-Ev S06 smoke_exit $r.Code
        if ($r.Code -eq 0 -and $all -and $all -match " failed=0 " -and $st -notmatch "RAW support unavailable") {
            $script:W_AppLaunched = $true
            W-Ev S06 raw_decode_status "ok ($all)"
        } else {
            W-Ev S06 raw_decode_status "failed (rc=$($r.Code), $all)"; $ok = $false; $fails += " smoke(rc=$($r.Code),'$all')"
        }
    } else {
        W-Ev S06 raw_decode_status "not run: no interactive desktop (session_id=$($script:W_SessionId)); worker decode below still ran"
        $ok = $false; $fails += " raw-smoke-not-run(no desktop session)"
    }
    # decode-managed prints its probe record, then waits for AUTHORIZE on stdin. No window needed.
    $auth = Join-Path $script:W_Out "s06-authorize.txt"
    [System.IO.File]::WriteAllText($auth, "AUTHORIZE`n", $script:W_Utf8)
    $frame = Join-Path $script:W_Out "s06-frame.bin"
    $wout = Join-Path $script:W_Out "s06-worker.out"
    $r = W-Run 120 $wout $script:W_Worker @("decode-managed", (W-Q $cr2), (W-Q $frame), "400000000") $auth $true @{ FOTELLA_RAW_WORKER_REPORT_RSS = "1" }
    $wtext = (W-Read $wout) + (W-Read ($wout + ".err"))
    $first = (($wtext -split "\r?\n") | Where-Object { $_ } | Select-Object -First 1)
    $fb = if (Test-Path -LiteralPath $frame) { (Get-Item -LiteralPath $frame).Length } else { 0 }
    Remove-Item -LiteralPath $frame -Force -ErrorAction SilentlyContinue
    $rssM = [regex]::Match($wtext, '(?m)^FOTELLA_PEAK_RSS_BYTES=(\d+)')
    $rss = if ($rssM.Success) { $rssM.Groups[1].Value } else { "absent" }
    W-Ev S06 worker_probe_record $first
    W-Ev S06 worker_frame_bytes $fb
    W-Ev S06 worker_exit $r.Code
    W-Ev S06 worker_peak_rss_bytes $rss
    if ($r.Code -ne 0 -or $fb -le 0 -or $rss -eq "absent") { $ok = $false; $fails += " worker(rc=$($r.Code),frame=$fb,rss=$rss)" }
    if ($ok) { W-Rec PASS S06 $t0 "RAW smoke failed=0, worker decode-managed ok, peak RSS $rss B" }
    else { W-Rec FAIL S06 $t0 $fails.Trim() }
}

# ---------------------------------------------------------------------------
# S07a utf8-persistence-script
# ---------------------------------------------------------------------------
# Parse a sidecar or album book (UTF-8) into @{ "section" = @{ key = value } }.
function W-ParseIni([string]$Path) {
    $secs = @{}
    $cur = $null
    foreach ($line in ((W-Read $Path) -split "\r?\n")) {
        if ($line.StartsWith("[") -and $line.EndsWith("]")) {
            $cur = @{}
            $secs[$line.Substring(1, $line.Length - 2)] = $cur
        } elseif ($null -ne $cur -and $line.Contains("=")) {
            $i = $line.IndexOf("=")
            $cur[$line.Substring(0, $i)] = $line.Substring($i + 1)
        }
    }
    return $secs
}

# SHA-256 of the fields, each followed by a newline, as UTF-8 (the same digest as s07a-check.py).
function W-FieldsDigest([string[]]$Fields) {
    $ms = New-Object System.IO.MemoryStream
    foreach ($f in $Fields) {
        $b = $script:W_Utf8.GetBytes($f + "`n")
        $ms.Write($b, 0, $b.Length)
    }
    $sha = [System.Security.Cryptography.SHA256]::Create()
    $h = $sha.ComputeHash($ms.ToArray())
    return (($h | ForEach-Object { $_.ToString("x2") }) -join "")
}

# S07a persistence assertion: read what caption=, keywords=, album-title=,
# album-description= and text= stored, as UTF-8, and compare a digest of it with
# a digest of what the script sent. Returns the list of failures (empty = pass).
function W-S07aDisk([string]$S1, [string]$S2, [string]$S3) {
    $fails = @()
    $token = $null
    $gotTitle = ""; $gotDesc = ""
    $books = @(Get-ChildItem -LiteralPath $script:W_Home -Recurse -File -Force -Filter "fotella-albums.ini" -ErrorAction SilentlyContinue)
    $sidecars = @(Get-ChildItem -LiteralPath $script:W_Home -Recurse -File -Force -Filter ".fotella.ini" -ErrorAction SilentlyContinue)
    W-Ev S07a album_books_found $books.Count
    W-Ev S07a sidecars_found $sidecars.Count
    foreach ($b in $books) {
        $secs = W-ParseIni $b.FullName
        foreach ($k in @($secs.Keys)) {
            if ($k.StartsWith("fotella.album:") -and $secs[$k]["title"] -ceq $S3) {
                $token = $k.Substring("fotella.album:".Length)
                $gotTitle = $secs[$k]["title"]; $gotDesc = [string]$secs[$k]["description"]
            }
        }
    }
    if ($null -eq $token) { $fails += "album-record-absent" }
    $gotCaption = ""; $gotKeywords = ""; $gotText = ""; $gotMember = ""
    foreach ($s in $sidecars) {
        $secs = W-ParseIni $s.FullName
        foreach ($k in @($secs.Keys)) {
            if ($k.StartsWith("fotella.meta:") -and $secs[$k]["caption"] -ceq $S1) {
                $gotCaption = $secs[$k]["caption"]
                $gotKeywords = [string]$secs[$k]["keywords"]
                $gotMember = $(if ($token -and (([string]$secs[$k]["albums"]) -split ",") -contains $token) { "yes" } else { "no" })
                $photo = $k.Substring("fotella.meta:".Length)
                $edit = $secs["fotella.edit:" + $photo]
                if ($edit -and ([string]$edit["text"]).StartsWith("text(")) {
                    $enc = ([string]$edit["text"]).Substring(5)
                    $c = $enc.IndexOf(",")
                    if ($c -ge 0) { $gotText = [System.Uri]::UnescapeDataString($enc.Substring(0, $c)) }
                }
            }
        }
    }
    if (-not $gotCaption) { $fails += "caption-absent" }
    if ($gotKeywords -cne ($S2 + "," + $S3)) { $fails += "keywords-mismatch" }
    if ($gotMember -ne "yes") { $fails += "album-membership-absent" }
    if ($gotText -cne $S1) { $fails += "text-op-absent-or-mismatch" }
    $expected = W-FieldsDigest @($S1, ($S2 + "," + $S3), $S3, $S2, $S1, "yes")
    $readback = W-FieldsDigest @($gotCaption, $gotKeywords, $gotTitle, $gotDesc, $gotText, $gotMember)
    W-Ev S07a utf8_persistence_expected $expected
    W-Ev S07a utf8_persistence_digest $readback
    if ($expected -ne $readback -and $fails.Count -eq 0) { $fails += "digest-mismatch" }
    return $fails
}

function W-S07a {
    $t0 = W-Now
    if (-not (Test-Path -LiteralPath $script:W_Bin)) { W-Rec FAIL S07a $t0 "precondition missing: installed app (S04)"; return }
    # Code points, so this file stays ASCII: Tokyo camera, photo management, Cafe Muenchen.
    $s1 = -join ([char[]](0x6771, 0x4EAC, 0x30AB, 0x30E1, 0x30E9))
    $s2 = -join ([char[]](0x7167, 0x7247, 0x7BA1, 0x7406))
    $s3 = "Caf" + [char]0x00E9 + " M" + [char]0x00FC + "nch" + [char]0x00EB + "n"
    # Usage text first (headless, no window): which edit-script verbs exist at this head.
    $ulog = Join-Path $script:W_Out "s07a-usage.log"
    $null = W-App 30 $ulog @("--help")
    $usage = W-Read $ulog
    $missing = @()
    foreach ($v in @("caption=", "keywords=", "album-title=", "album-description=", "text=")) { if (-not $usage.Contains($v)) { $missing += $v.TrimEnd("=") } }
    if (W-NeedsDesktop S07a $t0 "the --edit-script search UTF-8 echo and persistence runs") { return }
    $alog = Join-Path $script:W_Out "s07a.log.app"
    $script1 = "search=$s1,search=$s2,search=$s3,search="
    $picsDir = Join-Path $script:W_Home "Pictures"
    $r = W-App $script:W_Gui $alog @($picsDir, "--edit-script", $script1)
    $st = W-Read $alog
    W-Log S07a ((($st -split "\r?\n") | Where-Object { $_ -like "EDIT *" }) -join "`r`n")
    $bad = @()
    foreach ($s in @($s1, $s2, $s3)) { if (-not $st.Contains('EDIT search query="' + $s + '"')) { $bad += "search-echo" } }
    if ($st -notmatch "(?m)^EDIT done\s*$") { $bad += "no-EDIT-done(rc=$($r.Code))" }
    W-Ev S07a search_utf8_echo $(if ($bad.Count -eq 0) { "exact" } else { "mismatch:" + ($bad -join ",") })
    if ($missing.Count -gt 0) {
        W-Ev S07a utf8_persistence_digest "not computed"
        W-Ev S07a text_op_rendered false
        W-Rec FAIL S07a $t0 ("precondition missing: edit-script verbs " + ($missing -join " ") + " (P7-I7b); search UTF-8 echo " + $(if ($bad.Count) { "NOT " } else { "" }) + "exact")
        return
    }
    # Session 1: write caption, keywords, an album (title and description) and a
    # text op through the real stores. Index 0 can be the RAW, which refuses a
    # text op, so map the indices with a probe run and use the last PNG (S08
    # edits the first one).
    $probe = "library"
    for ($i = 0; $i -lt 8; $i++) { $probe += ",open=$i,show,back" }
    $plog = Join-Path $script:W_Out "s07a-0.log"
    $null = W-App $script:W_Gui $plog @("--edit-script", $probe)
    $photos = @()
    foreach ($l in ((W-Read $plog) -split "\r?\n")) { if ($l -like "EDIT show *") { $m = [regex]::Match($l, ' photo=(\S+) '); if ($m.Success) { $photos += $m.Groups[1].Value } } }
    W-Log S07a ("index map: " + ($photos -join " "))
    $idx = -1
    for ($i = 0; $i -lt $photos.Count; $i++) { if ($photos[$i] -match '\.png$') { $idx = $i } }
    if ($idx -lt 0) { W-Ev S07a utf8_persistence_digest "not computed"; W-Rec FAIL S07a $t0 "no PNG found in the library index map (probe run)"; return }
    W-Ev S07a edited_index $idx
    $fails = @()
    $script2 = "open=$idx,caption=$s1,keywords=$s2;$s3,album-title=$s3,album-description=$s2,text=$s1,show"
    W-Ev S07a script_session1 $script2
    $l1 = Join-Path $script:W_Out "s07a-1.log"
    $r = W-App $script:W_Gui $l1 @($picsDir, "--edit-script", $script2)
    $t1 = W-Read $l1
    W-Log S07a "session1 rc=$($r.Code)"
    W-Log S07a ((($t1 -split "\r?\n") | Where-Object { $_ -match '^EDIT (caption|keywords|album|text|show|error|done)' }) -join "`r`n")
    if ($r.Code -ne 0 -or $t1 -notmatch "(?m)^EDIT done\s*$") { $fails += "session1(rc=$($r.Code))" }
    if (-not $t1.Contains("EDIT caption saved=true photo=")) { $fails += "caption-not-saved" }
    if (-not $t1.Contains("EDIT keywords saved=true photo=")) { $fails += "keywords-not-saved" }
    if (-not $t1.Contains('EDIT album-title created=true title="' + $s3 + '"')) { $fails += "album-not-created" }
    if (-not $t1.Contains("EDIT album-description saved=true")) { $fails += "album-description-not-saved" }
    # The stored files, read back as UTF-8 and compared by digest.
    $disk = @(W-S07aDisk $s1 $s2 $s3)
    if ($disk.Count -gt 0) { $fails += ("on-disk(" + ($disk -join " ") + ")") }
    # Relaunch: the index finds the photo by the stored caption and keyword, and
    # the edit stack reloads the text op.
    $l2 = Join-Path $script:W_Out "s07a-2.log"
    $r = W-App $script:W_Gui $l2 @("--edit-script", "search=$s1,search=$s2,search=,open=$idx,show")
    $t2 = W-Read $l2
    W-Log S07a ((($t2 -split "\r?\n") | Where-Object { $_ -match '^EDIT (search|show|error|done)' }) -join "`r`n")
    foreach ($s in @($s1, $s2)) {
        $m = [regex]::Match($t2, '(?m)^EDIT search query="' + [regex]::Escape($s) + '" shown=(\d+)')
        if (-not $m.Success -or [int]$m.Groups[1].Value -eq 0) { $fails += "relaunch-search-empty" }
    }
    $textBack = $false
    foreach ($l in ($t2 -split "\r?\n")) { if ($l -like "EDIT show *" -and $l.Contains('text: "' + $s1 + '"')) { $textBack = $true } }
    if (-not $textBack) { $fails += "relaunch-text-op-missing" }
    if ($t2 -notmatch "(?m)^EDIT done\s*$") { $fails += "relaunch-no-EDIT-done(rc=$($r.Code))" }
    W-Ev S07a text_op_rendered "$textBack (text op reloaded from the edit store after relaunch; pixels not compared)"
    if ($bad.Count -gt 0) { $fails += "search-echo" }
    if ($fails.Count -eq 0) {
        W-Rec PASS S07a $t0 "caption, keywords, album title and description, text op stored as UTF-8 and read back (digest match); relaunch search and text op ok; search echo exact"
    } else {
        W-Rec FAIL S07a $t0 ($fails -join " ")
    }
}

# ---------------------------------------------------------------------------
# S07b live-ime-and-keyboard check
# ---------------------------------------------------------------------------
# With SMOKE_IME_ATTESTATION (or out/ime-attestation.json) present, validate the
# operator file as before. Without it, run the automated keyboard-input check (D24,
# Josh 2026-11-08 "Accept automated for now"), the Windows twin of the Linux leg:
# launch the installed app, focus its window, press Ctrl+F, and inject a non-ASCII
# string through SendInput with KEYEVENTF_UNICODE; the edit script's `library` verb
# prints the search field's value back and the leg compares it exactly. This is
# synthetic keyboard input, not a live input method (no preedit/commit attestation).
# It needs an interactive desktop: without one it FAILs, never PASSes.
$script:W_KbLoaded = $false
function W-LoadKb {
    if ($script:W_KbLoaded) { return }
    if (-not ("FotellaKb" -as [type])) {
        Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class FotellaKb {
    [StructLayout(LayoutKind.Sequential)] public struct MOUSEINPUT { public int dx; public int dy; public uint mouseData; public uint dwFlags; public uint time; public IntPtr dwExtraInfo; }
    [StructLayout(LayoutKind.Sequential)] public struct KEYBDINPUT { public ushort wVk; public ushort wScan; public uint dwFlags; public uint time; public IntPtr dwExtraInfo; }
    [StructLayout(LayoutKind.Explicit)] public struct INPUTUNION { [FieldOffset(0)] public MOUSEINPUT mi; [FieldOffset(0)] public KEYBDINPUT ki; }
    [StructLayout(LayoutKind.Sequential)] public struct INPUT { public uint type; public INPUTUNION u; }
    [DllImport("user32.dll", SetLastError = true)] static extern uint SendInput(uint n, INPUT[] inputs, int size);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
    public static uint Send(ushort vk, ushort scan, uint flags) {
        INPUT[] a = new INPUT[1];
        a[0].type = 1;
        a[0].u.ki.wVk = vk; a[0].u.ki.wScan = scan; a[0].u.ki.dwFlags = flags;
        return SendInput(1, a, Marshal.SizeOf(typeof(INPUT)));
    }
    // One SendInput call: every unit's key-down first, then every key-up. Note: this does NOT make winit see a surrogate pair
    // (each unit is still its own VK_PACKET key event with its own WM_CHAR, so winit 0.30 gets two lone halves); the app pairs
    // them itself (crates/fotella-ui/src/surrogate_input.rs). Sending the pair in one call just keeps the halves adjacent.
    public static uint SendUnits(ushort[] units) {
        int n = units.Length;
        INPUT[] a = new INPUT[n * 2];
        for (int i = 0; i < n; i++) {
            a[i].type = 1; a[i].u.ki.wScan = units[i]; a[i].u.ki.dwFlags = 4;
            a[n + i].type = 1; a[n + i].u.ki.wScan = units[i]; a[n + i].u.ki.dwFlags = 6;
        }
        return SendInput((uint)a.Length, a, Marshal.SizeOf(typeof(INPUT)));
    }
    public static bool Focus(IntPtr h) {
        ShowWindow(h, 9);
        keybd_event(0x12, 0, 0, UIntPtr.Zero);
        keybd_event(0x12, 0, 2, UIntPtr.Zero);
        SetForegroundWindow(h);
        return GetForegroundWindow() == h;
    }
}
"@
    }
    $script:W_KbLoaded = $true
}

function W-S07b {
    $t0 = W-Now
    $f = if ($env:SMOKE_IME_ATTESTATION) { $env:SMOKE_IME_ATTESTATION } else { Join-Path $script:W_Out "ime-attestation.json" }
    W-Ev S07b attestation_path $f
    if (Test-Path -LiteralPath $f) {
        try { $d = (W-Read $f) | ConvertFrom-Json } catch { W-Rec FAIL S07b $t0 ("attestation unreadable: " + $_.Exception.Message); return }
        $miss = @()
        foreach ($k in @("ime_operator", "ime_input_source", "preedit_commit_verified")) { if (-not ($d.PSObject.Properties.Name -contains $k)) { $miss += $k } }
        if ($miss.Count) { W-Rec FAIL S07b $t0 ("attestation invalid: missing " + ($miss -join ",")); return }
        if ($d.preedit_commit_verified -ne $true) { W-Rec FAIL S07b $t0 "attestation invalid: preedit_commit_verified is not true"; return }
        $res = "operator=$($d.ime_operator) source=$($d.ime_input_source)"
        W-Ev S07b ime_attestation $res
        W-Rec PASS S07b $t0 $res
        return
    }
    W-Ev S07b method "automated; SendInput KEYEVENTF_UNICODE key events; no live IME attestation"
    if (-not (Test-Path -LiteralPath $script:W_Bin)) { W-Rec FAIL S07b $t0 "precondition missing: installed app (S04)"; return }
    if (W-NeedsDesktop S07b $t0 "the automated SendInput keyboard check (no interactive desktop, no operator attestation)") { return }
    # Code points, so this file stays ASCII: Cafe Muenchen with accents, Tokyo camera (kanji + katakana), grinning-face emoji.
    $text = "Caf" + [char]0x00E9 + " M" + [char]0x00FC + "nch" + [char]0x00EB + "n " +
        (-join ([char[]](0x6771, 0x4EAC, 0x30AB, 0x30E1, 0x30E9))) + " " + [char]::ConvertFromUtf32(0x1F600)
    W-Ev S07b typed_text_codepoints (($text.ToCharArray() | ForEach-Object { "{0:X4}" -f [int]$_ }) -join " ")
    try { W-LoadKb } catch { W-Rec FAIL S07b $t0 ("SendInput helper failed to compile: " + $_.Exception.Message); return }
    $log = Join-Path $script:W_Out "s07b.log.app"
    if (Test-Path -LiteralPath $log) { Remove-Item -LiteralPath $log -Force -ErrorAction SilentlyContinue }
    $pics = Join-Path $script:W_Home "Pictures"
    $names = @("USERPROFILE", "HOME", "LOCALAPPDATA", "APPDATA", "FOTELLA_RAW_WORKER", "FOTELLA_PANIC_LOG", "FOTELLA_RAW_WORKER_PROBES")
    $saved = @{}
    foreach ($n in $names) { $saved[$n] = [Environment]::GetEnvironmentVariable($n, "Process") }
    $p = $null
    $sent = $true
    $focused = $false
    $hwnd = [IntPtr]::Zero
    $winPid = 0
    try {
        $h = $script:W_Home
        $env:USERPROFILE = $h
        $env:HOME = $h
        $env:LOCALAPPDATA = Join-Path $h "AppData\Local"
        $env:APPDATA = Join-Path $h "AppData\Roaming"
        foreach ($n in @("FOTELLA_RAW_WORKER", "FOTELLA_PANIC_LOG", "FOTELLA_RAW_WORKER_PROBES")) { [Environment]::SetEnvironmentVariable($n, $null, "Process") }
        $argl = (W-Q $pics) + " --edit-script " + (W-Q "back,wait=45000,library") + " --log-file " + (W-Q $log)
        $p = Start-Process -FilePath $script:W_Bin -ArgumentList $argl -PassThru -RedirectStandardOutput ($log + ".stdout") -RedirectStandardError ($log + ".stdout.err") -ErrorAction Stop
        $null = $p.Handle
        # Poll for the main window while the app is alive.
        $i = 0
        while ($i -lt 45 -and $hwnd -eq [IntPtr]::Zero) {
            if ($p.HasExited) { W-Ev S07b app_died_before_window $true; break }
            $p.Refresh()
            # With --log-file the parent relaunches itself as a CREATE_NO_WINDOW child that owns the window,
            # so look at the children first and fall back to the parent.
            $owner = $null
            foreach ($c in @(Get-CimInstance Win32_Process -Filter "ParentProcessId=$($p.Id)" -ErrorAction SilentlyContinue)) {
                $cp = Get-Process -Id $c.ProcessId -ErrorAction SilentlyContinue
                if ($cp) { $cp.Refresh(); if ($cp.MainWindowHandle -ne [IntPtr]::Zero) { $owner = $cp; break } }
            }
            if (-not $owner -and $p.MainWindowHandle -ne [IntPtr]::Zero) { $owner = $p }
            if ($owner) { $hwnd = $owner.MainWindowHandle; $winPid = $owner.Id; break }
            Start-Sleep -Seconds 1
            $i++
        }
        W-Ev S07b window_owner_pid $winPid
        W-Ev S07b window_handle $(if ($hwnd -ne [IntPtr]::Zero) { "0x{0:X}" -f [int64]$hwnd } else { "none" })
        if ($hwnd -ne [IntPtr]::Zero) {
            Start-Sleep -Seconds 4
            $focused = [FotellaKb]::Focus($hwnd)
            W-Ev S07b window_focused $focused
            Start-Sleep -Seconds 1
            # Ctrl+F (VK_CONTROL 0x11, 'F' 0x46), then one UTF-16 unit per event pair.
            $okc = [FotellaKb]::Send(0x11, 0, 0) -eq 1
            $okc = ([FotellaKb]::Send(0x46, 0, 0) -eq 1) -and $okc
            $okc = ([FotellaKb]::Send(0x46, 0, 2) -eq 1) -and $okc
            $okc = ([FotellaKb]::Send(0x11, 0, 2) -eq 1) -and $okc
            Start-Sleep -Seconds 1
            $sent = $okc
            # A surrogate pair goes out in ONE SendInput call (both key-downs, then both key-ups) so the two halves stay adjacent.
            $chars = $text.ToCharArray()
            $ci = 0
            while ($ci -lt $chars.Length) {
                $n = if ([char]::IsHighSurrogate($chars[$ci]) -and ($ci + 1) -lt $chars.Length -and [char]::IsLowSurrogate($chars[$ci + 1])) { 2 } else { 1 }
                $units = New-Object 'uint16[]' $n
                for ($k = 0; $k -lt $n; $k++) { $units[$k] = [uint16][int]$chars[$ci + $k] }
                if ([FotellaKb]::SendUnits($units) -ne (2 * $n)) { $sent = $false }
                $ci += $n
                Start-Sleep -Milliseconds 150
            }
        } else { $sent = $false }
        W-Ev S07b sendinput_ok $sent
        if (-not $p.WaitForExit(120 * 1000)) {
            $null = Start-Process -FilePath $script:W_Taskkill -ArgumentList @("/T", "/F", "/PID", [string]$p.Id) -PassThru -NoNewWindow -Wait -ErrorAction SilentlyContinue
            $null = $p.WaitForExit(15000)
            $rc = 124
        } else { $p.WaitForExit(); $rc = $p.ExitCode }
    } catch {
        $rc = -2
        W-Log S07b ("exception: " + $_.Exception.Message)
    } finally {
        foreach ($n in $names) { [Environment]::SetEnvironmentVariable($n, $saved[$n], "Process") }
    }
    if ($script:W_RunsLog) { W-Append $script:W_RunsLog ("{0} rc={1} fotella.exe s07b back,wait=45000,library" -f (Get-Date).ToUniversalTime().ToString("HH:mm:ssZ"), $rc) }
    W-Ev S07b app_exit $rc
    $st = if (Test-Path -LiteralPath $log) { W-Read $log } else { "" }
    $line = ($st -split "\r?\n") | Where-Object { $_ -like "EDIT library *" } | Select-Object -Last 1
    W-Log S07b ([string]$line)
    $got = ""
    if ($line -match 'search="([^"]*)" shown=') { $got = $Matches[1] }
    W-Ev S07b readback $got
    if ($sent -and $rc -eq 0 -and $got -ceq $text) {
        W-Rec PASS S07b $t0 ("automated input injection (SendInput KEYEVENTF_UNICODE), not a human IME attestation: typed " + $text.Length + " UTF-16 units incl. accented Latin, CJK and a surrogate-pair emoji into search, read back exact")
    } else {
        W-Rec FAIL S07b $t0 ("automated input injection check (no live IME attestation): window=" + $(if ($hwnd -ne [IntPtr]::Zero) { "found" } else { "none (the app opened no top-level window; disconnected or headless session)" }) + " focused=" + $focused + " sendinput=" + $sent + " app=" + $rc + " readback-len=" + $got.Length + " want-len=" + $text.Length + " exact=" + ($got -ceq $text))
    }
}

# ---------------------------------------------------------------------------
# S08 import-edit-export-print-reopen
# ---------------------------------------------------------------------------
function W-S08 {
    $t0 = W-Now
    $ok = $true
    $fails = ""
    if (-not (Test-Path -LiteralPath $script:W_Bin)) { W-Rec FAIL S08 $t0 "precondition missing: installed app (S04)"; return }
    if (W-NeedsDesktop S08 $t0 "the --edit-script import/edit/export/reopen loop") { return }
    $pdf = Join-Path $script:W_Out "s08-print.pdf"
    $pics = Join-Path $script:W_Home "Pictures"
    $ulog = Join-Path $script:W_Out "s08-usage.log"
    $null = W-App 30 $ulog @("--help")
    W-Ev S08 usage_lists_print_pdf $(if ((W-Read $ulog).Contains("print-pdf")) { "yes" } else { "no" })
    # --edit-script parses before --version exits, so exit 0 means the verb parses.
    $r = W-App 30 (Join-Path $script:W_Out "s08-probe.log") @("--edit-script", "print-pdf=${pdf}:single:letter:300", "--version")
    $printOk = ($r.Code -eq 0)
    W-Ev S08 print_pdf_verb_parses $(if ($printOk) { "yes" } else { "no" })
    # Map library indices with a probe run, then edit the first PNG (a RAW refuses rotate).
    $probe = "library"
    for ($i = 0; $i -lt 8; $i++) { $probe += ",open=$i,show,back" }
    $plog = Join-Path $script:W_Out "s08-0.log"
    $null = W-App $script:W_Gui $plog @("--edit-script", $probe)
    $photos = @()
    foreach ($l in ((W-Read $plog) -split "\r?\n")) { if ($l -like "EDIT show *") { $m = [regex]::Match($l, ' photo=(\S+) '); if ($m.Success) { $photos += $m.Groups[1].Value } } }
    W-Log S08 ("index map: " + ($photos -join " "))
    $idx = -1
    for ($i = 0; $i -lt $photos.Count; $i++) { if ($photos[$i] -match '\.png$') { $idx = $i; break } }
    if ($idx -lt 0) { W-Rec FAIL S08 $t0 "no PNG found in the library index map (probe run)"; return }
    W-Ev S08 edited_index $idx
    $script1 = "open=$idx,rotate=right,filllight=0.3,show,export"
    if ($printOk) { $script1 += ",print-pdf=${pdf}:single:letter:300,output-wait" }
    W-Ev S08 script_session1 "$script1 (caption omitted: no caption verb at this head, P7-I7b)"
    $l1 = Join-Path $script:W_Out "s08-1.log"
    $r = W-App $script:W_Gui $l1 @($pics, "--edit-script", $script1)
    $t1 = W-Read $l1
    W-Log S08 "session1 rc=$($r.Code)"
    W-Log S08 ((($t1 -split "\r?\n") | Where-Object { $_ -match '^(EDIT|OUTPUT|library:)' }) -join "`r`n")
    if ($r.Code -ne 0 -or $t1 -notmatch "(?m)^EDIT done\s*$") { $ok = $false; $fails += " session1(rc=$($r.Code))" }
    if ($t1 -notmatch '(?m)^EDIT export status="Exported to ') { $ok = $false; $fails += " export" }
    $n = @(Get-ChildItem -LiteralPath $pics -Recurse -File -Force -ErrorAction SilentlyContinue | Where-Object { $_.FullName -match 'fotella-exports[\\/]' -and $_.Name -ne ".fotella-exports" }).Count
    W-Ev S08 export_files_count $n
    if ($n -lt 1) { $ok = $false; $fails += " no-export-file" }
    $pbytes = 0
    if ($printOk) {
        if (Test-Path -LiteralPath $pdf) {
            $pbytes = (Get-Item -LiteralPath $pdf).Length
            $hd = [System.Text.Encoding]::ASCII.GetString([System.IO.File]::ReadAllBytes($pdf), 0, [Math]::Min(5, [int]$pbytes))
            if ($pbytes -le 0 -or $hd -ne "%PDF-") { $ok = $false; $fails += " pdf(bytes=$pbytes)" }
        } else { $ok = $false; $fails += " pdf(absent)" }
    }
    W-Ev S08 pdf_export_bytes $pbytes
    # Relaunch with zero positional arguments: reopen from persisted roots.
    $l2 = Join-Path $script:W_Out "s08-2.log"
    $r = W-App $script:W_Gui $l2 @("--edit-script", "library,open=$idx,show")
    $t2 = W-Read $l2
    W-Log S08 "session2 rc=$($r.Code)"
    W-Log S08 ((($t2 -split "\r?\n") | Where-Object { $_ -match '^(launch:|EDIT)' }) -join "`r`n")
    if ($r.Code -ne 0 -or $t2 -notmatch "(?m)^EDIT done\s*$") { $ok = $false; $fails += " session2(rc=$($r.Code))" }
    if ($t2 -notmatch "(?m)^launch: \d+ persisted library roots") { $ok = $false; $fails += " not-persisted-roots" }
    $show1 = (($t1 -split "\r?\n") | Where-Object { $_ -like "EDIT show *" } | Select-Object -Last 1)
    $show2 = (($t2 -split "\r?\n") | Where-Object { $_ -like "EDIT show *" } | Select-Object -Last 1)
    $p1 = [regex]::Match([string]$show1, ' photo=(\S+) ').Groups[1].Value
    $p2 = [regex]::Match([string]$show2, ' photo=(\S+) ').Groups[1].Value
    $o1 = [regex]::Match([string]$show1, ' ops=(.*) journal=').Groups[1].Value
    $o2 = [regex]::Match([string]$show2, ' ops=(.*) journal=').Groups[1].Value
    W-Log S08 "reopen photo1=$p1 photo2=$p2"
    W-Log S08 "reopen ops1=$o1"
    W-Log S08 "reopen ops2=$o2"
    if ($p1 -and $p1 -eq $p2 -and $o1 -and $o1 -eq $o2 -and $o1 -ne "[]") { W-Ev S08 reopen_state_match true }
    else { W-Ev S08 reopen_state_match false; $ok = $false; $fails += " reopen-mismatch" }
    if (-not $printOk) { W-Rec FAIL S08 $t0 ("precondition missing: print-pdf verb (Phase 6A P6A-I3); rest:" + $(if ($fails) { $fails } else { " ok (export $n, reopen match)" })) }
    elseif ($ok) { W-Rec PASS S08 $t0 "export $n file(s), pdf $pbytes B, reopen photo=$p1 ops match; caption step omitted (no verb, P7-I7b)" }
    else { W-Rec FAIL S08 $t0 $fails.Trim() }
}

# ---------------------------------------------------------------------------
# S09 upgrade-and-failed-replacement (section 4.2)
# ---------------------------------------------------------------------------
function W-S09 {
    $t0 = W-Now
    $ok = $true
    $fails = ""
    if (-not (Test-Path -LiteralPath $script:W_Bin)) { W-Rec FAIL S09 $t0 "precondition missing: installed app (S04)"; return }
    $out = $script:W_Out
    $n09 = W-Digest $script:W_Home (Join-Path $out "s09-user-pre.tsv")
    $pre09 = W-Read (Join-Path $out "s09-user-pre.tsv")
    W-Ev S09 user_files_digested $n09
    if ($n09 -lt 1) { $ok = $false; $fails += " no-user-files-digested" }
    if ($pre09 -notmatch "(?m)^appdata/local/fotella/library\.sqlite\t") { $ok = $false; $fails += " absent:library.sqlite" }
    if ($pre09 -notmatch "(?m)/\.fotella\.ini\t") { $ok = $false; $fails += " absent:.fotella.ini" }
    # WI-41: the roots file and the album book live in the settings directory.
    if ($pre09 -notmatch "(?m)^appdata/roaming/fotella/fotella-library\.roots\t") { $ok = $false; $fails += " absent:fotella-library.roots" }
    if ($pre09 -notmatch "(?m)^appdata/roaming/fotella/fotella-albums\.ini\t") { $ok = $false; $fails += " absent:fotella-albums.ini" }
    $exePre = W-Sha $script:W_Bin
    $wrkPre = W-Sha $script:W_Worker
    $reinst = @("/i", (W-Q $script:W_Msi), "REINSTALL=ALL", "REINSTALLMODE=vomus")
    # Informational: a plain /i of the already-installed product (same ProductCode).
    $rp = W-Msi 600 "S09-plain-reinstall.log" @("/i", (W-Q $script:W_Msi))
    W-Ev S09 plain_reinstall_exit $rp.Code
    # In-place replacement: reinstall every feature over the existing install.
    $r = W-Msi 600 "S09-reinstall.log" $reinst
    W-Ev S09 replacement_exit_code $r.Code
    $vl = Join-Path $out "s09-version1.log"
    $null = W-App 60 $vl @("--version")
    $ver = (W-Read $vl).Trim()
    $null = W-Digest $script:W_Home (Join-Path $out "s09-user-mid.tsv")
    $exeMid = if (Test-Path -LiteralPath $script:W_Bin) { W-Sha $script:W_Bin } else { "absent" }
    W-Ev S09 reinstalled_exe_sha_matches ($exeMid -eq $exePre)
    if ($r.Code -ne 0 -or $ver -ne $script:W_Version -or $exeMid -ne $exePre) { $ok = $false; $fails += " in-place(rc=$($r.Code),'$ver',exe-same=$($exeMid -eq $exePre))" }
    if (-not (W-SameFile (Join-Path $out "s09-user-pre.tsv") (Join-Path $out "s09-user-mid.tsv"))) { $ok = $false; $fails += " user-data-changed-in-place" }
    # MajorUpgrade proper needs a higher-version MSI (same version trips the downgrade block).
    $up = $env:SMOKE_UPGRADE_ARTIFACT
    if ($up -and (Test-Path -LiteralPath $up)) {
        $ru = W-Msi 900 "S09-majorupgrade.log" @("/i", (W-Q $up))
        W-Ev S09 major_upgrade_exercised true
        W-Ev S09 major_upgrade_exit $ru.Code
        W-Ev S09 major_upgrade_artifact_sha256 (W-Sha $up)
        $vu = Join-Path $out "s09-version-upgraded.log"
        $null = W-App 60 $vu @("--version")
        W-Ev S09 major_upgrade_version_stdout ((W-Read $vu).Trim())
        if ($ru.Code -ne 0) { $ok = $false; $fails += " majorupgrade(rc=$($ru.Code))" }
        $exePre = W-Sha $script:W_Bin; $wrkPre = W-Sha $script:W_Worker
    } else {
        W-Ev S09 major_upgrade_exercised "false (no higher-version MSI; set SMOKE_UPGRADE_ARTIFACT; same-version reinstall used)"
    }
    # Failed replacement 1: a truncated copy of the MSI (rejected before the install starts, exit 1620).
    # Failed replacement 2: a REAL mid-install failure. A copy of the MSI with bytes flipped in the middle of the embedded cab
    # (the OLE/MSI database stays valid, so the package opens and the install starts) is run with REINSTALLMODE=amus, where "a"
    # forces every file to be re-laid from the cab. The corrupt cab data fails the file copy (cab CRC/decompression error,
    # e.g. 2350), so Windows Installer must roll the replacement back. A corrupt .mst is NOT used: Windows Installer ignores
    # an insecure or invalid transform (error 2205, exit 0) and carries on.
    $trunc = Join-Path $out "corrupt-fotella.msi"
    $bytes = [System.IO.File]::ReadAllBytes($script:W_Msi)
    [System.IO.File]::WriteAllBytes($trunc, [byte[]]($bytes[0..1023]))
    $f1 = W-Msi 300 "S09-fail-truncated.log" @("/i", (W-Q $trunc), "REINSTALL=ALL", "REINSTALLMODE=vomus")
    # The corrupt copy keeps the original file name in its own directory: Windows Installer resolves the package source by the
    # registered package name, and a differently named copy fails at ProcessComponents (source-type error 2203) before any file is copied.
    $badDir = Join-Path $out "corrupt-cab"
    $badCab = Join-Path $badDir (Split-Path -Leaf $script:W_Msi)
    New-Item -ItemType Directory -Path $badDir -Force | Out-Null
    # Locate the embedded cabinet (MSCF) and flip a 4 KiB run in the middle of what follows it.
    $cabAt = -1
    $i = [Array]::IndexOf($bytes, [byte]0x4D, 0)
    while ($i -ge 0 -and $i -le $bytes.Length - 8) {
        if ($bytes[$i + 1] -eq 0x53 -and $bytes[$i + 2] -eq 0x43 -and $bytes[$i + 3] -eq 0x46 -and $bytes[$i + 4] -eq 0 -and $bytes[$i + 5] -eq 0 -and $bytes[$i + 6] -eq 0 -and $bytes[$i + 7] -eq 0) { $cabAt = $i; break }
        $i = [Array]::IndexOf($bytes, [byte]0x4D, $i + 1)
    }
    W-Ev S09 embedded_cab_offset $cabAt
    if ($cabAt -ge 0) {
        $mid = [int](($cabAt + $bytes.Length) / 2)
        $cb = [byte[]]$bytes.Clone()
        for ($i = $mid; $i -lt $mid + 4096; $i++) { $cb[$i] = $cb[$i] -bxor 0xFF }
        [System.IO.File]::WriteAllBytes($badCab, $cb)
        W-Ev S09 corrupted_cab_range ("{0}-{1}" -f $mid, ($mid + 4095))
        $f2 = W-Msi 600 "S09-fail-corrupt-cab.log" @("/i", (W-Q $badCab), "REINSTALL=ALL", "REINSTALLMODE=amus")
    } else {
        $f2 = [pscustomobject]@{ Code = 0 }
        $ok = $false; $fails += " no-embedded-cab-found"
    }
    Remove-Item -LiteralPath $badDir -Recurse -Force -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $trunc -Force -ErrorAction SilentlyContinue
    W-Ev S09 failed_replacement_truncated_exit $f1.Code
    W-Ev S09 failed_replacement_corrupt_cab_exit $f2.Code
    # The corrupt-cab run must have failed INSIDE the deferred file-copy script and then rolled back. Windows Installer runs
    # InstallFiles inside the deferred InstallFinalize script, so the evidence in the verbose log is: a cabinet error (1335
    # "cabinet file ... is corrupt", or 2350 FDI server error) logged by that script, InstallFinalize returning 3, and the
    # engine then executing a rollback script (its header says ScriptType=2). Case-sensitive on purpose: "DisableRollback" policy
    # lines appear in every verbose log and prove nothing, and a run that dies at open or ProcessComponents shows none of this.
    $cabLog = Join-Path $out "S09-fail-corrupt-cab.log"
    $cabTxt = if (Test-Path -LiteralPath $cabLog) { W-Read $cabLog } else { "" }
    $cabErr = $cabTxt -cmatch "(?m)Error (1335|2350)\."
    $copyFailed = $cabErr -and ($cabTxt -cmatch "(?m)^Action ended \d+:\d+:\d+: InstallFinalize\. Return value 3\.")
    $rolled = $copyFailed -and ($cabTxt -cmatch "(?m)Executing op: Header\(.*ScriptType=2")
    W-Ev S09 corrupt_cab_log_shows_rollback $rolled
    $arpPost = W-FindArp $script:W_ProductCode
    $arpOk = ($null -ne $arpPost) -and (Test-Path -LiteralPath $script:W_ArpKey)
    W-Ev S09 arp_entry_intact_after_failure $arpOk
    $exePost = if (Test-Path -LiteralPath $script:W_Bin) { W-Sha $script:W_Bin } else { "absent" }
    $wrkPost = if (Test-Path -LiteralPath $script:W_Worker) { W-Sha $script:W_Worker } else { "absent" }
    $v2 = Join-Path $out "s09-version2.log"
    $null = W-App 60 $v2 @("--version")
    $ver2 = (W-Read $v2).Trim()
    $null = W-Digest $script:W_Home (Join-Path $out "s09-user-post.tsv")
    if ($f1.Code -ne 0 -and $f2.Code -ne 0 -and $rolled -and $arpOk -and $exePost -eq $exePre -and $wrkPost -eq $wrkPre -and $ver2 -ne "" -and $ver2 -like "fotella *") {
        W-Ev S09 failed_replacement_rollback_ok true
    } else {
        W-Ev S09 failed_replacement_rollback_ok false
        $ok = $false; $fails += " rollback(trunc=$($f1.Code),corrupt-cab=$($f2.Code),rolled-back-in-log=$rolled,arp=$arpOk,exe-same=$($exePost -eq $exePre),'$ver2')"
    }
    if (W-SameFile (Join-Path $out "s09-user-pre.tsv") (Join-Path $out "s09-user-post.tsv")) { W-Ev S09 pre_post_user_data_sha256_match true }
    else { W-Ev S09 pre_post_user_data_sha256_match false; $ok = $false; $fails += " user-data-changed" }
    W-Ev S09 user_files_digested ((W-Read (Join-Path $out "s09-user-pre.tsv")) -split "\n" | Where-Object { $_ }).Count
    if ($ok) { W-Rec PASS S09 $t0 "REINSTALL=ALL replacement ok (exit 0, same-version reinstall unless SMOKE_UPGRADE_ARTIFACT); truncated-msi exit $($f1.Code) and corrupt-cab replacement exit $($f2.Code) (mid-install failure, rolled back) rejected, prior app, version and ARP entry intact; user data identical" }
    else { W-Rec FAIL S09 $t0 $fails.Trim() }
}

# ---------------------------------------------------------------------------
# S10 uninstall-data-retention
# ---------------------------------------------------------------------------
function W-S10 {
    $t0 = W-Now
    $ok = $true
    $fails = ""
    if (-not (Test-Path -LiteralPath $script:W_Bin)) { W-Rec FAIL S10 $t0 "precondition missing: installed app (S04)"; return }
    $out = $script:W_Out
    if (-not $script:W_ArpKey) { W-Rec FAIL S10 $t0 "precondition missing: S04 did not record an ARP key (script:W_ArpKey unset)"; return }
    $arp0 = W-FindArp $script:W_ProductCode
    if (-not $arp0) { W-Rec FAIL S10 $t0 "precondition missing: ProductCode not known from S04"; return }
    $null = W-Digest $script:W_Home (Join-Path $out "s10-user-pre.tsv")
    W-Ev S10 removal_method "msiexec /x <msi> /qn /l*v uninstall.log"
    $r = W-Msi 600 "uninstall.log" @("/x", (W-Q $script:W_Msi))
    W-Ev S10 uninstall_exit_code $r.Code
    $gone = -not (Test-Path -LiteralPath $script:W_Bin) -and -not (Test-Path -LiteralPath $script:W_Worker)
    W-Ev S10 binaries_removed $gone
    if ($r.Code -ne 0 -or -not $gone) { $ok = $false; $fails += " uninstall(rc=$($r.Code),binaries-removed=$gone)" }
    # Registry cleanup after /x: the exact ARP key recorded by S04, the per-user UserData key, the HKCU Installer\Products key.
    $arpLeft = Test-Path -LiteralPath $script:W_ArpKey
    $udLeft = Test-Path -LiteralPath $arp0.UserDataKey
    $hkLeft = Test-Path -LiteralPath $arp0.HkcuProductKey
    W-Ev S10 arp_key_remaining $arpLeft
    W-Ev S10 userdata_key_remaining $udLeft
    W-Ev S10 hkcu_installer_products_remaining $hkLeft
    if ($arpLeft) { $ok = $false; $fails += " arp-key-remains" }
    if ($udLeft) { $ok = $false; $fails += " userdata-key-remains" }
    if ($hkLeft) { $ok = $false; $fails += " hkcu-installer-products-remains" }
    # No layout/contract note naming an S10 exception for the install dir exists in the repo
    # (searched docs/ and scripts/ 2026-11-08), so the strict reading applies: the dir is removed.
    $dirLeft = Test-Path -LiteralPath $script:W_InstallDir
    W-Ev S10 install_dir_remaining $dirLeft
    if ($dirLeft) { $ok = $false; $fails += " install-dir-remains" }
    $n = W-Digest $script:W_Home (Join-Path $out "s10-user-post.tsv")
    W-Ev S10 retained_user_files_count $n
    $post = W-Read (Join-Path $out "s10-user-post.tsv")
    foreach ($l in ($post -split "\n" | Where-Object { $_ })) { W-Log S10 (($l -split "`t")[0]) }
    if (W-SameFile (Join-Path $out "s10-user-pre.tsv") (Join-Path $out "s10-user-post.tsv")) { W-Ev S10 user_data_digest_match true }
    else { W-Ev S10 user_data_digest_match false; $ok = $false; $fails += " user-data-changed" }
    # The state the contract names must exist to have been retained.
    if ($post -notmatch "(?m)^appdata/local/fotella/library\.sqlite\t") { $ok = $false; $fails += " absent:library.sqlite" }
    if ($post -notmatch "(?m)/\.fotella\.ini\t") { $ok = $false; $fails += " absent:.fotella.ini" }
    # WI-41: the roots file and the album book live in the settings directory.
    if ($post -notmatch "(?m)^appdata/roaming/fotella/fotella-library\.roots\t") { $ok = $false; $fails += " absent:fotella-library.roots" }
    if ($post -notmatch "(?m)^appdata/roaming/fotella/fotella-albums\.ini\t") { $ok = $false; $fails += " absent:fotella-albums.ini" }
    if ($n -lt 1) { $ok = $false; $fails += " no-user-files-digested" }
    if ($ok) { W-Rec PASS S10 $t0 "msiexec /x exit 0, binaries and ARP entry removed, $n user files byte-identical" }
    else { W-Rec FAIL S10 $t0 $fails.Trim() }
}

# ---------------------------------------------------------------------------
# S11 panic-log-clean
# ---------------------------------------------------------------------------
function W-S11 {
    $t0 = W-Now
    if (-not $script:W_AppLaunched) { W-Rec FAIL S11 $t0 "precondition missing: neither S05 nor S06 launched the app, so a clean panic log proves nothing"; return }
    $dir = Join-Path $script:W_Home "AppData\Local\Fotella\Logs"
    $a = 0; $w = 0
    $pa = Join-Path $dir "fotella-panic.log"
    $pw = Join-Path $dir "fotella-raw-worker-panic.log"
    if (Test-Path -LiteralPath $pa) { $a = (Get-Item -LiteralPath $pa).Length }
    if (Test-Path -LiteralPath $pw) { $w = (Get-Item -LiteralPath $pw).Length }
    $abort = if ($script:W_AbortSeen) { "reproduced" } else { "did-not-reproduce" }
    W-Ev S11 panic_log_dir $dir
    W-Ev S11 fotella_panic_log_bytes $a
    W-Ev S11 worker_panic_log_bytes $w
    W-Ev S11 abort_status $abort
    W-Log S11 "app runs:"
    W-Log S11 (W-Read $script:W_RunsLog)
    if ($a -eq 0 -and $w -eq 0 -and $abort -eq "did-not-reproduce") { W-Rec PASS S11 $t0 "0B panics, 2026-10-23 abort: did-not-reproduce" }
    else { W-Rec FAIL S11 $t0 "app panic log ${a}B, worker panic log ${w}B, abort: $abort" }
}

# ---------------------------------------------------------------------------
# S12 attestation-bundle (Compress-Archive .zip; tar.exe is not needed)
# ---------------------------------------------------------------------------
function W-S12 {
    $t0 = W-Now
    $out = $script:W_Out
    $hostId = $env:COMPUTERNAME.ToLower()
    $res = @{}
    foreach ($r in $script:W_Results) { $res[$r.Id] = [ordered]@{ result = $r.Result; detail = $r.Detail } }
    $group = {
        param([string[]]$ids)
        $rs = @(); $n = 0
        foreach ($i in $ids) { $x = if ($res.ContainsKey($i)) { $res[$i].result } else { "absent" }; $rs += "$i=$x"; if ($x -eq "PASS") { $n++ } }
        return ("{0} ({1}/{2}) {3}" -f $(if ($n -eq $ids.Count) { "PASS" } else { "FAIL" }), $n, $ids.Count, ($rs -join ", "))
    }
    $s01 = $script:W_Evidence["S01"]
    $os = Get-CimInstance Win32_OperatingSystem -ErrorAction SilentlyContinue
    $osk = if ($os) { "$($os.Caption) $($os.Version) build $($os.BuildNumber) $($os.OSArchitecture)" } else { [Environment]::OSVersion.VersionString }
    $doc = [ordered]@{
        attestation_id = "$hostId-windows-msi-" + (Get-Date).ToUniversalTime().ToString("yyyyMMdd")
        artifact_sha256 = $(if ($s01) { $s01["artifact_sha256"] } else { "" })
        host_id = $hostId
        os_and_kernel = $osk
        smoke_utc = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")
        s01_to_s04_install = (& $group @("S01", "S02", "S03", "S04"))
        s05_to_s08_runtime = (& $group @("S05", "S06", "S07a", "S08"))
        s07b_ime_attestation = (& $group @("S07b"))
        s09_to_s10_lifecycle = (& $group @("S09", "S10"))
        s11_panic_and_abort = (& $group @("S11"))
        smoke_log_bundle_sha256 = "see the S12 record line; a bundle cannot contain its own digest"
        account = $(if ($s01) { $s01["account"] } else { "" })
        session_type = $(if ($s01) { $s01["session_type"] } else { "" })
        session_id = $script:W_SessionId
        ssh_connection = $(if ($s01) { $s01["ssh_connection"] } else { "" })
        signing_posture = "NotSigned"
        checks = $res
        evidence = $script:W_Evidence
    }
    $json = $doc | ConvertTo-Json -Depth 6
    [System.IO.File]::WriteAllText((Join-Path $out "attestation.json"), $json, $script:W_Utf8)
    if (-not (Test-Path -LiteralPath (Join-Path $out "attestation.json"))) { W-Rec FAIL S12 $t0 "attestation.json not written"; return }
    $files = @()
    foreach ($i in @("S01", "S02", "S03", "S04", "S05", "S06", "S07a", "S07b", "S08", "S09", "S10", "S11")) {
        $f = Join-Path $out "$i.log"
        if (Test-Path -LiteralPath $f) { $files += $f }
    }
    $files += (Join-Path $out "attestation.json")
    $bundle = Join-Path (Split-Path -Parent $out) "windows-$hostId-smoke-logs.zip"
    try {
        if (Test-Path -LiteralPath $bundle) { Remove-Item -LiteralPath $bundle -Force }
        Compress-Archive -LiteralPath $files -DestinationPath $bundle -Force -ErrorAction Stop
        $sha = W-Sha $bundle
        W-Ev S12 smoke_log_bundle_path $bundle
        W-Ev S12 smoke_log_bundle_sha256 $sha
        "smoke_log_bundle_path=$bundle" | Write-Output
        "smoke_log_bundle_sha256=$sha" | Write-Output
        W-Rec PASS S12 $t0 "bundle $bundle (Compress-Archive .zip) sha256=$sha"
    } catch {
        W-Rec FAIL S12 $t0 ("Compress-Archive failed for " + $bundle + ": " + $_.Exception.Message)
    }
}

# ---------------------------------------------------------------------------
# S13 to S16: post-S12 additions (desktop shortcut release). They run after S10 has
# uninstalled, so S14 and S16 install and uninstall on their own and leave the host clean.
# ---------------------------------------------------------------------------
function W-MsiProp([string]$MsiPath, [string]$Name) {
    try {
        $i = New-Object -ComObject WindowsInstaller.Installer
        $db = $i.GetType().InvokeMember('OpenDatabase', 'InvokeMethod', $null, $i, @($MsiPath, 0))
        $view = $db.GetType().InvokeMember('OpenView', 'InvokeMethod', $null, $db, @("SELECT ``Value`` FROM ``Property`` WHERE ``Property``='" + $Name + "'"))
        $null = $view.GetType().InvokeMember('Execute', 'InvokeMethod', $null, $view, $null)
        $rec = $view.GetType().InvokeMember('Fetch', 'InvokeMethod', $null, $view, $null)
        if ($null -eq $rec) { return "" }
        return [string]$rec.GetType().InvokeMember('StringData', 'GetProperty', $null, $rec, @(1))
    } catch { return "" }
}

function W-ShortcutTarget([string]$Lnk) {
    if (-not (Test-Path -LiteralPath $Lnk)) { return "" }
    $sh = New-Object -ComObject WScript.Shell
    return [string]$sh.CreateShortcut($Lnk).TargetPath
}

# S13 msi-table-guard: the MSI has no Binary and no CustomAction table.
function W-S13 {
    $t0 = W-Now
    if (-not $script:W_Msi -or -not (Test-Path -LiteralPath $script:W_Msi)) { W-Rec FAIL S13 $t0 "precondition missing: MSI artifact"; return }
    $tables = @()
    $i = New-Object -ComObject WindowsInstaller.Installer
    $db = $i.GetType().InvokeMember('OpenDatabase', 'InvokeMethod', $null, $i, @($script:W_Msi, 0))
    $view = $db.GetType().InvokeMember('OpenView', 'InvokeMethod', $null, $db, @('SELECT `Name` FROM `_Tables`'))
    $null = $view.GetType().InvokeMember('Execute', 'InvokeMethod', $null, $view, $null)
    while ($true) {
        $rec = $view.GetType().InvokeMember('Fetch', 'InvokeMethod', $null, $view, $null)
        if ($null -eq $rec) { break }
        $tables += [string]$rec.GetType().InvokeMember('StringData', 'GetProperty', $null, $rec, @(1))
    }
    W-Ev S13 table_count $tables.Count
    W-Ev S13 tables ($tables -join ",")
    $bad = @($tables | Where-Object { $_ -eq "Binary" -or $_ -eq "CustomAction" })
    if ($tables.Count -lt 1) { W-Rec FAIL S13 $t0 "no tables read from the MSI"; return }
    if ($bad.Count -eq 0) { W-Rec PASS S13 $t0 ("no Binary or CustomAction table among " + $tables.Count + " tables") }
    else { W-Rec FAIL S13 $t0 ("forbidden table present: " + ($bad -join ",")) }
}

# S14 shortcuts: install, check Start Menu and Desktop .lnk targets, uninstall.
function W-S14 {
    $t0 = W-Now
    $bin = Join-Path $env:LOCALAPPDATA "Programs\Fotella\fotella.exe"
    $sm = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\Fotella\Fotella.lnk"
    $dk = Join-Path ([Environment]::GetFolderPath("Desktop")) "Fotella.lnk"
    if (Test-Path -LiteralPath $bin) { W-Rec FAIL S14 $t0 "host is not clean: fotella.exe present before the S14 install"; return }
    $r = W-Msi 900 "S14-install.log" @("/i", (W-Q $script:W_Msi))
    W-Ev S14 install_exit_code $r.Code
    $smT = W-ShortcutTarget $sm
    $dkT = W-ShortcutTarget $dk
    W-Ev S14 start_menu_lnk $sm
    W-Ev S14 start_menu_target $smT
    W-Ev S14 desktop_lnk $dk
    W-Ev S14 desktop_target $dkT
    $smOk = ($smT -ne "") -and ($smT -ieq $bin)
    $dkOk = ($dkT -ne "") -and ($dkT -ieq $bin)
    $u = W-Msi 600 "S14-uninstall.log" @("/x", (W-Q $script:W_Msi))
    W-Ev S14 uninstall_exit_code $u.Code
    $gone = -not (Test-Path -LiteralPath $dk) -and -not (Test-Path -LiteralPath $sm)
    W-Ev S14 shortcuts_removed_on_uninstall $gone
    if ($r.Code -eq 0 -and $smOk -and $dkOk -and $u.Code -eq 0 -and $gone) { W-Rec PASS S14 $t0 "Start Menu and Desktop .lnk target $bin, removed on uninstall" }
    else { W-Rec FAIL S14 $t0 ("install=" + $r.Code + " startmenu=" + $smOk + " desktop=" + $dkOk + " uninstall=" + $u.Code + " removed=" + $gone) }
}

# S15 panic-guard: the real-profile fotella-panic.log is absent or did not grow during the run.
function W-S15 {
    $t0 = W-Now
    $now = -1
    if (Test-Path -LiteralPath $script:W_PanicPath) { $now = (Get-Item -LiteralPath $script:W_PanicPath).Length }
    W-Ev S15 panic_log $script:W_PanicPath
    W-Ev S15 bytes_at_start $script:W_PanicStart
    W-Ev S15 bytes_now $now
    if ($now -eq -1) { W-Rec PASS S15 $t0 "fotella-panic.log does not exist"; return }
    if ($script:W_PanicStart -ge 0 -and $now -le $script:W_PanicStart) { W-Rec PASS S15 $t0 ("fotella-panic.log did not grow (" + $now + "B)"); return }
    W-Rec FAIL S15 $t0 ("fotella-panic.log grew or appeared: start=" + $script:W_PanicStart + "B now=" + $now + "B")
}

# S16 upgrade-path: optional SMOKE_PREVIOUS_MSI. Previous MSI first, then the new MSI.
function W-S16 {
    $t0 = W-Now
    $prev = $env:SMOKE_PREVIOUS_MSI
    if (-not $prev) { W-Rec PASS S16 $t0 "not requested: -PreviousMsi not given"; return }
    if (-not (Test-Path -LiteralPath $prev)) { W-Rec FAIL S16 $t0 ("previous MSI not found: " + $prev); return }
    $bin = Join-Path $env:LOCALAPPDATA "Programs\Fotella\fotella.exe"
    if (Test-Path -LiteralPath $bin) { W-Rec FAIL S16 $t0 "host is not clean: fotella.exe present before the S16 install"; return }
    $newVer = W-MsiProp $script:W_Msi "ProductVersion"
    $newPc = W-MsiProp $script:W_Msi "ProductCode"
    $prevVer = W-MsiProp $prev "ProductVersion"
    W-Ev S16 previous_version $prevVer
    W-Ev S16 new_version $newVer
    $r1 = W-Msi 900 "S16-install-previous.log" @("/i", (W-Q $prev))
    W-Ev S16 previous_install_exit $r1.Code
    $r2 = W-Msi 900 "S16-install-new.log" @("/i", (W-Q $script:W_Msi))
    W-Ev S16 new_install_exit $r2.Code
    $count = 0
    $roots = @("HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall", "HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall", "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall")
    foreach ($rt in $roots) {
        if (-not (Test-Path -LiteralPath $rt)) { continue }
        foreach ($k in (Get-ChildItem -LiteralPath $rt -ErrorAction SilentlyContinue)) {
            $p = Get-ItemProperty -LiteralPath $k.PSPath -ErrorAction SilentlyContinue
            if ($p -and ([string]$p.DisplayName) -eq "Fotella") { $count++ }
        }
    }
    W-Ev S16 fotella_arp_entries $count
    $arp = W-FindArp $newPc
    $arpVer = if ($arp) { $arp.DisplayVersion } else { "" }
    W-Ev S16 arp_display_version $arpVer
    $vl = Join-Path $script:W_Out "s16-version.log"
    $exeVer = ""
    if (Test-Path -LiteralPath $script:W_Bin) {
        $null = W-App 60 $vl @("--version")
        $exeVer = (W-Read ($vl + ".stdout")).Trim()
    }
    W-Ev S16 exe_version_output $exeVer
    $u = W-Msi 600 "S16-uninstall.log" @("/x", (W-Q $script:W_Msi))
    W-Ev S16 uninstall_exit_code $u.Code
    $ok = ($r1.Code -eq 0) -and ($r2.Code -eq 0) -and ($count -eq 1) -and ($newVer -ne "") -and ($arpVer -eq $newVer) -and ($exeVer -match [regex]::Escape($newVer)) -and ($u.Code -eq 0)
    if ($ok) { W-Rec PASS S16 $t0 ("upgrade " + $prevVer + " to " + $newVer + ", one ARP entry, exe reports " + $exeVer) }
    else { W-Rec FAIL S16 $t0 ("prev=" + $r1.Code + " new=" + $r2.Code + " arp-entries=" + $count + " arp-ver=" + $arpVer + " want=" + $newVer + " exe=" + $exeVer + " uninstall=" + $u.Code) }
}

# Get-ReleaseSmokeLegImplemented: the check IDs this leg implements. Pure: no side
# effects, so the wrapper may call it for -List. Keep in step with W_Implemented.
function Get-ReleaseSmokeLegImplemented {
    return @($script:W_Implemented.Keys)
}

function Invoke-ReleaseSmokeLeg {
    param([array]$Checks)
    $ErrorActionPreference = "Continue"
    foreach ($c in $Checks) { $script:W_Names[$c.Id] = $c.Name }
    $out = $env:SMOKE_OUT_DIR
    if (-not $out) { $out = Join-Path $script:W_Repo "target\release-smoke\windows" }
    New-Item -ItemType Directory -Force -Path $out | Out-Null
    $script:W_Out = (Resolve-Path -LiteralPath $out).Path
    $script:W_Home = $(if ($env:SMOKE_USER_HOME) { $env:SMOKE_USER_HOME } else { Join-Path $script:W_Out "user-home" })
    $script:W_Msi = $env:SMOKE_ARTIFACT
    $script:W_RunsLog = Join-Path $script:W_Out "app-runs.txt"
    $script:W_SessionId = [System.Diagnostics.Process]::GetCurrentProcess().SessionId
    $script:W_Desktop = ($script:W_SessionId -ne 0 -and [Environment]::UserInteractive) -or ($env:SMOKE_FORCE_WINDOWED -eq "1")
    # A fresh run: earlier results, logs and user state are cleared (operator files are kept).
    Get-ChildItem -LiteralPath $script:W_Out -Force -ErrorAction SilentlyContinue | Where-Object { $_.Name -ne "ime-attestation.json" } |
        ForEach-Object { Remove-Item -LiteralPath $_.FullName -Recurse -Force -ErrorAction SilentlyContinue }
    if (Test-Path -LiteralPath $script:W_Home) { Remove-Item -LiteralPath $script:W_Home -Recurse -Force -ErrorAction SilentlyContinue }
    New-Item -ItemType Directory -Force -Path (Join-Path $script:W_Home "Pictures") | Out-Null
    New-Item -ItemType Directory -Force -Path (Join-Path $script:W_Home "AppData\Local") | Out-Null
    New-Item -ItemType Directory -Force -Path (Join-Path $script:W_Home "AppData\Roaming") | Out-Null
    $script:W_PanicPath = Join-Path $env:LOCALAPPDATA "Fotella\Logs\fotella-panic.log"
    $script:W_PanicStart = -1
    if (Test-Path -LiteralPath $script:W_PanicPath) { $script:W_PanicStart = (Get-Item -LiteralPath $script:W_PanicPath).Length }
    W-Append $script:W_RunsLog "app runs (utc, rc, exe, args):"
    W-MakePngs (Join-Path $script:W_Home "Pictures")
    foreach ($c in $Checks) {
        $id = $c.Id
        $t0 = W-Now
        try { & ("W-" + $id) }
        catch {
            if (-not $script:W_Recorded.ContainsKey($id)) { W-Rec FAIL $id $t0 ("exception: " + $_.Exception.Message) }
        }
        if (-not $script:W_Recorded.ContainsKey($id)) { W-Rec FAIL $id $t0 "check returned without recording a result" }
    }
}
