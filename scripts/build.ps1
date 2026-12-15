$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
$cargo = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
foreach ($arguments in @(
    @('fmt', '--all', '--', '--check'),
    @('check', '--all-targets'),
    @('clippy', '--all-targets', '--all-features', '--', '-D', 'warnings'),
    @('test', '--all-targets'),
    @('build', '--release')
)) {
    & $cargo @arguments
    if ($LASTEXITCODE -ne 0) { throw "Cargo failed: $arguments" }
}
New-Item -ItemType Directory -Path 'dist' -Force | Out-Null
Copy-Item -LiteralPath 'target\release\AUTO_CLICK.exe', 'target\release\input_test_window.exe', 'README.md', 'LICENSE' -Destination 'dist'
New-Item -ItemType Directory -Path 'dist\docs' -Force | Out-Null
Copy-Item -Path 'docs\*' -Destination 'dist\docs' -Recurse -Force
Get-Item 'dist\*.exe' | Select-Object Name,Length
