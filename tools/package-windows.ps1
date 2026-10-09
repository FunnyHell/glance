# Builds dist\Glance-<version>-windows-x64.zip: a portable archive (data is kept next to the exe).
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
cargo build --release -p glance-app
if ($LASTEXITCODE -ne 0) { throw "build failed" }
$stage = Join-Path $root "target\dist-stage\Glance"
Remove-Item -Recurse -Force $stage -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $stage | Out-Null
Copy-Item target\release\glance.exe $stage
Copy-Item packaging\icons\glance.ico $stage
Copy-Item README.md $stage
Copy-Item CHANGELOG.md $stage
"Delete this file to keep settings in the user profile instead of next to glance.exe." | Out-File -Encoding utf8 (Join-Path $stage "portable.txt")
New-Item -ItemType Directory -Force dist | Out-Null
$zip = "dist\Glance-$version-windows-x64.zip"
Remove-Item $zip -ErrorAction SilentlyContinue
Compress-Archive -Path $stage -DestinationPath $zip
Get-Item $zip | Select-Object Name, Length
