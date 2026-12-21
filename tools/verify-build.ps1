[CmdletBinding()]
param(
  [Parameter(Mandatory, Position=0)][string]$Exe,
  [ValidateRange(1,3600)][int]$Seconds = 1,
  [string]$ModelDirectory,
  [string]$PreviewDirectory,
  [switch]$Full
)
$ErrorActionPreference = 'Stop'
$root = (Get-Item -LiteralPath $PSScriptRoot).Parent.FullName
$Exe = (Resolve-Path -LiteralPath $Exe).Path
$dir = Split-Path -Parent $Exe
$manifest = Get-Content -Raw -Encoding utf8 -LiteralPath "$dir\build-manifest.json" | ConvertFrom-Json
$version = (Get-Item -LiteralPath $Exe).VersionInfo
if ($version.OriginalFilename -ne 'GPTTranslator.exe' -or $version.ProductName -ne 'GPTTranslator' -or
    $version.FileVersion -ne '6.2' -or $version.InternalName -ne 'GPTTranslator' -or
    $version.CompanyName -ne 'ColorsASD' -or $version.FileDescription -ne 'GPTTranslator' -or
    $version.ProductVersion -ne $manifest.version -or $version.ProductVersion -ne '6.2' -or
    $manifest.sha256 -ne (Get-FileHash -LiteralPath $Exe -Algorithm SHA256).Hash) {
  throw 'A kész program neve, verziója vagy SHA256 értéke eltér a csomagjegyzéktől.'
}
$binary = [IO.BinaryReader]::new([IO.File]::OpenRead($Exe))
try {
  $binary.BaseStream.Position = 60
  $pe = $binary.ReadUInt32()
  $binary.BaseStream.Position = $pe
  if ($binary.ReadUInt32() -ne 0x4550 -or $binary.ReadUInt16() -ne 0x8664) {
    throw 'A kész fájl nem Windows x64 EXE.'
  }
  $binary.BaseStream.Position = $pe + 24
  if ($binary.ReadUInt16() -ne 0x20b) { throw 'Hiányzik a PE32+ fejléc.' }
  $binary.BaseStream.Position = $pe + 24 + 68
  if ($binary.ReadUInt16() -ne 2) { throw 'Az alkalmazás nem grafikus Windows program.' }
} finally { $binary.Dispose() }
foreach ($item in $manifest.sources.PSObject.Properties) {
  $path = [IO.Path]::GetFullPath((Join-Path $root $item.Name))
  if (-not $path.StartsWith("$root\", [StringComparison]::OrdinalIgnoreCase) -or
      (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -ne $item.Value) {
    throw "A fordítás óta megváltozott egy forrásfájl ($($item.Name))."
  }
}
$contents = $manifest.runtime.PSObject.Properties.Name
foreach ($file in 'gptqt.dll','Qt6Core.dll','Qt6WebEngineCore.dll','QtWebEngineProcess.exe','resources/icudtl.dat',
    'resources/qtwebengine_resources.pak','plugins/platforms/qwindows.dll','plugins/platforms/qoffscreen.dll',
    'onnxruntime.dll','onnxruntime_providers_shared.dll','data/small_hu.msgpack.gz','data/large_en.msgpack.gz',
    'data/large_de.msgpack.gz','data/large_fr.msgpack.gz','data/large_es.msgpack.gz','licenses/rust.txt',
    'licenses/onnxruntime.txt','licenses/wordfreq.txt','licenses/GPL-3.0-only.txt','licenses/LGPL-3.0-only.txt') {
  if ($contents -notcontains $file) { throw "Hiányos csomag ($file)." }
}
if ($contents -match '(^|/)(python.*\.dll|.*\.py[cd]?|icu.*\.dll)$') { throw 'Nem megengedett fájl a kész csomagban.' }

$report = Join-Path $dir ('self-test-' + [guid]::NewGuid().ToString('N') + '.json')
$arguments = @('--self-test-report', ('"' + $report + '"'), '--self-test-duration', "$Seconds")
if ($Full) { $arguments += '--self-test-full' }
if ($ModelDirectory) {
  $models = (Resolve-Path -LiteralPath $ModelDirectory).Path
  $arguments += @('--self-test-model-dir', ('"' + $models + '"'))
}
if ($PreviewDirectory) {
  $preview = (New-Item -ItemType Directory -Force -Path $PreviewDirectory).FullName
  $arguments += @('--self-test-preview', ('"' + $preview + '"'))
}
$pathBefore = $env:PATH
try {
  # Qt és a fordításhoz használt eszközök ne legyenek elérhetők a PATH-ról.
  $env:PATH = @([Environment]::GetFolderPath('System'), $env:SystemRoot) -join ';'
  $process = Start-Process -FilePath $Exe -ArgumentList $arguments -WindowStyle Hidden -PassThru -Wait
} finally { $env:PATH = $pathBefore }
if (-not (Test-Path -LiteralPath $report)) {
  throw "Az EXE nem készített öntesztjelentést. Kilépési kód $($process.ExitCode)."
}
$data = Get-Content -Raw -Encoding utf8 -LiteralPath $report | ConvertFrom-Json
if ($data.package.iconSha256 -ne $manifest.sources.'gpttranslator/assets/icon.ico' -or
    $data.package.archiveSha256 -ne $manifest.archive_sha256 -or
    $data.package.runtime.PSObject.Properties.Name.Count -ne $contents.Count) {
  throw 'Az EXE erőforrásai eltérnek a csomagjegyzéktől.'
}
foreach ($file in $contents) {
  if ($data.package.runtime.$file -ne $manifest.runtime.$file) {
    throw "A beágyazott fájl ellenőrzőösszege eltér a csomagjegyzéktől ($file)."
  }
}
if ($process.ExitCode -ne 0 -or $data.version -ne $manifest.version -or -not $data.passed -or -not $data.frozen -or $data.qt -ne $manifest.qt -or
    $data.platform -ne 'offscreen' -or -not $data.checks.qt_chromium_flags_applied -or
    -not $data.checks.chatgpt_header_returns_to_browser -or -not $data.checks.quick_chat_geometry_matches_reference -or
    -not $data.checks.offscreen_qt_clipboard_size_limit_image_and_text -or
    -not $data.checks.hotkey_fallback_keypad_modifiers_and_repeat -or
    -not $data.checks.page_failure_releases_manual_action_and_allows_reload -or
    -not $data.checks.clean_window_shutdown -or -not $data.checks.no_network_requests_or_native_hotkeys -or
    -not $data.checks.settings_all_controls_and_scrolling -or -not $data.checks.hotkey_editor_mouse_buttons -or
    -not $data.checks.double_acute_marks_distinguished_from_umlaut -or
    -not $data.checks.secondary_activation_through_local_socket -or -not $data.checks.tray_exit_without_restart -or
    $data.cycles -lt 3 -or $data.durationSeconds -lt $Seconds -or
    $data.quickChatLayouts -ne 8 -or ($data.checks.PSObject.Properties.Value -contains $false) -or
    ($ModelDirectory -and (-not $data.checks.ocr_worker_and_text_submission -or -not $data.checks.native_rapidocr_and_windows_inference)) -or
    ($Full -and (-not $data.checks.webengine_reference_requests_and_expected_errors -or
       -not $data.checks.origin_rechecked_inside_loaded_document -or
       -not $data.checks.media_grant -or -not $data.checks.media_deny -or -not $data.checks.media_default -or
       -not $data.checks.media_escape -or -not $data.checks.media_close -or -not $data.checks.media_combined -or
       -not $data.checks.media_camera -or -not $data.checks.media_foreign -or -not $data.checks.media_navigate -or
       $data.webEngine.scenes -ne 50 -or $data.webEngine.success -ne 32 -or
       $data.webEngine.expectedFailures -ne 23 -or $data.webEngine.imageRecovery -ne 6))) {
  throw "Az EXE öntesztje sikertelen. Kilépési kód $($process.ExitCode). $($data.error)"
}
Move-Item -LiteralPath $report -Destination "$dir\self-test.json" -Force
Write-Output "Az EXE ellenőrzése sikerült. $($data.checks.PSObject.Properties.Name.Count) rendben lévő vizsgálat."
