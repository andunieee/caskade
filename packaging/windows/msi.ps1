# Build the release app and package it for Windows, in dist\: the installer (caskade.wxs, needs WiX 3's
# candle and light in PATH) and the portable folder dist\<package> (caskade.exe), which the release
# zips. Both network variants install side by side.
# Usage: powershell -File packaging\windows\msi.ps1 [-Network mainnet|mutinynet]
param(
    [ValidateSet("mainnet", "mutinynet")]
    [string]$Network = "mutinynet"
)
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..\..")
$version = if ($env:VERSION) { $env:VERSION } else { (git describe --tags --abbrev=0).TrimStart('v') }

if ($Network -eq "mainnet") {
    $package = "caskade"
    $display = "Caskade"
    $upgrade = "f9dfbb50-7c77-4a8f-998e-a778b84fbeda"
    $appGuid = "37b25659-704e-463c-beb6-570663be7641"
    $menuGuid = "6f993eab-93bb-417d-9f84-73f237d308b9"
    $linkGuid = "618aa3f8-967e-4c9a-8220-910ff00517da"
    cargo build --release --locked --bin caskade --no-default-features --features mainnet
} else {
    $package = "caskade-mutinynet"
    $display = "Caskade Mutinynet"
    $upgrade = "261416d1-a073-4957-a385-2146d7872e47"
    $appGuid = "a7800b5a-4570-46b9-a77d-60e7bebdf17a"
    $menuGuid = "7f9c3144-7d94-4002-a5e4-8af86e311816"
    $linkGuid = "13a20caf-9031-4c5a-b3e4-d94ef4c48029"
    cargo build --release --locked --bin caskade --features mutinynet
}
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$target = (cargo metadata --format-version 1 --no-deps | ConvertFrom-Json).target_directory

New-Item -ItemType Directory -Force -Path "dist\$package" | Out-Null
Copy-Item "$target\release\caskade.exe" "dist\$package\caskade.exe"

$obj = Join-Path $env:TEMP "$package.wixobj"
candle -nologo -arch x64 "-dVersion=$version" "-dProductName=$display" "-dPackage=$package" `
    "-dUpgradeCode=$upgrade" "-dAppGuid=$appGuid" "-dMenuGuid=$menuGuid" "-dLinkGuid=$linkGuid" `
    "-dExe=dist\$package\caskade.exe" "-dIcon=packaging\windows\caskade.ico" `
    -out $obj packaging\windows\caskade.wxs
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
light -nologo -out "dist\$package-$version.msi" $obj
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
