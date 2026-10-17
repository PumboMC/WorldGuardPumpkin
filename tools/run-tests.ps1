# Run the wg-core test suite against the freshly built binary.
# The previous version of this script picked `wg_core-*.exe | Select -First 1`,
# which can select a stale binary from an earlier build and silently report
# failures that were already fixed.

$ErrorActionPreference = 'Continue'
Set-Location 'C:\dBackup\personal\work\PumpkinWorldGuard'

$build = cargo test -p wg-core --lib --no-run 2>&1
$build | Select-String -Pattern '^error' -Context 0, 8 | Select-Object -First 20
if ($LASTEXITCODE -ne 0 -and ($build | Select-String -Pattern '^error')) {
    Write-Output 'BUILD FAILED'
    exit 1
}

$exe = Get-ChildItem target\debug\deps\wg_core-*.exe |
    Sort-Object LastWriteTime -Descending |
    Select-Object -First 1

if (-not $exe) { throw 'no test binary found' }
Write-Output "binary: $($exe.Name)  ($($exe.LastWriteTime))"

$out = "$env:TEMP\wg-run.txt"
$err = "$env:TEMP\wg-run.err"
$p = Start-Process -FilePath $exe.FullName `
    -ArgumentList '--test-threads=1', '--nocapture' `
    -NoNewWindow -PassThru `
    -RedirectStandardOutput $out -RedirectStandardError $err

if (-not $p.WaitForExit(180000)) {
    $p.Kill()
    Write-Output 'TIMED OUT'
    exit 1
}

Get-Content $out | Select-String -Pattern '^test result'
Get-Content $err | Select-String -Pattern 'panicked at' -Context 0, 4 | Select-Object -First 40