param(
  [string]$QtDir = $env:QTDIR,
  [string]$ModelDirectory,
  [string]$PreviewDirectory,
  [switch]$Full,
  [ValidateRange(1,3600)][int]$SelfTestSeconds = 1,
  [string]$OutputDirectory = "dist",
  [switch]$SkipDependencyInstall
)

$ErrorActionPreference = "Stop"

$projectRoot = Split-Path -Parent $MyInvocation.MyCommand.Path
$outputPath = if ([IO.Path]::IsPathRooted($OutputDirectory)) {
  [IO.Path]::GetFullPath($OutputDirectory)
} else {
  [IO.Path]::GetFullPath((Join-Path $projectRoot $OutputDirectory))
}

function Assert-BuildChildPath {
  param([string]$Path, [string]$Parent)

  $fullPath = [IO.Path]::GetFullPath($Path)
  $parentPath = [IO.Path]::GetFullPath($Parent).TrimEnd('\', '/')

  if (-not $fullPath.StartsWith($parentPath + [IO.Path]::DirectorySeparatorChar, [StringComparison]::OrdinalIgnoreCase)) {
    throw "A build ideiglenes útvonala a kijelölt kimeneti mappán kívülre mutat."
  }

  # A törlés nem követhet a build mappáján kívülre vezető könyvtárhivatkozást.
  $currentPath = $fullPath

  while ($currentPath.Length -ge $parentPath.Length) {
    if (Test-Path -LiteralPath $currentPath) {
      $item = Get-Item -LiteralPath $currentPath -Force

      if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw "A build útvonala nem tartalmazhat könyvtárhivatkozást: $currentPath"
      }
    }

    $currentPath = Split-Path -Parent $currentPath
  }
}

$stagingPath = Join-Path $outputPath (".build-" + [guid]::NewGuid().ToString("N"))
Assert-BuildChildPath -Path $stagingPath -Parent $outputPath
$preserveBackup = $false

$runtime = Join-Path $stagingPath 'runtime'
$stagingExe = Join-Path $stagingPath 'GPTTranslator.exe'
$outputExe = Join-Path $outputPath 'GPTTranslator.exe'
$before = @{}
foreach ($key in 'PATH','LIB','INCLUDE','CARGO_HOME','CARGO_TARGET_DIR','RUSTUP_HOME','QTDIR','VCToolsInstallDir',
    'VSCMD_ARG_TGT_ARCH','GPT_PACKAGE','GPT_ARCHIVE_HASH') {
  $before[$key] = [Environment]::GetEnvironmentVariable($key)
}
$utf8 = [Text.UTF8Encoding]::new($false)
Push-Location -LiteralPath $projectRoot
try {
  if (-not $QtDir -and (Test-Path -LiteralPath 'build\rust\qt\bin\uic.exe')) {
    & .\tools\enter-dev.ps1
    $QtDir = $env:QTDIR
  }
  if (-not [Environment]::Is64BitProcess -or -not $QtDir) {
    throw 'A fordításhoz x64-es fejlesztői PowerShell és a QTDIR beállítása szükséges.'
  }
  $QtDir = (Resolve-Path -LiteralPath $QtDir).Path
  if ($ModelDirectory) { $ModelDirectory = (Resolve-Path -LiteralPath $ModelDirectory).Path }
  foreach ($tool in 'cargo.exe','rustc.exe','cl.exe','rc.exe') {
    Get-Command -Name $tool -CommandType Application -ErrorAction Stop | Out-Null
  }
  $qtVersion = (Get-Item -LiteralPath "$QtDir\bin\Qt6Core.dll").VersionInfo
  if ("$($qtVersion.FileMajorPart).$($qtVersion.FileMinorPart).$($qtVersion.FileBuildPart)" -ne '6.11.2') {
    throw 'A natív kötésekhez Qt 6.11.2 msvc2022_64 szükséges.'
  }
  New-Item -ItemType Directory -Path $stagingPath -Force | Out-Null
  & .\tools\prepare-runtime.ps1 -QtDir $QtDir -Runtime $runtime -Offline:$SkipDependencyInstall
  & .\tools\build-qt.ps1 -QtDir $QtDir -Runtime $runtime
  & .\tools\collect-notices.ps1 -Runtime $runtime -Offline:$SkipDependencyInstall

  $files = [ordered]@{}
  foreach ($file in Get-ChildItem -LiteralPath $runtime -File -Recurse | Sort-Object FullName) {
    $relative = $file.FullName.Substring($runtime.Length + 1).Replace('\','/')
    if ($relative -match '(^|/)(python.*\.dll|.*\.py[cd]?|icu.*\.dll)$') {
      throw "Nem megengedett fájl a kész csomagban ($relative)."
    }
    $files[$relative] = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
  }
  [IO.File]::WriteAllText("$stagingPath\runtime.json", ($files | ConvertTo-Json), $utf8)
  Add-Type -AssemblyName System.IO.Compression.FileSystem
  $zip = Join-Path $stagingPath 'runtime.zip'
  [IO.Compression.ZipFile]::CreateFromDirectory($runtime, $zip, [IO.Compression.CompressionLevel]::Optimal, $false)
  $env:GPT_PACKAGE = $stagingPath
  $env:GPT_ARCHIVE_HASH = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
  $options = @('--locked')
  if ($SkipDependencyInstall) { $options += '--offline' }
  & cargo.exe build --release --bin GPTTranslator @options
  if ($LASTEXITCODE) { throw 'A Rust alkalmazás fordítása sikertelen.' }
  $target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $projectRoot 'target' }
  Copy-Item -LiteralPath "$target\release\GPTTranslator.exe" -Destination $stagingExe

  $manifest = [ordered]@{
    product = 'GPTTranslator'
    version = (Get-Item -LiteralPath $stagingExe).VersionInfo.ProductVersion
    rust = (& rustc.exe --version)
    qt = '6.11.2'
    sha256 = (Get-FileHash -LiteralPath $stagingExe -Algorithm SHA256).Hash
    archive_sha256 = $env:GPT_ARCHIVE_HASH
    runtime = $files
    sources = [ordered]@{}
  }
  $inputs = @('.cargo\config.toml','Cargo.toml','Cargo.lock','build.rs','build.ps1','src','native','assets','gpttranslator\automation.js','gpttranslator\assets','tests\fixtures','tools\build-qt.ps1','tools\prepare-runtime.ps1','tools\verify-build.ps1','tools\collect-notices.ps1','tools\enter-dev.ps1')
  foreach ($inputPath in $inputs) {
    foreach ($file in Get-ChildItem -LiteralPath $inputPath -Recurse -File | Sort-Object FullName) {
      $relative = $file.FullName.Substring($projectRoot.Length + 1).Replace('\','/')
      $manifest.sources[$relative] = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash
    }
  }
  [IO.File]::WriteAllText("$stagingPath\build-manifest.json", ($manifest | ConvertTo-Json -Depth 6), $utf8)
  & .\tools\verify-build.ps1 -Exe $stagingExe -Seconds $SelfTestSeconds -ModelDirectory $ModelDirectory -PreviewDirectory $PreviewDirectory -Full:$Full

  # A korábbi EXE cseréje az utolsó művelet. Ha például még fut, a két
  # jelentésből is az előző, hozzá tartozó változat maradjon a helyén.
  $replaced = [Collections.Generic.Stack[string]]::new()
  try {
    foreach ($name in 'self-test.json','build-manifest.json','GPTTranslator.exe') {
      $src = Join-Path $stagingPath $name
      $dst = Join-Path $outputPath $name
      Assert-BuildChildPath -Path $dst -Parent $outputPath
      if (Test-Path -LiteralPath $dst -PathType Leaf) {
        [IO.File]::Replace($src, $dst, "$src.previous")
      } else {
        [IO.File]::Move($src, $dst)
      }
      $replaced.Push($name)
    }
  } catch {
    $buildError = $_
    while ($replaced.Count) {
      $name = $replaced.Pop()
      $src = Join-Path $stagingPath $name
      $dst = Join-Path $outputPath $name
      try {
        Assert-BuildChildPath -Path $dst -Parent $outputPath
        if (Test-Path -LiteralPath "$src.previous" -PathType Leaf) {
          [IO.File]::Replace("$src.previous", $dst, [NullString]::Value)
        } else {
          [IO.File]::Move($dst, $src)
        }
      } catch {
        $preserveBackup = $true
        Write-Warning "A korábbi fájl visszaállítása sikertelen ($name). A mentés megmaradt itt $stagingPath"
      }
    }
    throw $buildError
  }
  Write-Output "Elkészült a program ($outputExe)."
} finally {
  foreach ($key in $before.Keys) {
    # A PowerShell egyszerű $null értéke üres szöveggé alakulhat a .NET-hívásban.
    if ($null -eq $before[$key]) { [Environment]::SetEnvironmentVariable($key, [NullString]::Value) }
    else { [Environment]::SetEnvironmentVariable($key, $before[$key]) }
  }
  try {
    if (-not $preserveBackup -and (Test-Path -LiteralPath $stagingPath)) {
      Assert-BuildChildPath -Path $stagingPath -Parent $outputPath
      Remove-Item -LiteralPath $stagingPath -Recurse -Force
    }
  } finally { Pop-Location }
}
