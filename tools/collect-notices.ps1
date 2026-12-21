# A Cargo.lock alapján ténylegesen feloldott Windows-függőségek licencszövegei.
[CmdletBinding()]
param([string]$Runtime = 'build\runtime', [switch]$Offline)
$ErrorActionPreference = 'Stop'
$options = @('--locked','--format-version','1','--filter-platform','x86_64-pc-windows-msvc')
if ($Offline) { $options += '--offline' }
$encoding = [Console]::OutputEncoding
try {
    [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
    $raw = & cargo.exe metadata @options
    if ($LASTEXITCODE) { throw 'Nem olvasható a Rust függőséglista.' }
    $metadata = ($raw -join [Environment]::NewLine) | ConvertFrom-Json
} finally {
    [Console]::OutputEncoding = $encoding
}
$directory = (New-Item -ItemType Directory -Force -Path "$Runtime\licenses").FullName
$text = [Text.StringBuilder]::new()
foreach ($package in $metadata.packages | Sort-Object -Property name,version) {
    if (-not $package.source) { continue }
    $base = Split-Path -Parent $package.manifest_path
    $licenses = @(Get-ChildItem -LiteralPath $base -File | Where-Object { $_.Name -match '^(LICENSE|COPYING|UNLICENSE|NOTICE)([._-]|$)' } | Sort-Object Name)
    [void]$text.AppendLine(('*' * 72))
    [void]$text.AppendLine("$($package.name) $($package.version)    $($package.license)")
    [void]$text.AppendLine("https://crates.io/crates/$($package.name)/$($package.version)")
    if (-not $licenses.Count) {
        Write-Warning "A csomag gyökerében nincs külön licencszöveg ($($package.name))."
    }
    foreach ($file in $licenses) {
        [void]$text.AppendLine()
        [void]$text.AppendLine($file.Name)
        [void]$text.AppendLine([IO.File]::ReadAllText($file.FullName))
    }
}
[IO.File]::WriteAllText("$directory\rust.txt",$text.ToString(),[Text.UTF8Encoding]::new($false))
