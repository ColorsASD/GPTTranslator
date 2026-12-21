# Csak az aktuális PowerShell folyamat környezeti változóit módosítja.
[CmdletBinding()]
param([string]$ToolRoot = (Join-Path $PSScriptRoot '..\build\rust'))

$toolRootPath = (Resolve-Path -LiteralPath $ToolRoot -ErrorAction Stop).Path
$compilerPath = Join-Path $toolRootPath 'vs\Contents\VC\Tools\MSVC\14.44.35207'
$sdkPath = Join-Path $toolRootPath 'sdk\c'
$includePath = Join-Path $sdkPath 'Include\10.0.26100.0'
$bins = @(
    "$toolRootPath\cargo\bin",
    "$compilerPath\bin\Hostx64\x64",
    "$sdkPath\bin\10.0.26100.0\x64",
    "$toolRootPath\qt\bin"
)
foreach ($program in "$($bins[0])\rustc.exe","$($bins[0])\cargo.exe","$($bins[1])\cl.exe","$($bins[2])\rc.exe","$($bins[3])\uic.exe") {
    if (-not (Test-Path -LiteralPath $program -PathType Leaf)) {
        throw 'Hiányos a helyi fejlesztőkörnyezet. Telepített eszközökkel a Visual Studio x64 fejlesztői PowerShell és a QTDIR használható.'
    }
}
$env:CARGO_HOME = Join-Path $toolRootPath 'cargo'
$env:RUSTUP_HOME = Join-Path $toolRootPath 'rustup'
$env:QTDIR = Join-Path $toolRootPath 'qt'
$env:PATH = ($bins + @($env:PATH.Split(';') | Where-Object { $_ -and $_ -notin $bins })) -join ';'
$env:LIB = "$compilerPath\lib\x64;$sdkPath\um\x64;$sdkPath\ucrt\x64"
$env:INCLUDE = "$compilerPath\include;$includePath\ucrt;$includePath\um;$includePath\shared;$includePath\winrt"
$env:VCToolsInstallDir = "$compilerPath\"
$env:VSCMD_ARG_TGT_ARCH = 'x64'
$env:CARGO_TARGET_DIR = Join-Path $toolRootPath 'target'
