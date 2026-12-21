# A Qt Designer űrlapok és a Qt C++ felületének natív kötése.
[CmdletBinding()]
param([string]$QtDir = $env:QTDIR, [string]$Runtime = 'build\runtime')
$ErrorActionPreference = 'Stop'
if (-not $QtDir) { throw 'A QTDIR a Qt 6.11.2 msvc2022_64 könyvtárára mutasson.' }
$QtDir = (Resolve-Path -LiteralPath $QtDir).Path
$work = (New-Item -ItemType Directory -Force -Path 'build\qt-bindings').FullName
$Runtime = (New-Item -ItemType Directory -Force -Path $Runtime).FullName
foreach ($name in 'Main','Drawer','Quick') {
    & "$QtDir\bin\uic.exe" "native\$name.ui" -o "$work\$name.h"
    if ($LASTEXITCODE) { throw "Az űrlap fordítása sikertelen ($name)." }
}
& "$QtDir\bin\rcc.exe" -name ui assets\ui.qrc -o "$work\resources.cpp"
if ($LASTEXITCODE) { throw 'Az erőforrások fordítása sikertelen.' }
$modules = 'Core','Gui','Widgets','Network','WebEngineCore','WebEngineWidgets','WebChannel','Qml','PrintSupport'
$includes = foreach ($m in $modules) { "/I$QtDir\include\Qt$m" }
$libraries = foreach ($m in $modules) { "Qt6$m.lib" }
& cl.exe /nologo /LD /MD /std:c++20 /utf-8 /EHsc /O2 /W3 /permissive- /Zc:__cplusplus /DQT_NO_DEBUG /DNOMINMAX "/I$work" "/I$QtDir\include" @includes "/Fo$work\\" native\qt.cpp "$work\resources.cpp" /link "/LIBPATH:$QtDir\lib" @libraries "/OUT:$Runtime\gptqt.dll" "/IMPLIB:$work\gptqt.lib"
if ($LASTEXITCODE) { throw 'A Qt-kötés fordítása sikertelen.' }
