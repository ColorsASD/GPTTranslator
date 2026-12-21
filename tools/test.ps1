[CmdletBinding()]
param(
    [string]$QtDir = $env:QTDIR,
    [string]$ModelDirectory,
    [ValidateRange(1,3600)][int]$Seconds = 1,
    [switch]$Full,
    [switch]$Benchmark,
    [switch]$DownloadTest,
    [switch]$Staging,
    [switch]$RestartTest,
    [string]$PackagedExe,
    [switch]$DriverProbe,
    [switch]$Offline
)
$ErrorActionPreference = 'Stop'
if ($Benchmark -and -not $ModelDirectory) { throw 'Az OCR összehasonlításához szükséges a -ModelDirectory.' }
if ($Offline -and ($DownloadTest -or $Staging)) { throw 'Az offline ellenőrzés és a hálózati próbák egyszerre nem kérhetők.' }
if ($PackagedExe -and -not $Staging) { throw 'A kész EXE ablakpróbájához a -Staging kapcsoló is szükséges.' }
if ($RestartTest -and -not $Staging) { throw 'Az újraindítás próbájához a -Staging kapcsoló is szükséges.' }
$project = (Get-Item -LiteralPath $PSScriptRoot).Parent.FullName
$before = @{}
foreach ($key in 'PATH','LIB','INCLUDE','CARGO_HOME','CARGO_TARGET_DIR','RUSTUP_HOME','QTDIR','VCToolsInstallDir',
    'VSCMD_ARG_TGT_ARCH','CARGO_NET_OFFLINE','GPT_PACKAGE','GPT_ARCHIVE_HASH','GPT_RUNTIME','GPT_BENCH','GPT_OCR_MODELS','GPT_TEST_BUNDLE') {
    $before[$key] = [Environment]::GetEnvironmentVariable($key)
}
function Invoke-CheckedTest([string]$Exe, [string[]]$Arguments) {
    & $Exe @Arguments
    if ($LASTEXITCODE) { throw "Sikertelen ellenőrzés ($Exe $($Arguments -join ' '))." }
}
Push-Location -LiteralPath $project
try {
    if (-not $QtDir -and (Test-Path -LiteralPath 'build\rust\qt\bin\uic.exe')) {
        & .\tools\enter-dev.ps1
        $QtDir = $env:QTDIR
    }
    if (-not $QtDir) { throw 'A QTDIR a Qt 6.11.2 msvc2022_64 könyvtárára mutasson.' }
    if ($Offline) { $env:CARGO_NET_OFFLINE = 'true' }
    $env:GPT_PACKAGE = $null
    $env:GPT_ARCHIVE_HASH = $null
    $env:GPT_RUNTIME = Join-Path $project 'build\runtime'
    $reports = (New-Item -ItemType Directory -Force -Path 'build\checks').FullName
    if ($ModelDirectory) { $ModelDirectory = (Resolve-Path -LiteralPath $ModelDirectory).Path }
    Invoke-CheckedTest 'cargo.exe' @('fmt','--all','--','--check')
    Invoke-CheckedTest 'cargo.exe' @('clippy','--all-targets','--locked','--','-D','warnings')
    Invoke-CheckedTest 'cargo.exe' @('test','--locked')
    Invoke-CheckedTest 'node.exe' @('--test','tests\test_automation.cjs')
    & .\tools\prepare-runtime.ps1 -QtDir $QtDir -Offline:$Offline
    & .\tools\build-qt.ps1 -QtDir $QtDir
    $testRun = @('run','--locked','--bin','GPTTranslator','--')
    $arguments = $testRun + @('--self-test-report',"$reports\self-test.json",'--self-test-duration',"$Seconds",'--self-test-preview',"$reports\preview")
    if ($ModelDirectory) { $arguments += @('--self-test-model-dir',$ModelDirectory) }
    if ($Full) { $arguments += '--self-test-full' }
    Invoke-CheckedTest 'cargo.exe' $arguments
    $result = Get-Content -Raw -Encoding utf8 -LiteralPath "$reports\self-test.json" | ConvertFrom-Json
    if (-not $result.passed -or -not $result.checks.clean_window_shutdown -or $result.platform -ne 'offscreen' -or
        -not $result.checks.qt_chromium_flags_applied -or -not $result.checks.offscreen_qt_clipboard_size_limit_image_and_text -or
        ($Full -and -not $result.checks.webengine_reference_requests_and_expected_errors)) {
        throw 'Az offline önteszt sikertelen.'
    }
    if ($Benchmark) {
        $env:GPT_BENCH = (New-Item -ItemType Directory -Path (Join-Path $reports ("ocr-" + [guid]::NewGuid().ToString('N')))).FullName
        $env:GPT_OCR_MODELS = $ModelDirectory
        Invoke-CheckedTest 'cargo.exe' @('test','--release','--locked','--bin','GPTTranslator','ocr::tests::benchmark','--','--ignored','--exact')
        $expected = [ordered]@{'rustocr.json'=19; 'rustocr-additional.json'=15}
        foreach ($name in $expected.Keys) {
            $data = Get-Content -Raw -Encoding utf8 -LiteralPath (Join-Path $env:GPT_BENCH $name) | ConvertFrom-Json
            if ($data.samples.Count -ne $expected[$name] -or $data.regressions.Count -ne 0) {
                throw "A felismerés eredménye hiányos vagy romlott ($name)."
            }
            Write-Output "$name – $($data.exact)/$($data.samples.Count) pontos, $($data.character_errors) karakterhiba."
        }
        foreach ($name in $expected.Keys) {
            Move-Item -LiteralPath (Join-Path $env:GPT_BENCH $name) -Destination (Join-Path $reports $name) -Force
        }
        Remove-Item -LiteralPath $env:GPT_BENCH
    }
    if ($DownloadTest) {
        Invoke-CheckedTest 'cargo.exe' @('test','--locked','--bin','GPTTranslator','ocr::models::tests::download_and_reopen','--','--ignored','--exact')
    }
    if ($Staging) {
        Invoke-CheckedTest 'cargo.exe' ($testRun + @('--staging','--staging-report',"$reports\staging.json"))
        Invoke-CheckedTest 'cargo.exe' @('test','--locked','--test','native_window','native_window','--','--ignored','--exact','--nocapture')
        Invoke-CheckedTest 'cargo.exe' @('test','--locked','--test','native_window','native_profile','--','--ignored','--exact','--nocapture')
        if ($RestartTest) {
            Invoke-CheckedTest 'cargo.exe' @('test','--locked','--test','native_window','native_restart','--','--ignored','--exact','--nocapture')
        }
        if ($PackagedExe) {
            $env:GPT_TEST_BUNDLE = (Resolve-Path -LiteralPath $PackagedExe).Path
            Invoke-CheckedTest 'cargo.exe' @('test','--locked','--test','native_window','packaged_window','--','--ignored','--exact','--nocapture')
            if ($RestartTest) {
                Invoke-CheckedTest 'cargo.exe' @('test','--locked','--test','native_window','packaged_restart','--','--ignored','--exact','--nocapture')
            }
        }
    }
    if ($DriverProbe) {
        Invoke-CheckedTest 'cargo.exe' @('test','--locked','--bin','GPTTranslator','nvidia::tests::read_only_native_driver','--','--ignored','--exact','--nocapture')
    }
    Write-Output "Az ellenőrzések sikerültek. A jelentések mappája $reports"
} finally {
    foreach ($key in $before.Keys) {
        if ($null -eq $before[$key]) { [Environment]::SetEnvironmentVariable($key, [NullString]::Value) }
        else { [Environment]::SetEnvironmentVariable($key, $before[$key]) }
    }
    Pop-Location
}
