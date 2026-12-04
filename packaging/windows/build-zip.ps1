# Build retroterm.exe and zip it with the docs:
#   target/dist/retroterm-<version>-windows-x86_64.zip
$ErrorActionPreference = 'Stop'
$root = Resolve-Path (Join-Path $PSScriptRoot '..\..')
Set-Location $root

$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"(.*)"' |
    Select-Object -First 1).Matches[0].Groups[1].Value

Write-Host ">> building retroterm $version"
cargo build --release --locked
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

$dist = Join-Path $root 'target\dist'
$stage = Join-Path $dist "retroterm-$version-windows-x86_64"
if (Test-Path $dist) { Remove-Item -Recurse -Force $dist }
New-Item -ItemType Directory -Force $stage | Out-Null

Copy-Item target\release\retroterm.exe, README.md, config.example.toml $stage

$zip = "$stage.zip"
Compress-Archive -Path "$stage\*" -DestinationPath $zip
Write-Host ">> wrote $zip"
