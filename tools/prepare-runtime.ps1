[CmdletBinding()]
param([string]$QtDir = $env:QTDIR, [string]$Runtime = 'build\runtime', [switch]$Offline)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression.FileSystem
$QtDir = (Resolve-Path -LiteralPath $QtDir).Path
$Runtime = (New-Item -ItemType Directory -Force -Path $Runtime).FullName
$cache = (New-Item -ItemType Directory -Force -Path 'build\downloads').FullName
function Copy-RuntimeFiles([string]$Source, [string]$To, [string[]]$Names) {
    $target = (New-Item -ItemType Directory -Path (Join-Path $Runtime $To) -Force).FullName
    foreach ($name in $Names) { Copy-Item -LiteralPath (Join-Path $Source $name) -Destination $target -Force }
}
function Get-VerifiedDependency([string]$Url, [string]$Sha) {
    $path = Join-Path $cache ($Url.Split('/')[-1])
    if (-not (Test-Path -LiteralPath $path) -or (Get-FileHash -LiteralPath $path).Hash -ne $Sha) {
        if ($Offline) { throw "Hiányzó vagy sérült gyorsítótárazott csomag ($path)." }
        $partial = Join-Path $cache ([guid]::NewGuid().ToString('N') + '.partial')
        try {
            Invoke-WebRequest -Uri $Url -OutFile $partial -UseBasicParsing
            if ((Get-FileHash -LiteralPath $partial).Hash -ne $Sha) { throw 'A letöltött függőség ellenőrzőösszege eltér.' }
            Move-Item -LiteralPath $partial -Destination $path -Force
        } finally {
            if (Test-Path -LiteralPath $partial) { Remove-Item -LiteralPath $partial -Force }
        }
    }
    return $path
}
function Expand-VerifiedFiles([string]$Url, [string]$Sha, [hashtable]$Files) {
    $path = Get-VerifiedDependency $Url $Sha
    $zip = [IO.Compression.ZipFile]::OpenRead($path)
    try {
        foreach ($key in $Files.Keys) {
            $to = Join-Path $Runtime $Files[$key]
            New-Item -ItemType Directory -Path (Split-Path -Parent $to) -Force | Out-Null
            [IO.Compression.ZipFileExtensions]::ExtractToFile($zip.GetEntry($key),$to,$true)
        }
    } finally { $zip.Dispose() }
}
$modules = 'Core','Gui','Widgets','Network','WebEngineCore','WebEngineWidgets','WebChannel','Qml','PrintSupport',
    'QuickWidgets','Quick','QmlMeta','QmlModels','QmlWorkerScript','OpenGL','Positioning','Svg'
Copy-RuntimeFiles "$QtDir\bin" '.' (@('QtWebEngineProcess.exe') + @($modules | ForEach-Object { "Qt6$_.dll" }))
Copy-RuntimeFiles "$QtDir\plugins\platforms" 'plugins\platforms' @('qwindows.dll','qoffscreen.dll')
Copy-RuntimeFiles "$QtDir\plugins\imageformats" 'plugins\imageformats' @('qico.dll','qsvg.dll','qjpeg.dll','qgif.dll')
Copy-RuntimeFiles "$QtDir\plugins\tls" 'plugins\tls' @('qschannelbackend.dll')
Copy-RuntimeFiles "$QtDir\plugins\iconengines" 'plugins\iconengines' @('qsvgicon.dll')
Copy-RuntimeFiles "$QtDir\resources" 'resources' @('icudtl.dat','qtwebengine_resources.pak','qtwebengine_resources_100p.pak','qtwebengine_resources_200p.pak','qtwebengine_devtools_resources.pak','v8_context_snapshot.bin')
Copy-RuntimeFiles "$QtDir\translations\qtwebengine_locales" 'translations\qtwebengine_locales' @('hu.pak','en-US.pak','en-GB.pak')
Copy-RuntimeFiles "$env:WINDIR\System32" '.' @('msvcp140.dll','msvcp140_1.dll','msvcp140_2.dll','vcruntime140.dll','vcruntime140_1.dll','concrt140.dll','msvcp140_atomic_wait.dll')
# A verziórögzített archívumokból csak natív DLL, szótár és licenc kerül a futtatókörnyezetbe.
Expand-VerifiedFiles 'https://files.pythonhosted.org/packages/e1/3b/66b424c63fa92dfaa48d1719efaae66fc8c256b9426a832eda51d8dfe1e9/onnxruntime-1.29.0-cp313-cp313-win_amd64.whl' '2945e1f82f81f27e88decea88c7861f45baea23818950d467bf3909aa303119e' @{
    'onnxruntime/capi/onnxruntime.dll'='onnxruntime.dll'
    'onnxruntime/capi/onnxruntime_providers_shared.dll'='onnxruntime_providers_shared.dll'
    'onnxruntime/LICENSE'='licenses/onnxruntime.txt'
    'onnxruntime/ThirdPartyNotices.txt'='licenses/onnxruntime-third-party.txt'
}
$dict = @{'wordfreq-3.1.1.dist-info/LICENSE.txt'='licenses/wordfreq.txt'}
foreach ($lang in 'small_hu','large_en','large_de','large_fr','large_es') {
    $dict["wordfreq/data/$lang.msgpack.gz"]="data/$lang.msgpack.gz"
}
Expand-VerifiedFiles 'https://files.pythonhosted.org/packages/24/61/62835c475d69872d30689f284497853fe33fe1d6dd18f57346d13305861d/wordfreq-3.1.1-py3-none-any.whl' '4b1c6ecffc6198be3396d5cf871c4423ca71c907c231348d352dd54d62b97473' $dict
foreach ($license in @(
    @('GPL-3.0-only.txt','8ceb4b9ee5adedde47b31e975c1d90c73ad27b6b165a1dcd80c7c545eb65b903'),
    @('LGPL-3.0-only.txt','da7eabb7bafdf7d3ae5e9f223aa5bdc1eece45ac569dc21b3b037520b4464768')
)) {
    $verified = Get-VerifiedDependency "https://raw.githubusercontent.com/qt/qtbase/v6.11.2/LICENSES/$($license[0])" $license[1]
    Copy-Item -LiteralPath $verified -Destination "$Runtime\licenses" -Force
}
if (Test-Path -LiteralPath "$QtDir\sbom") {
    Get-ChildItem -LiteralPath "$QtDir\sbom" -Filter '*.spdx.json' -File | Copy-Item -Destination "$Runtime\licenses" -Force
}
Set-Content -LiteralPath "$Runtime\qt.conf" -Encoding ascii -Value "[Paths]`nPrefix=.`nPlugins=plugins`nTranslations=translations"
