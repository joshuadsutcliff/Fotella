$ErrorActionPreference = 'Continue'
$ProgressPreference = 'SilentlyContinue'
Set-Location C:\fotella-ci\lan
foreach ($f in 'fotella-129c276.tgz', 'ls-tree.txt') {
    curl.exe -sS --max-time 600 -o "C:\fotella-ci\lan\$f" "http://10.0.0.40:8766/$f"
}
"tarball bytes: " + (Get-Item C:\fotella-ci\lan\fotella-129c276.tgz).Length
tar.exe -xzf C:\fotella-ci\lan\fotella-129c276.tgz -C C:\fotella-ci\lan\src
"tar exit $LASTEXITCODE"
$rows = Get-Content C:\fotella-ci\lan\ls-tree.txt
$want = $rows | ForEach-Object { $_.Substring(0, 40) }
$paths = $rows | ForEach-Object { $_.Substring(41) }
"files: " + (Get-ChildItem -Recurse -File C:\fotella-ci\lan\src).Count + "  listing rows: " + $rows.Count
Set-Location C:\fotella-ci\lan\src
$got = $paths | git hash-object --no-filters --stdin-paths
"hash-object exit $LASTEXITCODE"
$bad = 0
for ($i = 0; $i -lt $rows.Count; $i++) { if ($want[$i] -ne $got[$i]) { $bad++; if ($bad -le 10) { "MISMATCH " + $paths[$i] } } }
if ($bad -eq 0) { "INTEGRITY: all " + $rows.Count + " blob ids match" } else { "INTEGRITY: $bad mismatches" }
